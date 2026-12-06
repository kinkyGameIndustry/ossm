//! Encrypted, authenticated WebSocket sessions.
//!
//! Every client must know the machine's [`AccessKey`] (32 random bytes). The
//! key itself is never sent:
//!
//! 1. The server sends a random 16 byte salt (`handshake` message, plain text).
//! 2. The client answers with its own salt and a proof:
//!    `HMAC-SHA256(key, "ossm-ws-v2 client" || server salt || client salt)`.
//! 3. Both derive two session keys with
//!    `HKDF-SHA256(key, salt = server salt || client salt, info = "ossm-ws-v2 keys")`:
//!    the first 32 bytes encrypt server → client, the next 32 client → server.
//! 4. From then on every message is a binary frame with the JSON message
//!    encrypted with ChaCha20-Poly1305 (RFC 8439): `ciphertext || 16 byte tag`.
//!    The nonce is a per-direction message counter: 4 zero bytes followed by
//!    the counter as 64 bit little endian, starting at 0.
//!
//! A client that can decrypt the first message (`hello`) knows it talks to the
//! machine; a message that does not decrypt ends the connection. Fresh salts
//! per connection mean recorded traffic can not be replayed.

use base64::Engine as _;
use chacha20poly1305::aead::AeadInPlace;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, Tag};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// The secret every client needs to connect.
pub type AccessKey = [u8; 32];

pub const SALT_LENGTH: usize = 16;
pub const PROOF_LENGTH: usize = 32;
pub const TAG_LENGTH: usize = 16;
/// Length of an [`AccessKey`] as text (base64url without padding).
pub const KEY_TEXT_LENGTH: usize = 43;

const PROOF_LABEL: &[u8] = b"ossm-ws-v2 client";
const KEYS_LABEL: &[u8] = b"ossm-ws-v2 keys";

const BASE64URL: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The key as text, e.g. for a QR code or `#key=` in the viewer address.
pub fn encode_key(key: &AccessKey) -> heapless::String<KEY_TEXT_LENGTH> {
    let mut buf = [0u8; KEY_TEXT_LENGTH];
    let len = BASE64URL
        .encode_slice(key, &mut buf)
        .expect("32 bytes are 43 base64 characters");
    let mut out = heapless::String::new();
    let _ = out.push_str(core::str::from_utf8(&buf[..len]).unwrap_or(""));
    out
}

/// Parse [`encode_key`]'s format.
pub fn decode_key(text: &str) -> Option<AccessKey> {
    let mut key = [0u8; 34];
    match BASE64URL.decode_slice(text.trim(), &mut key) {
        Ok(32) => key[..32].try_into().ok(),
        _ => None,
    }
}

fn proof_mac(key: &AccessKey, server_salt: &[u8], client_salt: &[u8]) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(PROOF_LABEL);
    mac.update(server_salt);
    mac.update(client_salt);
    mac
}

/// What a client sends to prove it knows `key`.
pub fn client_proof(key: &AccessKey, server_salt: &[u8], client_salt: &[u8]) -> [u8; PROOF_LENGTH] {
    proof_mac(key, server_salt, client_salt)
        .finalize()
        .into_bytes()
        .into()
}

/// Checks a client's proof, in constant time.
pub fn verify_proof(key: &AccessKey, server_salt: &[u8], client_salt: &[u8], proof: &[u8]) -> bool {
    proof_mac(key, server_salt, client_salt)
        .verify_slice(proof)
        .is_ok()
}

/// One direction of an encrypted session.
pub struct Cipher {
    aead: ChaCha20Poly1305,
    counter: u64,
}

/// The server's `(send, receive)` ciphers for a session.
pub fn server_ciphers(key: &AccessKey, server_salt: &[u8], client_salt: &[u8]) -> (Cipher, Cipher) {
    let (to_client, to_server) = session_keys(key, server_salt, client_salt);
    (Cipher::new(&to_client), Cipher::new(&to_server))
}

/// The client's `(send, receive)` ciphers for a session.
pub fn client_ciphers(key: &AccessKey, server_salt: &[u8], client_salt: &[u8]) -> (Cipher, Cipher) {
    let (to_client, to_server) = session_keys(key, server_salt, client_salt);
    (Cipher::new(&to_server), Cipher::new(&to_client))
}

/// `(server → client, client → server)` keys
fn session_keys(key: &AccessKey, server_salt: &[u8], client_salt: &[u8]) -> ([u8; 32], [u8; 32]) {
    let mut salt = [0u8; 2 * SALT_LENGTH];
    salt[..server_salt.len().min(SALT_LENGTH)]
        .copy_from_slice(&server_salt[..server_salt.len().min(SALT_LENGTH)]);
    salt[SALT_LENGTH..SALT_LENGTH + client_salt.len().min(SALT_LENGTH)]
        .copy_from_slice(&client_salt[..client_salt.len().min(SALT_LENGTH)]);
    let mut okm = [0u8; 64];
    Hkdf::<Sha256>::new(Some(&salt), key)
        .expand(KEYS_LABEL, &mut okm)
        .expect("64 bytes is a valid HKDF-SHA256 output length");
    let mut first = [0u8; 32];
    let mut second = [0u8; 32];
    first.copy_from_slice(&okm[..32]);
    second.copy_from_slice(&okm[32..]);
    (first, second)
}

impl Cipher {
    fn new(key: &[u8; 32]) -> Self {
        Self {
            aead: ChaCha20Poly1305::new(key.into()),
            counter: 0,
        }
    }

    fn next_nonce(&mut self) -> Option<Nonce> {
        let mut nonce = [0u8; 12];
        nonce[4..].copy_from_slice(&self.counter.to_le_bytes());
        // A nonce must never repeat
        self.counter = self.counter.checked_add(1)?;
        Some(nonce.into())
    }

