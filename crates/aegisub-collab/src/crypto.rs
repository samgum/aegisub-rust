//! Wire-compatible cryptographic primitives for Aegisub real-time collaboration.
//!
//! Matches upstream `samgum/Aegisub` (`libaegisub/collab/crypto.cpp`) byte-for-byte:
//! - SHA-256, HMAC-SHA256, HKDF-SHA256 (empty salt expands to 32 zero bytes)
//! - AES-256-GCM (12-byte nonce, ciphertext || 16-byte authentication tag, constant-time verification)
//! - `seal_payload` / `open_payload` (`nonce12 || ct || tag16`, 28-byte overhead)
//! - Base64Url encoding (no padding) and forgiving decoding (accepts `-_`, `+/`, ignores `=\r\n `)
//! - Zero-knowledge invite key wrapping (`sgmy-invite-wrap:<NORMALIZED_ROOM>`, info `"aegisub-sync-v1"`)

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use base64::Engine as _;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// 256-bit symmetric room or wrapping key.
pub type Key256 = [u8; 32];

/// 96-bit AES-GCM nonce.
pub type Nonce96 = [u8; 12];

/// 31-character unambiguous alphabet for single-use invite codes (`SGMY-XXXX-XXXX`).
/// Omits visually ambiguous characters `0`, `1`, `I`, `L`, `O`.
pub const INVITE_CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

/// HKDF info string used when wrapping room keys for single-use invites.
pub const INVITE_WRAP_INFO: &str = "aegisub-sync-v1";

/// HKDF salt prefix used when wrapping room keys for single-use invites.
pub const INVITE_WRAP_SALT_PREFIX: &str = "sgmy-invite-wrap:";

/// Minimum byte length of a sealed payload (`12-byte nonce + 16-byte GCM tag`).
pub const SEALED_OVERHEAD_BYTES: usize = 28;

type HmacSha256Mac = Hmac<Sha256>;

/// Cryptographically secure OS random bytes.
pub fn random_bytes(count: usize) -> Vec<u8> {
    let mut out = vec![0u8; count];
    if count > 0 {
        OsRng.fill_bytes(&mut out);
    }
    out
}

/// Generates a random 256-bit E2EE room key.
pub fn generate_room_key() -> Key256 {
    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    key
}

/// Generates a random single-use invite code in the format `SGMY-XXXX-XXXX`
/// using the 31-character unambiguous alphabet `23456789ABCDEFGHJKMNPQRSTUVWXYZ`.
pub fn generate_invite_code() -> String {
    let raw = random_bytes(8);
    let alpha_len = INVITE_CODE_ALPHABET.len();
    let mut out = String::with_capacity(14);
    out.push_str("SGMY-");
    for &b in &raw[..4] {
        out.push(INVITE_CODE_ALPHABET[(b as usize) % alpha_len] as char);
    }
    out.push('-');
    for &b in &raw[4..8] {
        out.push(INVITE_CODE_ALPHABET[(b as usize) % alpha_len] as char);
    }
    out
}

/// Constant-time equality comparison of two byte slices.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.ct_eq(b).into()
}

/// Computes SHA-256 digest of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Encodes `data` as lowercase hexadecimal.
pub fn to_hex(data: &[u8]) -> String {
    hex::encode(data)
}

/// Computes lowercase hex-encoded SHA-256 digest of `data`.
pub fn sha256_hex(data: impl AsRef<[u8]>) -> String {
    let digest = sha256(data.as_ref());
    hex::encode(digest)
}

/// Computes HMAC-SHA256(key, data).
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = <HmacSha256Mac as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    let result = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}

/// Computes HKDF-SHA256 (RFC 5869).
///
/// Matches upstream behavior: an empty salt string uses 32 zero bytes as the HMAC key.
/// Panics only if `out_len > 255 * 32` (8160 bytes), which exceeds RFC 5869's limit.
pub fn hkdf_sha256(ikm: &[u8], salt: &str, info: &str, out_len: usize) -> Vec<u8> {
    let zero_salt = [0u8; 32];
    let salt_bytes: &[u8] = if salt.is_empty() {
        &zero_salt
    } else {
        salt.as_bytes()
    };
    let hk = Hkdf::<Sha256>::new(Some(salt_bytes), ikm);
    let mut okm = vec![0u8; out_len];
    hk.expand(info.as_bytes(), &mut okm)
        .expect("HKDF output length must be <= 8160 bytes");
    okm
}

