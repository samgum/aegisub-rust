//! Wire-compatible binary framing, compression, E2EE message envelopes,
//! anti-replay nonce filter, target URL parsing, nickname validation, and share link builders.
//!
//! Matches upstream `samgum/Aegisub` (`libaegisub/collab/protocol.h` & `.cpp`).

use crate::crypto::{
    base64url_decode, base64url_encode, format_room_code, normalize_room_code, open_payload,
    seal_payload, Key256, Nonce96,
};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use std::collections::{HashSet, VecDeque};
use std::io::{Read, Write};
use thiserror::Error;

pub const PROTOCOL_VERSION: u32 = 1;
pub const BINARY_MAGIC: u8 = 0xA5;
pub const BINARY_HEADER_SIZE: usize = 16;

pub const FLAG_BROADCAST: u8 = 0x01;
pub const FLAG_EXCLUDE_SELF: u8 = 0x02;
pub const FLAG_ENCRYPTED_E2E: u8 = 0x04;
pub const FLAG_COMPRESSED: u8 = 0x08;

/// Default decompression bomb cap: 32 MiB (`33_554_432` bytes).
pub const DEFAULT_ZLIB_MAX_OUTPUT: usize = 32 * 1024 * 1024;

/// Payloads larger than 512 bytes are opportunistically zlib-compressed if smaller.
pub const COMPRESSION_THRESHOLD_BYTES: usize = 512;

/// Maximum tracked authenticated 96-bit GCM nonces in the anti-replay FIFO.
pub const NONCE_REPLAY_FILTER_CAPACITY: usize = 8192;

/// Default TCP port for LAN / direct WebSocket host mode.
pub const DEFAULT_DIRECT_WS_PORT: u16 = 36921;

/// 16-byte big-endian binary frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinaryHeader {
    pub magic: u8,
    pub flags: u8,
    pub from_peer_id: u32,
    pub to_peer_id: u32,
    pub seq: u32,
    pub reserved: u16,
}

impl Default for BinaryHeader {
    fn default() -> Self {
        Self {
            magic: BINARY_MAGIC,
            flags: 0,
            from_peer_id: 0,
            to_peer_id: 0,
            seq: 0,
            reserved: 0,
        }
    }
}

impl BinaryHeader {
    /// Parses a 16-byte big-endian binary frame header, verifying `magic == 0xA5`.
    pub fn parse(data: &[u8]) -> Option<Self> {
        if data.len() < BINARY_HEADER_SIZE || data[0] != BINARY_MAGIC {
            return None;
        }
        Some(Self {
            magic: data[0],
            flags: data[1],
            from_peer_id: u32::from_be_bytes([data[2], data[3], data[4], data[5]]),
            to_peer_id: u32::from_be_bytes([data[6], data[7], data[8], data[9]]),
            seq: u32::from_be_bytes([data[10], data[11], data[12], data[13]]),
            reserved: u16::from_be_bytes([data[14], data[15]]),
        })
    }

    /// Encodes the header into its 16-byte big-endian wire representation.
    pub fn encode(&self) -> [u8; BINARY_HEADER_SIZE] {
        let mut out = [0u8; BINARY_HEADER_SIZE];
        out[0] = BINARY_MAGIC;
        out[1] = self.flags;
        out[2..6].copy_from_slice(&self.from_peer_id.to_be_bytes());
        out[6..10].copy_from_slice(&self.to_peer_id.to_be_bytes());
        out[10..14].copy_from_slice(&self.seq.to_be_bytes());
        out[14..16].copy_from_slice(&self.reserved.to_be_bytes());
        out
    }
}

/// Decoded binary frame (`16-byte BinaryHeader + payload`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryFrame {
    pub header: BinaryHeader,
    pub payload: Vec<u8>,
}

impl BinaryFrame {
    pub fn new(header: BinaryHeader, payload: Vec<u8>) -> Self {
        Self { header, payload }
    }

    /// Encodes `header || payload` into a single byte buffer.
    pub fn encode(&self) -> Vec<u8> {
        encode_binary_frame(&self.header, &self.payload)
    }

    /// Decodes a binary frame from wire bytes.
    pub fn decode(data: &[u8]) -> Option<Self> {
        let header = BinaryHeader::parse(data)?;
        let payload = data[BINARY_HEADER_SIZE..].to_vec();
        Some(Self { header, payload })
    }
}