    /// Encrypts `buf[..len]` in place and appends the tag. `buf` needs
    /// [`TAG_LENGTH`] spare bytes. Returns the sealed length.
    pub fn seal(&mut self, buf: &mut [u8], len: usize) -> Option<usize> {
        if buf.len() < len + TAG_LENGTH {
            return None;
        }
        let nonce = self.next_nonce()?;
        let tag = self
            .aead
            .encrypt_in_place_detached(&nonce, &[], &mut buf[..len])
            .ok()?;
        buf[len..len + TAG_LENGTH].copy_from_slice(&tag);
        Some(len + TAG_LENGTH)
    }

    /// Decrypts `ciphertext || tag` in place. `None` if it was not sent by
    /// the peer of this session, or out of order.
    pub fn open<'a>(&mut self, buf: &'a mut [u8]) -> Option<&'a [u8]> {
        let len = buf.len().checked_sub(TAG_LENGTH)?;
        let nonce = self.next_nonce()?;
        let (data, tag) = buf.split_at_mut(len);
        let tag = Tag::clone_from_slice(tag);
        self.aead
            .decrypt_in_place_detached(&nonce, &[], data, &tag)
            .ok()?;
        Some(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shared with the viewer and `scripts/ossm_secure.py`: they check the
    /// same values, so all implementations agree.
    const KEY: AccessKey = [7u8; 32];
    const SERVER_SALT: [u8; 16] = [1u8; 16];
    const CLIENT_SALT: [u8; 16] = [2u8; 16];

    fn hex(bytes: &[u8]) -> alloc::string::String {
        use core::fmt::Write;
        let mut out = alloc::string::String::new();
        for byte in bytes {
            let _ = write!(out, "{:02x}", byte);
        }
        out
    }

    #[test]
    fn key_text_round_trip() {
        let text = encode_key(&KEY);
        assert_eq!(text.len(), KEY_TEXT_LENGTH);
        assert_eq!(text.as_str(), "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc");
        assert_eq!(decode_key(&text), Some(KEY));
        assert_eq!(decode_key("too short"), None);
    }

    #[test]
    fn proof_is_checked() {
        let proof = client_proof(&KEY, &SERVER_SALT, &CLIENT_SALT);
        assert!(verify_proof(&KEY, &SERVER_SALT, &CLIENT_SALT, &proof));
        assert!(!verify_proof(&[8u8; 32], &SERVER_SALT, &CLIENT_SALT, &proof));
        assert!(!verify_proof(&KEY, &CLIENT_SALT, &SERVER_SALT, &proof));
        assert!(!verify_proof(&KEY, &SERVER_SALT, &CLIENT_SALT, &proof[..16]));
    }

    #[test]
    fn messages_round_trip_in_order_only() {
        let (mut server_send, mut server_receive) = server_ciphers(&KEY, &SERVER_SALT, &CLIENT_SALT);
        let (mut client_send, mut client_receive) = client_ciphers(&KEY, &SERVER_SALT, &CLIENT_SALT);

        for text in [&b"{\"type\":\"hello\"}"[..], b"second"] {
            let mut buf = [0u8; 64];
            buf[..text.len()].copy_from_slice(text);
            let len = server_send.seal(&mut buf, text.len()).unwrap();
            assert_eq!(client_receive.open(&mut buf[..len]), Some(text));
        }

        let mut first = [0u8; 32];
        first[..2].copy_from_slice(b"ab");
        let first_len = client_send.seal(&mut first, 2).unwrap();
        let mut second = [0u8; 32];
        second[..2].copy_from_slice(b"cd");
        let second_len = client_send.seal(&mut second, 2).unwrap();
        // Replayed or reordered messages fail
        assert_eq!(server_receive.open(&mut second[..second_len]), None);
        let _ = first_len;
    }

    #[test]
    fn tampering_is_detected() {
        let (mut send, _) = server_ciphers(&KEY, &SERVER_SALT, &CLIENT_SALT);
        let (_, mut receive) = client_ciphers(&KEY, &SERVER_SALT, &CLIENT_SALT);
        let mut buf = [0u8; 32];
        buf[..5].copy_from_slice(b"hello");
        let len = send.seal(&mut buf, 5).unwrap();
        buf[0] ^= 1;
        assert_eq!(receive.open(&mut buf[..len]), None);
    }

    /// The values other implementations are checked against
    #[test]
    fn known_values() {
        assert_eq!(
            hex(&client_proof(&KEY, &SERVER_SALT, &CLIENT_SALT)),
            KNOWN_PROOF
        );
        let (mut send, _) = server_ciphers(&KEY, &SERVER_SALT, &CLIENT_SALT);
        let mut buf = [0u8; 64];
        buf[..5].copy_from_slice(b"hello");
        let len = send.seal(&mut buf, 5).unwrap();
        assert_eq!(hex(&buf[..len]), KNOWN_FIRST_MESSAGE);
        let (mut send, _) = client_ciphers(&KEY, &SERVER_SALT, &CLIENT_SALT);
        let mut buf = [0u8; 64];
        buf[..5].copy_from_slice(b"hello");
        let len = send.seal(&mut buf, 5).unwrap();
        assert_eq!(hex(&buf[..len]), KNOWN_FIRST_CLIENT_MESSAGE);
    }

    const KNOWN_PROOF: &str =
        "e36475d621aa1521c9cd1a904018c877ae21ab62926709b63c6afb879818508e";
    const KNOWN_FIRST_MESSAGE: &str = "214b920a6e5964067296c7954a5ea6c883fde55425";
    const KNOWN_FIRST_CLIENT_MESSAGE: &str = "d58544335b6f376c53c92bceddb095e4ddf4754e97";
}
