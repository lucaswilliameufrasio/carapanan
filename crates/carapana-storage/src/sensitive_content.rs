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

#[cfg(test)]
mod tests {
    use super::{MARKERS, PrivateKeyMarkerStream, contains_private_key_pem_marker};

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
}
