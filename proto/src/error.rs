// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! The error model (PROTOCOL §4).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

macro_rules! error_codes {
    ($($variant:ident = $name:literal => $status:literal,)*) => {
        /// Fixed `error` codes; serialised as the snake_case string.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum ErrorCode {
            $(#[serde(rename = $name)] $variant,)*
        }

        impl ErrorCode {
            pub const ALL: &'static [ErrorCode] = &[$(ErrorCode::$variant,)*];

            pub fn as_str(self) -> &'static str {
                match self { $(ErrorCode::$variant => $name,)* }
            }

            /// The HTTP status the server answers with.
            pub fn status(self) -> u16 {
                match self { $(ErrorCode::$variant => $status,)* }
            }

            pub fn parse(s: &str) -> Option<ErrorCode> {
                ErrorCode::ALL.iter().copied().find(|c| c.as_str() == s)
            }
        }
    };
}

error_codes! {
    BadRequest = "bad_request" => 400,
    ProtocolUnsupported = "protocol_unsupported" => 400,
    InvalidId = "invalid_id" => 400,
    InvalidCollection = "invalid_collection" => 400,
    TokenExpired = "token_expired" => 401,
    InvalidToken = "invalid_token" => 401,
    InvalidCredentials = "invalid_credentials" => 401,
    ReauthRequired = "reauth_required" => 401,
    DeviceRevoked = "device_revoked" => 401,
    AccountReset = "account_reset" => 401,
    RegistrationClosed = "registration_closed" => 403,
    InvalidInvite = "invalid_invite" => 403,
    EmailUnverified = "email_unverified" => 403,
    NotFound = "not_found" => 404,
    EmailTaken = "email_taken" => 409,
    UploadIdMismatch = "upload_id_mismatch" => 409,
    SchemaNotNewer = "schema_not_newer" => 409,
    DevicesNotReady = "devices_not_ready" => 409,
    CursorTooOld = "cursor_too_old" => 410,
    BatchExpired = "batch_expired" => 410,
    PreconditionFailed = "precondition_failed" => 412,
    TooManyRecords = "too_many_records" => 413,
    RequestTooLarge = "request_too_large" => 413,
    RecordTooLarge = "record_too_large" => 413,
    ProtocolTooOld = "protocol_too_old" => 426,
    SchemaTooOld = "schema_too_old" => 426,
    PreconditionRequired = "precondition_required" => 428,
    RateLimited = "rate_limited" => 429,
    Internal = "internal" => 500,
    Unavailable = "unavailable" => 503,
    QuotaExceeded = "quota_exceeded" => 507,
}

/// Error body: `{"error": "<code>", "message": "…", …details}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    pub error: ErrorCode,
    #[serde(default)]
    pub message: String,
    #[serde(flatten)]
    pub details: Map<String, Value>,
}

impl ApiError {
    pub fn new(error: ErrorCode, message: impl Into<String>) -> ApiError {
        ApiError { error, message: message.into(), details: Map::new() }
    }

    /// Adds a detail field (`last_seq`, `collection`, `required`, `header`, …).
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> ApiError {
        self.details.insert(key.to_string(), value.into());
        self
    }

    pub fn status(&self) -> u16 {
        self.error.status()
    }
}

/// Names of the per-code detail fields (PROTOCOL §4).
pub mod details {
    /// The offending field or header (`records[1].payload`, `Sara-Client`).
    pub const FIELD: &str = "field";
    /// The limit that was exceeded (413).
    pub const LIMIT: &str = "limit";
    /// The collection's current `last_seq` (412).
    pub const LAST_SEQ: &str = "last_seq";
    /// Device ids still on the old schema (409 `devices_not_ready`).
    pub const DEVICES: &str = "devices";
    /// The collection whose schema is newer (426 `schema_too_old`).
    pub const COLLECTION: &str = "collection";
    /// The schema the collection requires (426 `schema_too_old`).
    pub const REQUIRED: &str = "required";
    /// The missing header (428).
    pub const HEADER: &str = "header";
    pub const QUOTA_BYTES: &str = "quota_bytes";
    pub const USED_BYTES: &str = "used_bytes";
    /// Client-side only (never on the wire): the HTTP status of a response
    /// whose body was not a known error ([`super::ApiError::from_response`]).
    pub const HTTP_STATUS: &str = "http_status";
    /// Client-side only: an `error` code this build does not know.
    pub const UNKNOWN_CODE: &str = "unknown_code";
}

impl ErrorCode {
    /// What a client does with a status whose body it cannot read: 5xx and
    /// 429 retry, 401 refreshes, any other status is a non-retryable error
    /// (PROTOCOL §1).
    pub fn fallback_for_status(status: u16) -> ErrorCode {
        match status {
            401 => ErrorCode::InvalidToken,
            404 => ErrorCode::NotFound,
            429 => ErrorCode::RateLimited,
            503 => ErrorCode::Unavailable,
            500..=599 => ErrorCode::Internal,
            _ => ErrorCode::BadRequest,
        }
    }

    /// Whether the client retries the same request later (with backoff).
    pub fn is_retryable(self) -> bool {
        matches!(self, ErrorCode::RateLimited | ErrorCode::Internal | ErrorCode::Unavailable)
    }
}

impl ApiError {
    pub fn detail_u64(&self, key: &str) -> Option<u64> {
        self.details.get(key)?.as_u64()
    }

    pub fn detail_str(&self, key: &str) -> Option<&str> {
        self.details.get(key)?.as_str()
    }

    /// `last_seq` of a 412.
    pub fn last_seq(&self) -> Option<crate::Seq> {
        self.detail_u64(details::LAST_SEQ)
    }