/// AES-256-GCM encryption returning `ciphertext || 16-byte tag`.
pub fn aes256_gcm_encrypt(
    key: &Key256,
    nonce: &Nonce96,
    plaintext: &[u8],
    aad: &[u8],
) -> Vec<u8> {
    let cipher = Aes256Gcm::new_from_slice(key).expect("32-byte AES-256 key");
    let gcm_nonce = Nonce::from_slice(nonce);
    cipher
        .encrypt(
            gcm_nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .expect("AES-256-GCM encryption failed")
}

/// AES-256-GCM decryption expecting `ciphertext || 16-byte tag`.
/// Returns `None` if input is shorter than 16 bytes or authentication tag fails (constant-time).
pub fn aes256_gcm_decrypt(
    key: &Key256,
    nonce: &Nonce96,
    ct_and_tag: &[u8],
    aad: &[u8],
) -> Option<Vec<u8>> {
    if ct_and_tag.len() < 16 {
        return None;
    }
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let gcm_nonce = Nonce::from_slice(nonce);
    cipher
        .decrypt(
            gcm_nonce,
            Payload {
                msg: ct_and_tag,
                aad,
            },
        )
        .ok()
}

/// Encrypts `plaintext` with a fresh random 12-byte nonce, returning `nonce12 || ciphertext || tag16`.
pub fn seal_payload(key: &Key256, plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    let mut nonce: Nonce96 = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let ct = aes256_gcm_encrypt(key, &nonce, plaintext, aad);
    let mut out = Vec::with_capacity(12 + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

/// Decrypts `nonce12 || ciphertext || tag16` produced by [`seal_payload`].
pub fn open_payload(key: &Key256, sealed: &[u8], aad: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < SEALED_OVERHEAD_BYTES {
        return None;
    }
    let mut nonce: Nonce96 = [0u8; 12];
    nonce.copy_from_slice(&sealed[..12]);
    aes256_gcm_decrypt(key, &nonce, &sealed[12..], aad)
}

/// Encodes `data` as unpadded Base64Url (`A-Z`, `a-z`, `0-9`, `-`, `_`).
pub fn base64url_encode(data: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

/// Decodes Base64Url (or standard Base64), accepting both `-_` and `+/`,
/// ignoring `=`, `\r`, `\n`, and `' '`, and returning `None` on invalid characters.
///
/// Exact match for upstream `Base64UrlDecode` in `libaegisub/collab/crypto.cpp`.
pub fn base64url_decode(encoded: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((encoded.len() * 3) / 4);
    let mut acc: u32 = 0;
    let mut bits: i32 = 0;

    for b in encoded.bytes() {
        if matches!(b, b'=' | b'\r' | b'\n' | b' ') {
            continue;
        }
        let v: u32 = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// Strips `-` and `' '` and converts ASCII lowercase letters to uppercase.
pub fn normalize_room_code(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c == '-' || c == ' ' {
            continue;
        }
        if c.is_ascii_lowercase() {
            out.push(c.to_ascii_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Formats a normalized 8-character room code as `XXXX-XXXX`; other lengths are returned normalized.
pub fn format_room_code(raw: &str) -> String {
    let norm = normalize_room_code(raw);
    if norm.len() == 8 && norm.is_ascii() {
        format!("{}-{}", &norm[..4], &norm[4..])
    } else {
        norm
    }
}

/// Computes the server-side zero-knowledge lookup index hash `sha256_hex("idx:" + code)`.
pub fn invite_code_index_hash(invite_code: &str) -> String {
    let mut input = String::with_capacity(4 + invite_code.len());
    input.push_str("idx:");
    input.push_str(invite_code);
    sha256_hex(input.as_bytes())
}

/// Wraps a 32-byte room key using `HKDF-SHA256(invite_code, "sgmy-invite-wrap:" + normalized_room, "aegisub-sync-v1")`
/// and AES-256-GCM, returning `base64url(nonce12 || ct32 || tag16)`.
pub fn wrap_room_key_for_invite(invite_code: &str, room_code: &str, room_key: &Key256) -> String {
    let salt = format!(
        "{}{}",
        INVITE_WRAP_SALT_PREFIX,
        normalize_room_code(room_code)
    );
    let wk = hkdf_sha256(invite_code.as_bytes(), &salt, INVITE_WRAP_INFO, 32);
    let mut wrap_key: Key256 = [0u8; 32];
    wrap_key.copy_from_slice(&wk);
    let sealed = seal_payload(&wrap_key, room_key, &[]);
    base64url_encode(&sealed)
}

/// Unwraps a 32-byte room key from `base64url(nonce12 || ct32 || tag16)`.
pub fn unwrap_room_key_from_invite(
    invite_code: &str,
    room_code: &str,
    wrapped_b64u: &str,
) -> Option<Key256> {
    let raw = base64url_decode(wrapped_b64u)?;
    let salt = format!(
        "{}{}",
        INVITE_WRAP_SALT_PREFIX,
        normalize_room_code(room_code)
    );
    let wk = hkdf_sha256(invite_code.as_bytes(), &salt, INVITE_WRAP_INFO, 32);
    let mut wrap_key: Key256 = [0u8; 32];
    wrap_key.copy_from_slice(&wk);
    let plain = open_payload(&wrap_key, &raw, &[])?;
    if plain.len() != 32 {
        return None;
    }
    let mut rk: Key256 = [0u8; 32];
    rk.copy_from_slice(&plain);
    Some(rk)
}

/// Produces a masked display hint for an invite code (e.g. `SGMY-****-X2` or `****` for short codes).
pub fn invite_code_hint(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    if chars.len() > 6 {
        let prefix: String = chars[..4].iter().collect();
        let suffix: String = chars[chars.len() - 2..].iter().collect();
        format!("{}-****-{}", prefix, suffix)
    } else {
        "****".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn hmac_and_hkdf_rfc_vectors() {
        // RFC 4231 Test Case 2
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            to_hex(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );

        // RFC 5869 Test Case 3 (empty salt -> 32 zero bytes, empty info)
        let ikm = [0x0bu8; 22];
        let okm = hkdf_sha256(&ikm, "", "", 42);
        assert_eq!(
            to_hex(&okm),
            "8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8"
        );
    }

    #[test]
    fn aes256_gcm_roundtrip_and_tamper_detection() {
        let key = generate_room_key();
        let msg = "Dialogue: 0,0:00:01.00,0:00:05.00,Default,,0,0,0,,Hello 世界 こんにちは Привет";
        let mut sealed = seal_payload(&key, msg.as_bytes(), &[]);
        assert_eq!(sealed.len(), msg.len() + SEALED_OVERHEAD_BYTES);

        let opened = open_payload(&key, &sealed, &[]).expect("decrypt should succeed");
        assert_eq!(String::from_utf8(opened).unwrap(), msg);

        // Flip one bit -> authentication must fail
        let last = sealed.len() - 1;
        sealed[last] ^= 0x01;
        assert!(open_payload(&key, &sealed, &[]).is_none());

        // Short buffer rejected
        assert!(open_payload(&key, &[0u8; 27], &[]).is_none());
    }

    #[test]
    fn aes256_gcm_aad_verified() {
        let key = [0x42u8; 32];
        let nonce = [0x11u8; 12];
        let ct = aes256_gcm_encrypt(&key, &nonce, b"secret", b"aad-header");
        assert_eq!(
            aes256_gcm_decrypt(&key, &nonce, &ct, b"aad-header").as_deref(),
            Some(b"secret".as_slice())
        );
        assert!(aes256_gcm_decrypt(&key, &nonce, &ct, b"wrong-aad").is_none());
    }

    #[test]
    fn zero_knowledge_invite_key_wrap() {
        let room_key = generate_room_key();
        let wrapped = wrap_room_key_for_invite("SGMY-7K9P-M4X2", "K7M9-P2X4", &room_key);
        assert!(!wrapped.is_empty());

        let unwrapped = unwrap_room_key_from_invite("SGMY-7K9P-M4X2", "K7M9P2X4", &wrapped)
            .expect("unwrap should succeed");
        assert_eq!(unwrapped, room_key);

        // Wrong invite code must fail decryption
        assert!(unwrap_room_key_from_invite("SGMY-WRONG-CODE", "K7M9-P2X4", &wrapped).is_none());
        // Wrong room code must fail decryption
        assert!(unwrap_room_key_from_invite("SGMY-7K9P-M4X2", "AAAA-BBBB", &wrapped).is_none());
    }

    #[test]
    fn invite_code_generation_and_helpers() {
        let code = generate_invite_code();
        assert_eq!(code.len(), 14);
        assert!(code.starts_with("SGMY-"));
        assert_eq!(code.as_bytes()[9], b'-');
        for &b in code.as_bytes()[5..9]
            .iter()
            .chain(code.as_bytes()[10..14].iter())
        {
            assert!(INVITE_CODE_ALPHABET.contains(&b));
        }

        assert_eq!(invite_code_hint("SGMY-7K9P-M4X2"), "SGMY-****-X2");
        assert_eq!(invite_code_hint("SHORT"), "****");
        assert_eq!(
            invite_code_index_hash("SGMY-7K9P-M4X2"),
            sha256_hex("idx:SGMY-7K9P-M4X2")
        );
    }

    #[test]
    fn base64url_roundtrip_and_forgiving_decode() {
        let raw = b"\x00\xff\xfb\xfe\xab\xcd\xefhello";
        let enc = base64url_encode(raw);
        assert!(!enc.contains('='));
        assert_eq!(base64url_decode(&enc).as_deref(), Some(raw.as_slice()));

        // Accepts standard +/ and padding/whitespace
        let std_with_ws = format!(" {} ==\r\n", enc.replace('-', "+").replace('_', "/"));
        assert_eq!(
            base64url_decode(&std_with_ws).as_deref(),
            Some(raw.as_slice())
        );

        // Rejects invalid characters
        assert!(base64url_decode("abc$def").is_none());
    }

    #[test]
    fn room_code_normalization_and_formatting() {
        assert_eq!(normalize_room_code("k7m9-p2x4"), "K7M9P2X4");
        assert_eq!(normalize_room_code(" k7m9 p2x4 "), "K7M9P2X4");
        assert_eq!(format_room_code("k7m9p2x4"), "K7M9-P2X4");
        assert_eq!(format_room_code("LAN:36921"), "LAN:36921");
    }
}
