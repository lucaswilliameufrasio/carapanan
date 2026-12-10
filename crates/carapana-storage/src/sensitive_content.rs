//! Narrow deny rules only; a non-match never proves content is safe to share.

const MARKERS: [&[u8]; 7] = [
    b"-----BEGIN PRIVATE KEY-----",
    b"-----BEGIN ENCRYPTED PRIVATE KEY-----",
    b"-----BEGIN RSA PRIVATE KEY-----",
    b"-----BEGIN DSA PRIVATE KEY-----",
    b"-----BEGIN EC PRIVATE KEY-----",
    b"-----BEGIN OPENSSH PRIVATE KEY-----",
    b"-----BEGIN PGP PRIVATE KEY BLOCK-----",
];

/// Returns whether bytes contain one of a small set of private-key PEM markers.
/// A negative result does not mean the input is safe to persist or share.
pub fn contains_private_key_pem_marker(bytes: &[u8]) -> bool {
    MARKERS
        .iter()
        .any(|marker| bytes.windows(marker.len()).any(|window| window == *marker))
}

/// Bounded streaming deny rule. A non-match does not establish content safety.
#[derive(Default)]
pub struct PrivateKeyMarkerStream {
    matched: [usize; MARKERS.len()],
    detected: bool,
}

impl PrivateKeyMarkerStream {
    /// Inspect the next bytes in the same stream; do not combine independent streams.
    pub fn scan(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            for (index, marker) in MARKERS.iter().enumerate() {
                let mut prefix = self.matched[index];
                while prefix > 0 && marker[prefix] != byte {
                    let previous = prefix;
                    prefix = 0;
                    for length in (1..previous).rev() {
                        if marker[..previous].ends_with(&marker[..length]) {
                            prefix = length;
                            break;
                        }
                    }
                }
                if marker[prefix] == byte {
                    prefix += 1;
                }
                if prefix == marker.len() {
                    self.detected = true;
                    prefix = 0;
                }
                self.matched[index] = prefix;
            }
        }
    }

    pub(crate) fn detected(&self) -> bool {
        self.detected
    }

    /// Length of the current suffix that might still become a known marker.
    pub(crate) fn pending_prefix_len(&self) -> usize {
        self.matched.iter().copied().max().unwrap_or(0)
    }

    /// Refuse a complete marker or a substantial prefix at a stream boundary.
    pub fn detected_or_incomplete(&self) -> bool {
        self.detected
            || self
                .matched
                .iter()
                .any(|length| *length >= b"-----BEGIN ".len())
    }
}

const SECRET_NAME_SUFFIXES: [&[u8]; 4] = [b"API_KEY", b"TOKEN", b"PASSWORD", b"SECRET"];

/// What a sink may conclude about bytes. There is no safe variant.
/// A known form is restricted. Everything else stays unclassified.
/// Neither variant authorizes release to a provider, log, or artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentRelease {
    RestrictedKnownForm,
    Unclassified,
}

impl ContentRelease {
    pub fn may_leave_the_machine(self) -> bool {
        match self {
            ContentRelease::RestrictedKnownForm | ContentRelease::Unclassified => false,
        }
    }
}

/// Classify a complete buffer.
/// A result of [`ContentRelease::Unclassified`] is not permission to release the bytes.
pub fn classify_release(bytes: &[u8]) -> ContentRelease {
    if contains_private_key_pem_marker(bytes)
        || contains_known_secret_assignment(bytes)
        || contains_bearer_credential(bytes)
    {
        ContentRelease::RestrictedKnownForm
    } else {
        ContentRelease::Unclassified
    }
}

/// Whether a complete buffer matches a private-key marker or another known secret form.
/// False does not mean the bytes are safe to release.
pub fn release_is_restricted(bytes: &[u8]) -> bool {
    match classify_release(bytes) {
        ContentRelease::RestrictedKnownForm => true,
        ContentRelease::Unclassified => false,
    }
}

fn contains_known_secret_assignment(bytes: &[u8]) -> bool {
    let mut index = 0;
    while index < bytes.len() {
        let line_end = match bytes[index..].iter().position(|byte| *byte == b'\n') {
            Some(offset) => index + offset,
            None => bytes.len(),
        };
        if line_has_secret_assignment(&bytes[index..line_end]) {
            return true;
        }
        if line_end == bytes.len() {
            break;
        }
        index = line_end + 1;
    }
    false
}

