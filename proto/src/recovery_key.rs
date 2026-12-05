// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! The recovery key's text form (docs/milestones/M11.md J11; PHASE1 §4.12.1
//! ③ left the notation to M11). The key itself is 32 random bytes (RCK,
//! PROTOCOL §7); only this display form is defined here, once, for the UI
//! (`sara_app::account`) and for C++ (through the `client-ffi` auth bridge).
//!
//! **Format v1:** the 32 bytes as Crockford base32 (alphabet [`ALPHABET`],
//! most significant bit first, the last character carries one bit padded
//! with four zero bits = 52 characters) followed by a 4-character check —
//! the top 20 bits of CRC-32 (IEEE 802.3) over the 32 bytes — grouped by 4
//! and joined with `-`: 14 groups, shown as two lines of 7
//! ([`display_lines`]). The first 13 groups are exactly M10's display form
//! (`SaraSyncFormatRecoveryKey`), so [`parse`] also accepts that legacy
//! 13-group form (without a check).
//!
//! **Parsing** ignores ASCII case, whitespace and `-`, reads `O` as `0` and
//! `I`/`L` as `1` (Crockford), rejects anything else with the position of
//! the first bad character, rejects non-canonical padding bits and verifies
//! the check, so a typo is caught on the device before the rate-limited
//! `POST /v1/account/recover/begin`. The check is not a secret: it is a
//! function of the key and only catches typing errors — every error within
//! 3 consecutive characters (so every single-character typo) and every
//! adjacent transposition, for every key; other slips pass with probability
//! about 2^-20 (M11 WP2 review, tests below).

use std::fmt;

/// Recovery key length in bytes (PROTOCOL §7, `RCK`).
pub const KEY_LEN: usize = 32;
/// Groups of 4 characters in the v1 form (13 key groups + 1 check group).
pub const GROUPS: usize = 14;
/// Groups of M10's form (key only, no check).
pub const LEGACY_GROUPS: usize = 13;
/// Crockford base32 (no I, L, O, U).
pub const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

const KEY_CHARS: usize = 52; // ceil(256 / 5)
const CHECK_CHARS: usize = 4; // 20 bits

/// Why a typed recovery key was refused (C++ gets the [`code`](Self::code)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryKeyError {
    /// Nothing but separators.
    Empty,
    /// `index` = the character position in the typed text (0-based, in
    /// `char`s), `ch` = the character.
    BadCharacter { index: usize, ch: char },
    /// Neither 56 (v1) nor 52 (legacy) key characters after removing
    /// separators.
    WrongLength { chars: usize },
    /// The padding bits of the last key character are not zero.
    NonCanonical,
    /// The check group does not match the key (a typo).
    ChecksumMismatch,
}

impl RecoveryKeyError {
    /// Stable code for the FFI and logs.
    pub fn code(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::BadCharacter { .. } => "bad_character",
            Self::WrongLength { .. } => "wrong_length",
            Self::NonCanonical => "non_canonical",
            Self::ChecksumMismatch => "checksum",
        }
    }
}

impl fmt::Display for RecoveryKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadCharacter { index, ch } => write!(f, "bad_character at {index}: {ch:?}"),
            Self::WrongLength { chars } => write!(f, "wrong_length ({chars} characters)"),
            other => f.write_str(other.code()),
        }
    }
}

/// CRC-32 (IEEE 802.3: reflected polynomial `0xEDB88320`, init and final
/// xor `0xFFFF_FFFF`) — `crc32(b"123456789") == 0xCBF4_3926`.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn check_value(key: &[u8; KEY_LEN]) -> u32 {
    crc32(key) >> 12
}

/// The v1 display form: 14 groups of 4 joined by `-`.
pub fn format(key: &[u8; KEY_LEN]) -> String {
    let mut chars = Vec::with_capacity(KEY_CHARS + CHECK_CHARS);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for &byte in key {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            chars.push(ALPHABET[((buffer >> bits) & 31) as usize]);
        }
        buffer &= (1 << bits) - 1;
    }
    if bits > 0 {
        chars.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize]);
    }
    let check = check_value(key);
    for i in (0..CHECK_CHARS).rev() {
        chars.push(ALPHABET[((check >> (5 * i)) & 31) as usize]);
    }
    let mut out = String::with_capacity(chars.len() + GROUPS);
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        out.push(char::from(*c));
    }
    out
}

