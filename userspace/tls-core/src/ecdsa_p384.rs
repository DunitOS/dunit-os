//! Signature verification only. RustCrypto owns P-384 field/scalar arithmetic,
//! SEC1 point validation, DER ECDSA decoding and SHA-384.
use p384::ecdsa::{signature::Verifier, Signature, VerifyingKey};

pub(crate) fn valid_public_key(sec1: &[u8]) -> bool {
    sec1.len() == 97 && sec1[0] == 4 && VerifyingKey::from_sec1_bytes(sec1).is_ok()
}

pub(crate) fn verify_sha384(sec1: &[u8], message: &[u8], signature_der: &[u8]) -> bool {
    // Limit to the SEC1 form and ECDSA DER accepted by this certificate path.
    // 2 integers of at most 49 bytes plus 6 framing bytes.
    if sec1.len() != 97 || sec1[0] != 4 || !(8..=104).contains(&signature_der.len()) {
        return false;
    }
    let Ok(key) = VerifyingKey::from_sec1_bytes(sec1) else { return false; };
    let Ok(signature) = Signature::from_der(signature_der) else { return false; };
    // Verify the exact message. In TLS this includes the TLS 1.3 context and
    // cipher-suite transcript hash; it is NOT SHA-256-prehashed for P-384.
    key.verify(message, &signature).is_ok()
}