/// Parses the 16-byte header at the start of `data`.
pub fn parse_binary_header(data: &[u8]) -> Option<BinaryHeader> {
    BinaryHeader::parse(data)
}

/// Encodes a 16-byte big-endian header followed by `payload`.
pub fn encode_binary_frame(hdr: &BinaryHeader, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(BINARY_HEADER_SIZE + payload.len());
    out.extend_from_slice(&hdr.encode());
    out.extend_from_slice(payload);
    out
}

/// Zlib-compresses `data` using default compression level (RFC 1950 format).
pub fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    if encoder.write_all(data).is_err() {
        return Vec::new();
    }
    encoder.finish().unwrap_or_default()
}

/// Zlib-decompresses `data` with a strict output size cap (`max_output`, default 32 MiB)
/// to protect against decompression bombs.
pub fn zlib_decompress(data: &[u8], max_output: usize) -> Option<Vec<u8>> {
    if data.is_empty() {
        return None;
    }
    let mut decoder = ZlibDecoder::new(data);
    let mut out = Vec::new();
    let mut chunk = [0u8; 16384];
    loop {
        let n = decoder.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > max_output {
            return None;
        }
        out.extend_from_slice(&chunk[..n]);
    }
    Some(out)
}

/// Bounded FIFO anti-replay cache for authenticated 96-bit AES-GCM nonces.
#[derive(Debug, Clone)]
pub struct NonceReplayFilter {
    capacity: usize,
    seen: HashSet<Nonce96>,
    order: VecDeque<Nonce96>,
}

impl Default for NonceReplayFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl NonceReplayFilter {
    /// Creates a replay filter with the default 8192-entry capacity.
    pub fn new() -> Self {
        Self::with_capacity(NONCE_REPLAY_FILTER_CAPACITY)
    }

