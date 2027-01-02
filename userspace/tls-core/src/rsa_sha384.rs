//! Public signature verification only. RustCrypto owns RSA arithmetic,
//! PKCS#1 encoding verification and SHA-384; no private key operation.
use ::rsa::{BigUint, Pkcs1v15Sign, RsaPublicKey};
use sha2::{Digest, Sha384};

pub(crate) fn verify(n: &[u8], e: &[u8], message: &[u8], signature: &[u8]) -> bool {
    // Match the existing bounded certificate-key sizes. Bound exponent and
    // encoded modulus before allocation, and require an exact signature size.
    if !(256..=512).contains(&n.len()) || n[0] == 0
        || (n.len()==256 && n[0]<0x80) || e.is_empty()
        || e.len() > 4 || e[0] == 0 || signature.len() != n.len() {
        return false;
    }
    let Ok(key) = RsaPublicKey::new_with_max_size(
        BigUint::from_bytes_be(n), BigUint::from_bytes_be(e), 4096,
    ) else {
        return false;
    };
    key.verify(Pkcs1v15Sign::new::<Sha384>(), &Sha384::digest(message), signature).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_public_inputs_and_signature_length() {
        let mut n=[0x81u8;256];
        let sig=[0u8;256];
        assert!(!verify(&n[..255],&[1,0,1],b"certificate",&sig));
        n[0]=0x7f;
        assert!(!verify(&n,&[1,0,1],b"certificate",&sig));
        n[0]=0x81;
        for e in [&[][..],&[0],&[1],&[2],&[0,1,0,1],&[1,0,0,0,1]] {
            assert!(!verify(&n,e,b"certificate",&sig));
        }
        assert!(!verify(&n,&[1,0,1],b"certificate",&sig[..255]));
        assert!(!verify(&n,&[1,0,1],b"certificate",&sig));
    }
}