    /// Reads an error response. A body that is not an error object (a proxy
    /// page) or carries a code this build does not know falls back to
    /// [`ErrorCode::fallback_for_status`]; the status and the unknown code
    /// are kept in the client-only details `http_status` / `unknown_code`.
    pub fn from_response(status: u16, body: &[u8]) -> ApiError {
        let value: Option<Value> = serde_json::from_slice(body).ok();
        if let Some(Value::Object(map)) = &value {
            if let Ok(e) = ApiError::deserialize(&Value::Object(map.clone())) {
                return e;
            }
            let mut e = ApiError::new(
                ErrorCode::fallback_for_status(status),
                map.get("message").and_then(Value::as_str).unwrap_or_default(),
            );
            for (k, v) in map {
                if k != "error" && k != "message" {
                    e.details.insert(k.clone(), v.clone());
                }
            }
            if let Some(code) = map.get("error").and_then(Value::as_str) {
                e.details.insert(details::UNKNOWN_CODE.to_string(), code.into());
            }
            return e.with(details::HTTP_STATUS, status);
        }
        ApiError::new(
            ErrorCode::fallback_for_status(status),
            format!("unreadable error body (HTTP {status})"),
        )
        .with(details::HTTP_STATUS, status)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {}", self.error.as_str(), self.status(), self.message)
    }
}

impl std::error::Error for ApiError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_map_to_protocol_statuses() {
        for code in ErrorCode::ALL {
            assert_eq!(ErrorCode::parse(code.as_str()), Some(*code));
            let json = serde_json::to_string(code).unwrap();
            assert_eq!(json, format!("\"{}\"", code.as_str()));
            assert!(matches!(code.status(), 400..=599));
        }
        assert_eq!(ErrorCode::PreconditionFailed.status(), 412);
        assert_eq!(ErrorCode::CursorTooOld.status(), 410);
        assert_eq!(ErrorCode::SchemaTooOld.status(), 426);
        assert_eq!(ErrorCode::PreconditionRequired.status(), 428);
    }

    #[test]
    fn api_error_body_shape() {
        let e = ApiError::new(ErrorCode::PreconditionFailed, "changed").with("last_seq", 815);
        let v: Value = serde_json::to_value(&e).unwrap();
        assert_eq!(v["error"], "precondition_failed");
        assert_eq!(v["last_seq"], 815);
        let back: ApiError = serde_json::from_value(v).unwrap();
        assert_eq!(back, e);
        assert_eq!(back.last_seq(), Some(815));
        assert_eq!(back.detail_str(details::LAST_SEQ), None);
    }

    #[test]
    fn statuses_match_the_protocol_table() {
        // PROTOCOL §4, row by row.
        let table: &[(u16, &[&str])] = &[
            (400, &["bad_request", "protocol_unsupported", "invalid_id", "invalid_collection"]),
            (
                401,
                &[
                    "token_expired",
                    "invalid_token",
                    "invalid_credentials",
                    "reauth_required",
                    "device_revoked",
                    "account_reset",
                ],
            ),
            (403, &["registration_closed", "invalid_invite", "email_unverified"]),
            (404, &["not_found"]),
            (409, &["email_taken", "upload_id_mismatch", "schema_not_newer", "devices_not_ready"]),
            (410, &["cursor_too_old", "batch_expired"]),
            (412, &["precondition_failed"]),
            (413, &["too_many_records", "request_too_large", "record_too_large"]),
            (426, &["protocol_too_old", "schema_too_old"]),
            (428, &["precondition_required"]),
            (429, &["rate_limited"]),
            (500, &["internal"]),
            (503, &["unavailable"]),
            (507, &["quota_exceeded"]),
        ];
        let mut listed = 0;
        for (status, names) in table {
            for name in *names {
                let code = ErrorCode::parse(name).unwrap_or_else(|| panic!("{name}"));
                assert_eq!(code.status(), *status, "{name}");
                listed += 1;
            }
        }
        assert_eq!(listed, ErrorCode::ALL.len());
        assert_eq!(ErrorCode::ALL.len(), 31);
        let retryable: Vec<_> = ErrorCode::ALL.iter().filter(|c| c.is_retryable()).collect();
        assert_eq!(retryable.len(), 3);
    }

    #[test]
    fn unreadable_or_unknown_errors_fall_back_to_the_status() {
        let known = ApiError::from_response(
            412,
            br#"{"error":"precondition_failed","message":"m","last_seq":9}"#,
        );
        assert_eq!(known.error, ErrorCode::PreconditionFailed);
        assert_eq!(known.last_seq(), Some(9));
        assert!(known.details.get(details::HTTP_STATUS).is_none());

        let unknown =
            ApiError::from_response(409, br#"{"error":"future_code","message":"m","x":1}"#);
        assert_eq!(unknown.error, ErrorCode::BadRequest);
        assert_eq!(unknown.message, "m");
        assert_eq!(unknown.detail_str(details::UNKNOWN_CODE), Some("future_code"));
        assert_eq!(unknown.detail_u64("x"), Some(1));
        assert_eq!(unknown.detail_u64(details::HTTP_STATUS), Some(409));

        let html = ApiError::from_response(502, b"<html>bad gateway</html>");
        assert_eq!(html.error, ErrorCode::Internal);
        assert!(html.error.is_retryable());
        assert_eq!(ApiError::from_response(401, b"").error, ErrorCode::InvalidToken);
        assert_eq!(ApiError::from_response(429, b"{}").error, ErrorCode::RateLimited);
        assert_eq!(ApiError::from_response(503, b"[]").error, ErrorCode::Unavailable);
        assert_eq!(ApiError::from_response(404, b"").error, ErrorCode::NotFound);
        assert_eq!(ApiError::from_response(418, b"").error, ErrorCode::BadRequest);
        assert!(!html.to_string().is_empty());
    }
}