fn line_has_secret_assignment(line: &[u8]) -> bool {
    let mut index = 0;
    while index < line.len() && (line[index] == b' ' || line[index] == b'\t') {
        index += 1;
    }
    if line[index..].starts_with(b"export ") {
        index += b"export ".len();
        while index < line.len() && (line[index] == b' ' || line[index] == b'\t') {
            index += 1;
        }
    }
    let name_start = index;
    if index >= line.len() || !is_name_start(line[index]) {
        return false;
    }
    index += 1;
    while index < line.len() && is_name_continue(line[index]) {
        index += 1;
    }
    if index >= line.len() || line[index] != b'=' {
        return false;
    }
    let name = &line[name_start..index];
    if !name_is_known_secret(name) {
        return false;
    }
    index += 1;
    while index < line.len() {
        let byte = line[index];
        if byte != b' ' && byte != b'\t' && byte != b'\r' {
            return true;
        }
        index += 1;
    }
    false
}

fn is_name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_name_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn name_is_known_secret(name: &[u8]) -> bool {
    for suffix in SECRET_NAME_SUFFIXES {
        if name.len() < suffix.len() {
            continue;
        }
        let start = name.len() - suffix.len();
        if start > 0 && name[start - 1] != b'_' {
            continue;
        }
        let mut matches_suffix = true;
        for (offset, expected) in suffix.iter().enumerate() {
            if name[start + offset].to_ascii_uppercase() != *expected {
                matches_suffix = false;
                break;
            }
        }
        if matches_suffix {
            return true;
        }
    }
    false
}

fn contains_bearer_credential(bytes: &[u8]) -> bool {
    const PREFIX: &[u8] = b"Bearer ";
    let mut index = 0;
    while index + PREFIX.len() < bytes.len() {
        if bytes[index..].starts_with(PREFIX) {
            let mut value_len = 0;
            let mut cursor = index + PREFIX.len();
            while cursor < bytes.len() && is_credential_byte(bytes[cursor]) {
                value_len += 1;
                cursor += 1;
            }
            if value_len >= 20 {
                return true;
            }
        }
        index += 1;
    }
    false
}

fn is_credential_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'+' | b'/' | b'=')
}

const SECRET_FORM_CARRY: usize = 64;

/// Latches a known secret form across chunk boundaries.
/// Bytes that later leave a retained tail stay latched.
/// A carry that never completes a known form does not make those bytes safe.
#[derive(Clone, Debug, Default)]
pub struct SecretFormStream {
    detected: bool,
    carry: Vec<u8>,
}

impl SecretFormStream {
    /// Inspect the next bytes of one stream. Do not combine independent streams.
    pub fn scan(&mut self, bytes: &[u8]) {
        if self.detected || bytes.is_empty() {
            return;
        }
        let mut window = Vec::with_capacity(self.carry.len() + bytes.len());
        window.extend_from_slice(&self.carry);
        window.extend_from_slice(bytes);
        if release_is_restricted(&window) {
            self.detected = true;
            self.carry.clear();
            return;
        }
        let start = window.len().saturating_sub(SECRET_FORM_CARRY);
        self.carry.clear();
        self.carry.extend_from_slice(&window[start..]);
    }

    pub fn detected(&self) -> bool {
        self.detected
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ContentRelease, MARKERS, PrivateKeyMarkerStream, SecretFormStream, classify_release,
        contains_private_key_pem_marker, release_is_restricted,
    };

    #[test]
    fn complete_marker_detection_matches_buffer_for_chunk_boundaries_and_overlaps() {
        for marker in MARKERS {
            let mut fixtures = Vec::new();
            fixtures.push(marker.to_vec());
            for prefix_len in 0..marker.len() {
                let mut input = marker[..prefix_len].to_vec();
                input.extend_from_slice(marker);
                input.extend_from_slice(b" synthetic suffix");
                fixtures.push(input);
            }
            let mut near_miss = marker.to_vec();
            near_miss[marker.len() - 1] = b'!';
            fixtures.push(near_miss);
            for input in fixtures {
                let expected = contains_private_key_pem_marker(&input);
                for width in 1..=input.len() {
                    let mut stream = PrivateKeyMarkerStream::default();
                    for chunk in input.chunks(width) {
                        stream.scan(chunk);
                    }
                    assert_eq!(stream.detected(), expected, "width={width}");
                }
            }
        }
    }