    /// Creates a replay filter with a custom maximum capacity (minimum 1).
    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            seen: HashSet::with_capacity(cap.min(1024)),
            order: VecDeque::with_capacity(cap.min(1024)),
        }
    }

    /// Checks whether `nonce` has been seen before.
    /// Returns `true` if the nonce is fresh (and records it), or `false` if replayed.
    pub fn check_and_insert(&mut self, nonce: Nonce96) -> bool {
        if !self.seen.insert(nonce) {
            return false;
        }
        self.order.push_back(nonce);
        if self.order.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.seen.remove(&oldest);
            }
        }
        true
    }

    pub fn clear(&mut self) {
        self.seen.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

/// Errors returned by [`decode_app_message`].
#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("invalid binary frame header")]
    InvalidHeader,
    #[error("received encrypted frame without room key")]
    MissingRoomKey,
    #[error("failed to decrypt E2EE frame")]
    DecryptionFailed,
    #[error("replayed E2EE nonce detected")]
    ReplayedNonce,
    #[error("failed to decompress zlib payload")]
    DecompressionFailed,
    #[error("invalid JSON app payload: {0}")]
    InvalidJson(#[from] serde_json::Error),
}

/// Decoded application message from a binary frame.
#[derive(Debug, Clone)]
pub struct DecodedAppMessage {
    pub header: BinaryHeader,
    pub sender_peer_id: u32,
    pub message: serde_json::Value,
}

/// Encodes a JSON application message into a wire-compatible binary frame:
/// JSON -> optional zlib (if `> 512` bytes and smaller) -> optional E2EE `seal_payload` -> 16-byte header.
pub fn encode_app_message(
    msg: &serde_json::Value,
    room_key: Option<&Key256>,
    from_peer_id: u32,
    to_peer_id: u32,
    seq: u32,
    broadcast: bool,
    exclude_self: bool,
) -> Vec<u8> {
    let mut payload = serde_json::to_vec(msg).expect("serde_json::Value always serializes");
    let mut flags: u8 = 0;
    if broadcast {
        flags |= FLAG_BROADCAST;
    }
    if exclude_self {
        flags |= FLAG_EXCLUDE_SELF;
    }

    if payload.len() > COMPRESSION_THRESHOLD_BYTES {
        let comp = zlib_compress(&payload);
        if !comp.is_empty() && comp.len() < payload.len() {
            payload = comp;
            flags |= FLAG_COMPRESSED;
        }
    }

    if let Some(key) = room_key {
        payload = seal_payload(key, &payload, &[]);
        flags |= FLAG_ENCRYPTED_E2E;
    }

    let hdr = BinaryHeader {
        magic: BINARY_MAGIC,
        flags,
        from_peer_id,
        to_peer_id: if broadcast { 0 } else { to_peer_id },
        seq,
        reserved: 0,
    };
    encode_binary_frame(&hdr, &payload)
}

/// Decodes a binary frame produced by [`encode_app_message`], verifying E2EE authentication,
/// optional anti-replay nonce filtering, optional zlib decompression, and JSON parsing.
///
/// If `authoritative_lan_peer_id` is `Some(pid)` with `pid != 0`, it overrides `header.from_peer_id`
/// to prevent LAN peers from spoofing another peer's ID.
pub fn decode_app_message(
    data: &[u8],
    room_key: Option<&Key256>,
    replay_filter: Option<&mut NonceReplayFilter>,
    authoritative_lan_peer_id: Option<u32>,
) -> Result<DecodedAppMessage, ProtocolError> {
    let header = BinaryHeader::parse(data).ok_or(ProtocolError::InvalidHeader)?;
    let sender_peer_id = authoritative_lan_peer_id
        .filter(|&id| id != 0)
        .unwrap_or(header.from_peer_id);
    let payload_slice = &data[BINARY_HEADER_SIZE..];

    let mut plain = if (header.flags & FLAG_ENCRYPTED_E2E) != 0 {
        let key = room_key.ok_or(ProtocolError::MissingRoomKey)?;
        let dec = open_payload(key, payload_slice, &[]).ok_or(ProtocolError::DecryptionFailed)?;
        if let Some(filter) = replay_filter {
            if payload_slice.len() >= 12 {
                let mut nonce = [0u8; 12];
                nonce.copy_from_slice(&payload_slice[..12]);
                if !filter.check_and_insert(nonce) {
                    return Err(ProtocolError::ReplayedNonce);
                }
            }
        }
        dec
    } else {
        payload_slice.to_vec()
    };

    if (header.flags & FLAG_COMPRESSED) != 0 {
        plain = zlib_decompress(&plain, DEFAULT_ZLIB_MAX_OUTPUT)
            .ok_or(ProtocolError::DecompressionFailed)?;
    }

    let message: serde_json::Value = serde_json::from_slice(&plain)?;
    Ok(DecodedAppMessage {
        header,
        sender_peer_id,
        message,
    })
}

/// Classification of a parsed join/host/invite target string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncTargetKind {
    Invalid,
    RelayJoin,
    RelayHostAttach,
    RelayInviteCode,
    DirectWs,
}

/// Parsed URL, invite code, or direct LAN address for joining or attaching to a room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSyncTarget {
    pub kind: SyncTargetKind,
    pub relay_url: String,
    pub host: String,
    pub port: u16,
    pub room_code: String,
    pub host_secret: String,
    pub invite_code: String,
    pub nickname: String,
    pub join_pass: String,
    pub room_key: Option<Key256>,
}

impl Default for ParsedSyncTarget {
    fn default() -> Self {
        Self {
            kind: SyncTargetKind::Invalid,
            relay_url: String::new(),
            host: String::new(),
            port: DEFAULT_DIRECT_WS_PORT,
            room_code: String::new(),
            host_secret: String::new(),
            invite_code: String::new(),
            nickname: String::new(),
            join_pass: String::new(),
            room_key: None,
        }
    }
}

