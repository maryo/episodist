//! Ed25519 keys for signing mutable DHT items: the free functions [`create_seed`], [`create_keypair`], [`sign`]
//! and [`verify`] are the equivalent of the static methods of jlibtorrent's `Ed25519` class.
//!
//! ```
//! use rlibtorrent::ed25519::{create_keypair, create_seed, sign, verify};
//!
//! let (public, secret) = create_keypair(&create_seed());
//! let signature = sign(b"hello", &public, &secret);
//! assert!(verify(&signature, b"hello", &public));
//! assert!(!verify(&signature, b"tampered", &public));
//! ```

use rlibtorrent_sys as sys;

/// A 32 byte public key.
pub type PublicKey = [u8; 32];
/// A 64 byte secret key.
pub type SecretKey = [u8; 64];
/// A 64 byte signature.
pub type Signature = [u8; 64];

/// A fresh random 32 byte seed.
pub fn create_seed() -> [u8; 32] {
    let mut seed = [0u8; 32];
    // SAFETY: seed is a valid 32 byte destination.
    unsafe { sys::rlt_ed25519_create_seed(seed.as_mut_ptr()) };
    seed
}

/// The key pair derived from a seed (the same seed always gives the same pair).
pub fn create_keypair(seed: &[u8; 32]) -> (PublicKey, SecretKey) {
    let (mut public, mut secret) = ([0u8; 32], [0u8; 64]);
    // SAFETY: seed is 32 readable bytes; public and secret are valid 32 and 64 byte destinations.
    unsafe {
        sys::rlt_ed25519_create_keypair(seed.as_ptr(), public.as_mut_ptr(), secret.as_mut_ptr())
    };
    (public, secret)
}

/// Signs a message.
pub fn sign(message: &[u8], public: &PublicKey, secret: &SecretKey) -> Signature {
    let mut sig = [0u8; 64];
    // SAFETY: message is a valid slice; the keys are 32 and 64 readable bytes; sig is 64 writable bytes.
    unsafe {
        sys::rlt_ed25519_sign(
            message.as_ptr(),
            message.len(),
            public.as_ptr(),
            secret.as_ptr(),
            sig.as_mut_ptr(),
        )
    };
    sig
}

/// True when `signature` is a valid signature of `message` by `public`.
pub fn verify(signature: &Signature, message: &[u8], public: &PublicKey) -> bool {
    // SAFETY: signature and public are 64 and 32 readable bytes; message is a valid slice.
    unsafe {
        sys::rlt_ed25519_verify(
            signature.as_ptr(),
            message.as_ptr(),
            message.len(),
            public.as_ptr(),
        ) != 0
    }
}

/// Derives a key from `public` by adding a 32 byte scalar (key blinding / hierarchical keys).
pub fn add_scalar_public(public: &PublicKey, scalar: &[u8; 32]) -> PublicKey {
    let mut out = [0u8; 32];
    // SAFETY: public and scalar are 32 readable bytes; out is 32 writable bytes.
    unsafe {
        sys::rlt_ed25519_add_scalar_public(public.as_ptr(), scalar.as_ptr(), out.as_mut_ptr())
    };
    out
}

/// The secret key matching [`add_scalar_public`].
pub fn add_scalar_secret(secret: &SecretKey, scalar: &[u8; 32]) -> SecretKey {
    let mut out = [0u8; 64];
    // SAFETY: secret is 64 readable bytes, scalar 32; out is 64 writable bytes.
    unsafe {
        sys::rlt_ed25519_add_scalar_secret(secret.as_ptr(), scalar.as_ptr(), out.as_mut_ptr())
    };
    out
}

/// A shared secret both sides derive from their own secret key and the other side's public key.
pub fn key_exchange(public: &PublicKey, secret: &SecretKey) -> [u8; 32] {
    let mut out = [0u8; 32];
    // SAFETY: public is 32 readable bytes, secret 64; out is 32 writable bytes.
    unsafe { sys::rlt_ed25519_key_exchange(public.as_ptr(), secret.as_ptr(), out.as_mut_ptr()) };
    out
}