    #[test]
    fn substantial_incomplete_prefix_is_not_declared_safe_at_boundary() {
        for marker in MARKERS {
            for end in b"-----BEGIN ".len()..marker.len() {
                let mut stream = PrivateKeyMarkerStream::default();
                for byte in marker[..end].chunks(1) {
                    stream.scan(byte);
                }
                assert!(!stream.detected());
                assert!(stream.detected_or_incomplete());
            }
        }
        let mut public = PrivateKeyMarkerStream::default();
        public.scan(b"-----BEGIN PUBLIC KEY-----");
        assert!(!public.detected_or_incomplete());
        let mut pgp_public = PrivateKeyMarkerStream::default();
        pgp_public.scan(b"-----BEGIN PGP PUBLIC KEY BLOCK-----");
        assert!(!pgp_public.detected());
        assert!(!pgp_public.detected_or_incomplete());
        assert!(!contains_private_key_pem_marker(
            b"-----BEGIN PGP PUBLIC KEY BLOCK-----"
        ));
        assert!(contains_private_key_pem_marker(
            b"-----BEGIN PGP PRIVATE KEY BLOCK-----"
        ));
    }

    #[test]
    fn known_secret_forms_are_restricted_and_unclassified_bytes_may_not_leave() {
        fn assert_restricted(input: &[u8]) {
            assert_eq!(classify_release(input), ContentRelease::RestrictedKnownForm);
            assert!(!classify_release(input).may_leave_the_machine());
            assert!(release_is_restricted(input));
        }
        fn assert_unclassified(input: &[u8]) {
            assert_eq!(classify_release(input), ContentRelease::Unclassified);
            assert!(!classify_release(input).may_leave_the_machine());
            assert!(!release_is_restricted(input));
        }
        assert_restricted(b"API_KEY=synthetic-value");
        assert_restricted(b"export TOKEN=synthetic-value");
        assert_restricted(b"password=synthetic-value");
        assert_restricted(b"MY_SECRET=synthetic-value");
        assert_restricted(b"prefix\nAPI_KEY=synthetic-value\nsuffix");
        assert_restricted(b"Bearer synthetic-token-value-ok");
        assert_restricted(b"-----BEGIN OPENSSH PRIVATE KEY-----");
        assert_unclassified(b"fix the failing test and keep the existing behavior");
        assert_unclassified(b"API_KEY=");
        assert_unclassified(b"API_KEY=   ");
        assert_unclassified(b"TOKENIZE=synthetic-value");
        assert_unclassified(b"NOTAPI_KEY=synthetic-value");
        assert_unclassified(b"the password is discussed in prose");
        assert_unclassified(b"Bearer of the document");
        assert_unclassified(b"Bearer short-token");
        assert_unclassified(b"-----BEGIN PUBLIC KEY-----");
        assert_unclassified(b"-----BEGIN PGP PUBLIC KEY BLOCK-----");
    }

    #[test]
    fn secret_form_stream_latches_a_form_split_across_chunks() {
        let forms: [&[u8]; 3] = [
            b"API_KEY=synthetic-value",
            b"export TOKEN=synthetic-value",
            b"Bearer synthetic-token-value-ok",
        ];
        for form in forms {
            for split in 1..form.len() {
                let mut stream = SecretFormStream::default();
                stream.scan(&form[..split]);
                if release_is_restricted(&form[..split]) {
                    assert!(stream.detected());
                    continue;
                }
                assert!(!stream.detected());
                stream.scan(&form[split..]);
                assert!(stream.detected());
            }
            let mut one_byte = SecretFormStream::default();
            for byte in form.chunks(1) {
                one_byte.scan(byte);
            }
            assert!(one_byte.detected());
        }
        let mut ordinary = SecretFormStream::default();
        for byte in b"TOKENIZE=synthetic-value".chunks(1) {
            ordinary.scan(byte);
        }
        assert!(!ordinary.detected());
        let mut public_key = SecretFormStream::default();
        public_key.scan(b"-----BEGIN PUBLIC KEY-----");
        assert!(!public_key.detected());
    }
}