/// RFC 3986 percent-encoding matching upstream `UrlEncode`.
pub fn url_encode(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

/// Percent-decoding matching upstream `UrlDecode` (`+` decodes to space `' '`).
pub fn url_decode(s: &str) -> String {
    fn hex_val(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query_kv(q: &str, mut cb: impl FnMut(String, String)) {
    if q.is_empty() {
        return;
    }
    for part in q.split('&') {
        if let Some(eq) = part.find('=') {
            cb(url_decode(&part[..eq]), url_decode(&part[eq + 1..]));
        } else if !part.is_empty() {
            cb(url_decode(part), String::new());
        }
    }
}

fn decode_key256(b64u: &str) -> Option<Key256> {
    let raw = base64url_decode(b64u)?;
    if raw.len() != 32 {
        return None;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&raw);
    Some(key)
}

/// Parses:
/// - `aegisub-sync://v1/join?relay=...&room=...#k=...`
/// - `aegisub-sync://v1/host?relay=...&room=...&secret=...#k=...`
/// - `aegisub-sync://v1/invite?relay=...#code=...`
/// - `https://host/join/XXXX-XXXX#k=...` or `http://host/join/XXXX-XXXX#k=...`
/// - `ws://ip:port[#k=...]` or `ip:port`
/// - 8-char room code (when `default_relay_url` is non-empty and not `SGMY-*`)
/// - plain single-use invite code (e.g. `SGMY-7K9P-M4X2`)
pub fn parse_sync_target(input: &str, default_relay_url: &str) -> ParsedSyncTarget {
    let mut res = ParsedSyncTarget::default();
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return res;
    }

    let (base, fragment) = match trimmed.find('#') {
        Some(pos) => (&trimmed[..pos], Some(&trimmed[pos + 1..])),
        None => (trimmed, None),
    };

    if let Some(frag) = fragment {
        parse_query_kv(frag, |k, v| {
            if k == "k" && !v.is_empty() {
                res.room_key = decode_key256(&v);
            } else if k == "code" && !v.is_empty() {
                res.invite_code = v;
            }
        });
    }

    // 1. aegisub-sync://v1/(join|host|invite)?...
    if let Some(rest) = base.strip_prefix("aegisub-sync://") {
        let (path, query) = match rest.find('?') {
            Some(pos) => (&rest[..pos], &rest[pos + 1..]),
            None => (rest, ""),
        };
        parse_query_kv(query, |k, v| match k.as_str() {
            "relay" => res.relay_url = v,
            "room" => res.room_code = format_room_code(&v),
            "secret" => res.host_secret = v,
            "code" => res.invite_code = v,
            "nick" => res.nickname = v,
            "pass" => res.join_pass = v,
            _ => {}
        });
        if res.relay_url.is_empty() {
            res.relay_url = default_relay_url.to_string();
        }
        if path.contains("host") && !res.room_code.is_empty() && !res.host_secret.is_empty() {
            res.kind = SyncTargetKind::RelayHostAttach;
        } else if path.contains("invite") && !res.invite_code.is_empty() {
            res.kind = SyncTargetKind::RelayInviteCode;
        } else if !res.room_code.is_empty() {
            res.kind = SyncTargetKind::RelayJoin;
        }
        return res;
    }

    // 2. https://domain/join/<room_code> or http://domain/join/<room_code>
    if base.starts_with("https://") || base.starts_with("http://") {
        let is_https = base.starts_with("https://");
        let after_scheme = if is_https { &base[8..] } else { &base[7..] };
        if let Some(slash) = after_scheme.find('/') {
            let authority = &after_scheme[..slash];
            let mut path = &after_scheme[slash..];
            if let Some(qpos) = path.find('?') {
                path = &path[..qpos];
            }
            if let Some(raw_room) = path.strip_prefix("/join/") {
                if !raw_room.is_empty() {
                    res.room_code = format_room_code(&url_decode(raw_room));
                    res.relay_url = format!(
                        "{}{}/ws",
                        if is_https { "wss://" } else { "ws://" },
                        authority
                    );
                    res.kind = SyncTargetKind::RelayJoin;
                    return res;
                }
            }
        }
        return res;
    }

    // 3. Direct ws://host:port
    if let Some(after_ws) = base.strip_prefix("ws://") {
        let rest = match after_ws.find('/') {
            Some(slash) => &after_ws[..slash],
            None => after_ws,
        };
        if let Some(colon) = rest.rfind(':') {
            res.host = rest[..colon].to_string();
            res.port = rest[colon + 1..]
                .parse::<u16>()
                .unwrap_or(DEFAULT_DIRECT_WS_PORT);
        } else {
            res.host = rest.to_string();
        }
        if !res.host.is_empty() {
            res.kind = SyncTargetKind::DirectWs;
        }
        return res;
    }

    // 4. Plain IP:Port (e.g. 192.168.1.50:36921)
    if !base.contains('/') {
        if let Some(colon) = base.rfind(':') {
            let port_s = &base[colon + 1..];
            if !port_s.is_empty() && port_s.bytes().all(|b| b.is_ascii_digit()) {
                res.host = base[..colon].to_string();
                res.port = port_s.parse::<u16>().unwrap_or(DEFAULT_DIRECT_WS_PORT);
                res.kind = SyncTargetKind::DirectWs;
                return res;
            }
        }
    }

    // 5. Short room code (8 alphanumeric chars with optional hyphen) vs Single-use invite code
    let norm = normalize_room_code(base);
    if norm.len() == 8 && !default_relay_url.is_empty() && !base.starts_with("SGMY-") {
        res.relay_url = default_relay_url.to_string();
        res.room_code = format_room_code(&norm);
        res.kind = SyncTargetKind::RelayJoin;
        return res;
    }

    // Otherwise treat as single-use invite code
    res.relay_url = default_relay_url.to_string();
    res.invite_code = base.to_string();
    res.kind = SyncTargetKind::RelayInviteCode;
    res
}

/// Validates a collaborator nickname, returning a human-readable error message on failure.
///
/// Rules (exact parity with upstream `IsValidCollabNickname`):
/// - Trimmed length is `1..=32` Unicode scalar values (codepoints)
/// - Allowed characters: any Unicode letter (`is_alphabetic`), Unicode digit (`is_numeric`),
///   `_`, `-`, single space `' '`, middle dot `'·'` (`U+00B7`), katakana middle dot `'・'` (`U+30FB`)
/// - Strictly rejects code/HTML/ASS-tag punctuation, control chars, and consecutive spaces
pub fn validate_collab_nickname(nick: &str) -> Result<(), String> {
    let trimmed = nick.trim_matches(|c: char| c.is_ascii_whitespace());
    if trimmed.is_empty() {
        return Err("Nickname cannot be empty.".to_string());
    }

    let mut cp_count = 0usize;
    let mut prev_space = false;
    for ch in trimmed.chars() {
        cp_count += 1;
        if cp_count > 32 {
            return Err("Nickname must be at most 32 characters.".to_string());
        }
        let allowed = ch.is_alphabetic()
            || ch.is_numeric()
            || matches!(ch, '_' | '-' | ' ' | '\u{00B7}' | '\u{30FB}');
        if !allowed {
            return Err(
                "Nickname may only contain letters (any language), digits, '_', '-', space, or '·' (no code symbols)."
                    .to_string(),
            );
        }
        if ch == ' ' {
            if prev_space {
                return Err("Nickname cannot contain consecutive spaces.".to_string());
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
    }
    Ok(())
}

/// Boolean helper checking whether `nick` satisfies all collaboration nickname rules.
pub fn is_valid_collab_nickname(nick: &str) -> bool {
    validate_collab_nickname(nick).is_ok()
}

/// Extracts the HTTP(S) origin from a relay WebSocket URL (e.g. `wss://relay.example/ws` -> `https://relay.example`).
pub fn relay_http_origin(relay_url: &str) -> Option<String> {
    let converted = if let Some(rest) = relay_url.strip_prefix("wss://") {
        format!("https://{}", rest)
    } else if let Some(rest) = relay_url.strip_prefix("ws://") {
        format!("http://{}", rest)
    } else if relay_url.starts_with("https://") || relay_url.starts_with("http://") {
        relay_url.to_string()
    } else {
        return None;
    };

    let scheme_end = converted.find("://")?;
    let rest = &converted[scheme_end + 3..];
    if rest.is_empty() {
        return None;
    }
    match rest.find('/') {
        Some(slash) => Some(converted[..scheme_end + 3 + slash].to_string()),
        None => Some(converted),
    }
}

/// Builds a browser join link: `https://relay.example/join/K7M9-P2X4#k=<base64url>`.
pub fn build_share_web_link(
    relay_url: &str,
    room_code: &str,
    room_key: Option<&Key256>,
) -> Option<String> {
    if room_code.is_empty() {
        return None;
    }
    let origin = relay_http_origin(relay_url)?;
    let mut link = format!("{}/join/{}", origin, room_code);
    if let Some(key) = room_key {
        link.push_str("#k=");
        link.push_str(&base64url_encode(key));
    }
    Some(link)
}

/// Builds a deep-link protocol URI: `aegisub-sync://v1/join?relay=...&room=...#k=<base64url>`.
pub fn build_share_protocol_uri(
    relay_url: &str,
    room_code: &str,
    room_key: Option<&Key256>,
) -> Option<String> {
    if relay_url.is_empty() || room_code.is_empty() {
        return None;
    }
    let mut uri = format!(
        "aegisub-sync://v1/join?relay={}&room={}",
        url_encode(relay_url),
        url_encode(room_code)
    );
    if let Some(key) = room_key {
        uri.push_str("#k=");
        uri.push_str(&base64url_encode(key));
    }
    Some(uri)
}

/// Builds a LAN direct WebSocket URI: `ws://<host>:<port>[#k=<base64url>]`.
pub fn build_lan_ws_uri(host: &str, port: u16, room_key: Option<&Key256>) -> String {
    let mut uri = format!("ws://{}:{}", host, port);
    if let Some(key) = room_key {
        uri.push_str("#k=");
        uri.push_str(&base64url_encode(key));
    }
    uri
}

/// Builds the browser P2P voice room URL: `https://relay.example/voice/<room>[?nick=<nick>]`.
pub fn build_voice_room_url(
    relay_url: &str,
    room_code: &str,
    nickname: Option<&str>,
) -> Option<String> {
    if room_code.is_empty() {
        return None;
    }
    let origin = relay_http_origin(relay_url)?;
    let mut url = format!("{}/voice/{}", origin, url_encode(room_code));
    if let Some(nick) = nickname {
        if !nick.is_empty() {
            url.push_str("?nick=");
            url.push_str(&url_encode(nick));
        }
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::generate_room_key;

    #[test]
    fn binary_frame_and_zlib_roundtrip() {
        let hdr = BinaryHeader {
            magic: BINARY_MAGIC,
            flags: FLAG_BROADCAST | FLAG_ENCRYPTED_E2E,
            from_peer_id: 7,
            to_peer_id: 0,
            seq: 12345,
            reserved: 0,
        };

        let body = "A".repeat(2000);
        let comp = zlib_compress(body.as_bytes());
        assert!(comp.len() < body.len());
        let frame = encode_binary_frame(&hdr, &comp);

        let parsed = parse_binary_header(&frame).expect("valid header");
        assert_eq!(parsed.from_peer_id, 7);
        assert_eq!(parsed.seq, 12345);
        assert_eq!(parsed.flags, FLAG_BROADCAST | FLAG_ENCRYPTED_E2E);

        let decomp =
            zlib_decompress(&frame[BINARY_HEADER_SIZE..], DEFAULT_ZLIB_MAX_OUTPUT).unwrap();
        assert_eq!(String::from_utf8(decomp).unwrap(), body);

        // Decompression bomb guard triggers when max_output is exceeded
        assert!(zlib_decompress(&frame[BINARY_HEADER_SIZE..], 500).is_none());
    }

    #[test]
    fn app_message_encode_decode_compression_and_replay_protection() {
        let key = generate_room_key();
        let big_msg = serde_json::json!({
            "t": "chat",
            "text": "Hello world! ".repeat(100)
        });

        let wire = encode_app_message(&big_msg, Some(&key), 2, 0, 99, true, true);
        let hdr = parse_binary_header(&wire).unwrap();
        assert_ne!(hdr.flags & FLAG_COMPRESSED, 0);
        assert_ne!(hdr.flags & FLAG_ENCRYPTED_E2E, 0);
        assert_ne!(hdr.flags & FLAG_BROADCAST, 0);
        assert_ne!(hdr.flags & FLAG_EXCLUDE_SELF, 0);

        let mut filter = NonceReplayFilter::new();
        let decoded = decode_app_message(&wire, Some(&key), Some(&mut filter), None).unwrap();
        assert_eq!(decoded.sender_peer_id, 2);
        assert_eq!(decoded.message, big_msg);

        // Exact replay of same frame MUST be rejected
        let err = decode_app_message(&wire, Some(&key), Some(&mut filter), None).unwrap_err();
        assert!(matches!(err, ProtocolError::ReplayedNonce));

        // Authoritative LAN peer ID overrides header.from_peer_id
        let wire2 = encode_app_message(&big_msg, Some(&key), 999, 1, 100, false, false);
        let decoded2 = decode_app_message(&wire2, Some(&key), Some(&mut filter), Some(5)).unwrap();
        assert_eq!(decoded2.sender_peer_id, 5);
    }

    #[test]
    fn nonce_replay_filter_fifo_eviction() {
        let mut filter = NonceReplayFilter::with_capacity(3);
        let n1 = [1u8; 12];
        let n2 = [2u8; 12];
        let n3 = [3u8; 12];
        let n4 = [4u8; 12];

        assert!(filter.check_and_insert(n1));
        assert!(!filter.check_and_insert(n1));
        assert!(filter.check_and_insert(n2));
        assert!(filter.check_and_insert(n3));
        assert_eq!(filter.len(), 3);

        // Inserting n4 evicts n1
        assert!(filter.check_and_insert(n4));
        assert_eq!(filter.len(), 3);
        assert!(!filter.check_and_insert(n2));
        assert!(filter.check_and_insert(n1));
    }

    #[test]
    fn parse_targets_and_global_unicode_nicknames() {
        let k = generate_room_key();
        let kb = base64url_encode(&k);

        let t1 = parse_sync_target(&format!("https://example.org/join/K7M9-P2X4#k={}", kb), "");
        assert_eq!(t1.kind, SyncTargetKind::RelayJoin);
        assert_eq!(t1.room_code, "K7M9-P2X4");
        assert_eq!(t1.relay_url, "wss://example.org/ws");
        assert_eq!(t1.room_key, Some(k));

        let t2 = parse_sync_target("192.168.1.42:36921", "");
        assert_eq!(t2.kind, SyncTargetKind::DirectWs);
        assert_eq!(t2.host, "192.168.1.42");
        assert_eq!(t2.port, 36921);

        let t3 = parse_sync_target("SGMY-7K9P-M4X2", "wss://example.org/ws");
        assert_eq!(t3.kind, SyncTargetKind::RelayInviteCode);
        assert_eq!(t3.invite_code, "SGMY-7K9P-M4X2");

        let proto_uri =
            build_share_protocol_uri("wss://example.org/ws", "K7M9-P2X4", Some(&k)).unwrap();
        let t4 = parse_sync_target(&proto_uri, "");
        assert_eq!(t4.kind, SyncTargetKind::RelayJoin);
        assert_eq!(t4.relay_url, "wss://example.org/ws");
        assert_eq!(t4.room_code, "K7M9-P2X4");
        assert_eq!(t4.room_key, Some(k));

        let lan_uri = build_lan_ws_uri("10.0.0.5", 36921, Some(&k));
        let t5 = parse_sync_target(&lan_uri, "");
        assert_eq!(t5.kind, SyncTargetKind::DirectWs);
        assert_eq!(t5.host, "10.0.0.5");
        assert_eq!(t5.port, 36921);
        assert_eq!(t5.room_key, Some(k));

        // Global natural language nicknames MUST pass
        assert!(is_valid_collab_nickname("Alex_01"));
        assert!(is_valid_collab_nickname("打轴-小李"));
        assert!(is_valid_collab_nickname("さくら_字幕"));
        assert!(is_valid_collab_nickname("Привет_42"));
        assert!(is_valid_collab_nickname("한글자막"));
        assert!(is_valid_collab_nickname("Sub·Team・01"));

        // Code-like / injection / overly long nicknames MUST be rejected
        assert!(!is_valid_collab_nickname(""));
        assert!(!is_valid_collab_nickname("<script>alert(1)</script>"));
        assert!(!is_valid_collab_nickname("{\\pos(100,200)}hack"));
        assert!(!is_valid_collab_nickname("admin'; DROP TABLE users;--"));
        assert!(!is_valid_collab_nickname("foo() => bar"));
        assert!(!is_valid_collab_nickname("123456789012345678901234567890123")); // 33 > 32
        assert!(!is_valid_collab_nickname("bad  double  space"));
    }

    #[test]
    fn share_url_builders() {
        let k = [0xAAu8; 32];
        let kb = base64url_encode(&k);
        let expected_web = format!("https://sync.example.com/join/K7M9-P2X4#k={}", kb);
        assert_eq!(
            build_share_web_link("wss://sync.example.com/ws", "K7M9-P2X4", Some(&k)).as_deref(),
            Some(expected_web.as_str())
        );
        assert_eq!(
            build_voice_room_url("wss://sync.example.com/ws", "K7M9-P2X4", Some("Alex")).as_deref(),
            Some("https://sync.example.com/voice/K7M9-P2X4?nick=Alex")
        );
    }
}