/// The v1 form split into the two display lines (7 groups each). Any other
/// input is returned as the first line unchanged.
pub fn display_lines(formatted: &str) -> [String; 2] {
    let groups: Vec<&str> = formatted.split('-').collect();
    if groups.len() != GROUPS {
        return [formatted.to_string(), String::new()];
    }
    [groups[..7].join("-"), groups[7..].join("-")]
}

fn value_of(c: char) -> Option<u8> {
    let c = match c.to_ascii_uppercase() {
        'O' => '0',
        'I' | 'L' => '1',
        other => other,
    };
    ALPHABET.iter().position(|&a| char::from(a) == c).map(|p| p as u8)
}

/// Parses a typed recovery key (v1 with check, or M10's legacy form).
pub fn parse(text: &str) -> Result<[u8; KEY_LEN], RecoveryKeyError> {
    let mut values = Vec::with_capacity(KEY_CHARS + CHECK_CHARS);
    for (index, ch) in text.chars().enumerate() {
        if ch == '-' || ch.is_whitespace() {
            continue;
        }
        match value_of(ch) {
            Some(v) => values.push(v),
            None => return Err(RecoveryKeyError::BadCharacter { index, ch }),
        }
    }
    let checked = match values.len() {
        0 => return Err(RecoveryKeyError::Empty),
        n if n == KEY_CHARS + CHECK_CHARS => true,
        KEY_CHARS => false,
        chars => return Err(RecoveryKeyError::WrongLength { chars }),
    };
    let mut key = [0u8; KEY_LEN];
    let mut out = 0usize;
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for &v in &values[..KEY_CHARS] {
        buffer = (buffer << 5) | u32::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            if out < KEY_LEN {
                key[out] = ((buffer >> bits) & 0xFF) as u8;
                out += 1;
            }
        }
        buffer &= (1 << bits) - 1;
    }
    // 52 × 5 = 260 bits: 256 key bits + 4 padding bits that must be zero.
    if out != KEY_LEN || bits != 4 || buffer != 0 {
        return Err(RecoveryKeyError::NonCanonical);
    }
    if checked {
        let mut check = 0u32;
        for &v in &values[KEY_CHARS..] {
            check = (check << 5) | u32::from(v);
        }
        if check != check_value(&key) {
            return Err(RecoveryKeyError::ChecksumMismatch);
        }
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vectors from an independent implementation (Python `zlib.crc32` +
    /// big-integer base32, `~/sara-build/m11/run/m11-a/recovery_ref.py`).
    const SEQ: &str = "000G-40R4-0M30-E209-185G-R38E-1W81-24GK-2GAH-C5RR-34D1-P70X-3RFG-J4K7";
    const ONES: &str = "ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZG-ZXPA";
    const ZEROS: &str = "0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-3455";

    fn seq_key() -> [u8; KEY_LEN] {
        let mut k = [0u8; KEY_LEN];
        for (i, b) in k.iter_mut().enumerate() {
            *b = i as u8;
        }
        k
    }

    /// SplitMix64 (no crates; same generator as the simulator's).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn key(&mut self) -> [u8; KEY_LEN] {
            let mut k = [0u8; KEY_LEN];
            for chunk in k.chunks_mut(8) {
                chunk.copy_from_slice(&self.next().to_le_bytes()[..chunk.len()]);
            }
            k
        }
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(&seq_key()), 0x9126_7E8A);
    }

    #[test]
    fn format_matches_the_reference_vectors() {
        assert_eq!(format(&seq_key()), SEQ);
        assert_eq!(format(&[0xFF; KEY_LEN]), ONES);
        assert_eq!(format(&[0u8; KEY_LEN]), ZEROS);
        assert_eq!(SEQ.split('-').count(), GROUPS);
        assert!(SEQ.split('-').all(|g| g.len() == 4));
    }

    #[test]
    fn round_trips_random_keys() {
        let mut rng = Rng(0x5EED_0011);
        for _ in 0..1000 {
            let key = rng.key();
            assert_eq!(parse(&format(&key)), Ok(key));
        }
    }

    #[test]
    fn parsing_tolerates_case_spaces_lines_and_lookalikes() {
        let key = seq_key();
        let lower = SEQ.to_ascii_lowercase();
        assert_eq!(parse(&lower), Ok(key));
        let spaced = SEQ.replace('-', " ");
        assert_eq!(parse(&spaced), Ok(key));
        let [a, b] = display_lines(SEQ);
        assert_eq!(parse(&format!("{a}\n{b}\n")), Ok(key));
        // O for 0, I and L for 1.
        let looks = SEQ.replace('0', "O").replace('1', "l");
        assert_eq!(parse(&looks), Ok(key));
        assert_eq!(parse(&SEQ.replace('1', "I")), Ok(key));
    }

    #[test]
    fn every_single_character_typo_is_caught() {
        let chars: Vec<char> = SEQ.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            if c == '-' {
                continue;
            }
            for &a in ALPHABET.iter() {
                let a = char::from(a);
                if a == c {
                    continue;
                }
                let mut typo = chars.clone();
                typo[i] = a;
                let typo: String = typo.into_iter().collect();
                assert!(parse(&typo).is_err(), "typo at {i} ({c} -> {a}) accepted");
            }
        }
    }

    #[test]
    fn adjacent_transpositions_are_caught() {
        let compact: Vec<char> = SEQ.chars().filter(|&c| c != '-').collect();
        for i in 0..compact.len() - 1 {
            if compact[i] == compact[i + 1] {
                continue;
            }
            let mut t = compact.clone();
            t.swap(i, i + 1);
            let t: String = t.into_iter().collect();
            assert!(parse(&t).is_err(), "transposition at {i} accepted");
        }
    }

    #[test]
    fn errors_say_what_is_wrong() {
        assert_eq!(parse(""), Err(RecoveryKeyError::Empty));
        assert_eq!(parse(" - -\n"), Err(RecoveryKeyError::Empty));
        assert_eq!(
            parse("000G-40R4-U"),
            Err(RecoveryKeyError::BadCharacter { index: 10, ch: 'U' })
        );
        assert_eq!(parse("000G-40R4"), Err(RecoveryKeyError::WrongLength { chars: 8 }));
        // ONES with a non-zero padding bit in the 52nd character (G = 10000b -> H = 10001b).
        let bad_pad = ONES.replacen("ZZZG", "ZZZH", 1);
        assert_eq!(parse(&bad_pad), Err(RecoveryKeyError::NonCanonical));
        let bad_check = SEQ.replace("J4K7", "J4K8");
        assert_eq!(parse(&bad_check), Err(RecoveryKeyError::ChecksumMismatch));
        assert_eq!(RecoveryKeyError::ChecksumMismatch.code(), "checksum");
    }

    #[test]
    fn m10_legacy_form_without_check_still_parses() {
        // M10's SaraSyncFormatRecoveryKey output = the first 13 groups.
        let legacy: String = SEQ.split('-').take(LEGACY_GROUPS).collect::<Vec<_>>().join("-");
        assert_eq!(parse(&legacy), Ok(seq_key()));
    }

    #[test]
    fn display_lines_split_seven_and_seven() {
        let [a, b] = display_lines(SEQ);
        assert_eq!(a, "000G-40R4-0M30-E209-185G-R38E-1W81");
        assert_eq!(b, "24GK-2GAH-C5RR-34D1-P70X-3RFG-J4K7");
        assert_eq!(display_lines("short"), ["short".to_string(), String::new()]);
    }

    // --- M11 WP2 review additions ---------------------------------------------

    /// The check's change for a key change `e` (CRC-32 is affine:
    /// `crc(k ^ e) = crc(k) ^ crc(e) ^ crc(0)`), so a typo pattern is caught
    /// for every key exactly when its delta is non-zero.
    fn check_delta_of_bit(bit: usize) -> u32 {
        let mut e = [0u8; KEY_LEN];
        e[bit / 8] = 0x80 >> (bit % 8);
        (crc32(&e) ^ crc32(&[0u8; KEY_LEN])) >> 12
    }

    /// GF(2) rank of 20-bit vectors.
    fn rank(vectors: &[u32]) -> usize {
        let mut rows = vectors.to_vec();
        let mut r = 0;
        for bit in (0..20).rev() {
            let Some(p) = (r..rows.len()).find(|&i| rows[i] >> bit & 1 == 1) else { continue };
            rows.swap(r, p);
            for i in 0..rows.len() {
                if i != r && rows[i] >> bit & 1 == 1 {
                    rows[i] ^= rows[r];
                }
            }
            r += 1;
        }
        r
    }

    #[test]
    fn any_error_within_three_consecutive_key_characters_is_caught_for_every_key() {
        // Key bits 5c..5c+14 = characters c..c+2 (the 52nd character carries
        // key bit 255 + 4 padding bits, which `NonCanonical` covers). Full
        // rank = no non-zero error in that window leaves the check unchanged,
        // whatever the key (the delta does not depend on the key).
        let deltas: Vec<u32> = (0..KEY_LEN * 8).map(check_delta_of_bit).collect();
        let window = |c: usize, n: usize| -> Vec<u32> {
            (5 * c..(5 * (c + n)).min(KEY_LEN * 8)).map(|b| deltas[b]).collect()
        };
        for c in 0..KEY_CHARS - 2 {
            let bits = window(c, 3);
            assert_eq!(
                rank(&bits),
                bits.len(),
                "an error in characters {c}..={} slips through",
                c + 2
            );
        }
        // Four characters = 20 error bits against a 20-bit check: 28 of the
        // 49 windows leave 1 or 3 of their 2^20 - 1 non-zero patterns
        // undetected (found by this review), so a random 4-character slip
        // passes with probability < 3 · 2^-20. Pinned so it never gets worse.
        let mut deficient = 0;
        let mut worst = 0;
        for c in 0..KEY_CHARS - 3 {
            let bits = window(c, 4);
            let missing = bits.len() - rank(&bits);
            deficient += usize::from(missing > 0);
            worst = worst.max(missing);
        }
        assert_eq!((deficient, worst), (28, 2), "4-character windows with undetected patterns");
    }

    #[test]
    fn every_adjacent_transposition_is_caught_for_every_key() {
        // Swapping characters i and i+1 with values a, b xors d = a ^ b into
        // both; try every position (incl. across the key/check boundary) and
        // every d, not only the pairs one sample key happens to contain.
        let compact: Vec<char> = SEQ.chars().filter(|&c| c != '-').collect();
        let values: Vec<u8> = compact.iter().map(|&c| value_of(c).unwrap()).collect();
        for i in 0..values.len() - 1 {
            for d in 1u8..32 {
                let mut v = values.clone();
                v[i] ^= d;
                v[i + 1] ^= d;
                let typo: String = v.iter().map(|&x| char::from(ALPHABET[x as usize])).collect();
                assert!(parse(&typo).is_err(), "pattern d={d} at {i} accepted");
            }
        }
    }

    #[test]
    fn bad_character_positions_count_chars_not_bytes() {
        // A Hangul syllable (3 UTF-8 bytes) before the error must not shift
        // the reported position: the UI shows "N번째 글자".
        assert_eq!(parse("한"), Err(RecoveryKeyError::BadCharacter { index: 0, ch: '한' }));
        assert_eq!(
            parse("000G-40R4-한"),
            Err(RecoveryKeyError::BadCharacter { index: 10, ch: '한' })
        );
        // Full-width forms from an IME and the excluded U are refused.
        assert_eq!(parse("Ａ"), Err(RecoveryKeyError::BadCharacter { index: 0, ch: 'Ａ' }));
        assert_eq!(parse("u"), Err(RecoveryKeyError::BadCharacter { index: 0, ch: 'u' }));
        // A bad character wins over a wrong length (the first problem the
        // user can see).
        assert_eq!(parse("00*"), Err(RecoveryKeyError::BadCharacter { index: 2, ch: '*' }));
    }

    #[test]
    fn unicode_spaces_and_tabs_are_separators() {
        // NBSP and the ideographic space (Korean IMEs in full-width mode).
        let key = seq_key();
        assert_eq!(parse(&SEQ.replace('-', "\u{3000}")), Ok(key));
        assert_eq!(parse(&SEQ.replace('-', "\u{a0}")), Ok(key));
        assert_eq!(parse(&SEQ.replace('-', "\t")), Ok(key));
        assert_eq!(parse(&format!("  {SEQ}\r\n")), Ok(key));
    }

    #[test]
    fn wrong_lengths_report_the_key_character_count() {
        let compact: String = SEQ.chars().filter(|&c| c != '-').collect();
        for n in [1, 51, 53, 55, 57, 104] {
            let text: String = compact.chars().cycle().take(n).collect();
            assert_eq!(parse(&text), Err(RecoveryKeyError::WrongLength { chars: n }), "{n}");
        }
    }

    #[test]
    fn every_random_key_also_parses_in_the_m10_form_and_from_display_lines() {
        let mut rng = Rng(0x00C0_FFEE);
        for _ in 0..200 {
            let key = rng.key();
            let v1 = format(&key);
            let legacy = v1.split('-').take(LEGACY_GROUPS).collect::<Vec<_>>().join("-");
            assert_eq!(parse(&legacy), Ok(key));
            let [a, b] = display_lines(&v1);
            assert_eq!(a.split('-').count(), 7);
            assert_eq!(b.split('-').count(), 7);
            assert_eq!(parse(&format!("{a}\n{b}")), Ok(key));
        }
    }
}
