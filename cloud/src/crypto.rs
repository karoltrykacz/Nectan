use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, Generate, Payload},
};

pub const CHACHA20_NONCE_LEN: usize = 12;
pub const CHACHA20_TAG_LEN: usize = 16;
pub const CHACHA20_KEY_LEN: usize = 32;

pub const SALT_LEN: usize = 16;
pub const CHALLENGE_LEN: usize = 32;
pub const SEALED_KEY_LEN: usize =
    CHACHA20_NONCE_LEN + CHACHA20_KEY_LEN + CHACHA20_TAG_LEN;

/// Seal data with random nonce
pub fn seal(
    cipher: &ChaCha20Poly1305,
    aad: &[u8],
    msg: &[u8],
) -> Vec<u8> {
    let nonce = Nonce::generate();
    let mut out = nonce.to_vec();
    out.extend(cipher.encrypt(&nonce, Payload { msg, aad }).unwrap());
    out
}

/// Open sealed data
pub fn open(
    cipher: &ChaCha20Poly1305,
    aad: &[u8],
    blob: &[u8],
) -> Option<Vec<u8>> {
    let (nonce, ct) = blob.split_at_checked(CHACHA20_NONCE_LEN)?;
    let nonce = Nonce::try_from(nonce).ok()?;
    cipher.decrypt(&nonce, Payload { msg: ct, aad }).ok()
}

/// Builds a 12-byte nonce from a monotonic counter `n`.
///
/// # Security
/// Callers **must** ensure `counter` never repeats under the same encryption key
pub fn nonce_from_counter(counter: u64) -> Nonce {
    let mut b = [0u8; 12];
    b[..8].copy_from_slice(&counter.to_le_bytes());
    Nonce::from(b)
}
