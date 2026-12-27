//! Wire-compatible real-time E2EE collaboration engine for `aegisub-rust`.
//!
//! Targets the SGMY v3.5.1 collaboration protocol. See tests/interop.sh for
//! the executable C++/Rust data exchange and docs/audit-collab.md for its scope.
//! - [`crypto`]: SHA-256, HMAC-SHA256, HKDF-SHA256, AES-256-GCM, Base64Url, zero-knowledge invite wrap
//! - [`permissions`]: 11-bit permission mask, 7 role presets, room policy, mandatory line lock checks
//! - [`protocol`]: 16-byte big-endian binary frames, zlib with 32 MiB cap, E2EE envelopes, 8192-entry nonce anti-replay, URL target parser, Unicode nickname validator
//! - [`state`]: Document shadow, 64-bit SyncUID generator, 7 `SyncOp` variants, deterministic document hash, diff/apply/inverse ops
//! - [`engine`]: 500-revision 3-way field-level merge engine, per-user Undo/Redo stack, epoch-fenced host failover machine
//! - [`transport`]: Async WSS `RelayClient`, embedded TCP 36921 `LanHostServer`, UDP 36922 `LanDiscovery`, Relay HTTP invite API
//! - [`controller`]: High-level `CollabController` with presence throttling, sanitized chat, RAM-only image ring, and UI event channel

pub mod controller;
pub mod crypto;
pub mod engine;
pub mod permissions;
pub mod protocol;
pub mod state;
pub mod transport;

pub use controller::{
    color_for_peer, inspect_jpeg_bytes, sanitize_plain_chat_text, ChatImageRecord, ChatMessage,
    CollabController, CollabEditRecord, CollabUiEvent, ConnectionState, LocalInviteRecord,
    OutgoingWirePacket, SessionMode,
};
pub use crypto::{
    aes256_gcm_decrypt, aes256_gcm_encrypt, base64url_decode, base64url_encode, constant_time_eq,
    format_room_code, generate_invite_code, generate_room_key, hkdf_sha256, hmac_sha256,
    invite_code_hint, invite_code_index_hash, normalize_room_code, open_payload, random_bytes,
    seal_payload, sha256, sha256_hex, to_hex, unwrap_room_key_from_invite,
    wrap_room_key_for_invite, Key256, Nonce96,
};
pub use engine::{
    resolve_proposal_with_3way_merge, validate_ops_against_policy_and_locks, CollabEngine,
    CollabUndoEntry, CollabUndoStack, ConflictKind, ElectionAction, FieldConflict,
    HostFailoverMachine, LineLock, MemberInfo, MergeOutcome, PeerIdentity, RevisionRecord,
};
pub use permissions::{
    can_modify_locked_line, check_op_allowed, default_perm_mask_for_role, parse_role, OpKind,
    PermissionCheckResult, Role, RoomPolicy, PERM_ADD_DEL_LINES, PERM_ALL, PERM_BULK_OPS,
    PERM_EDIT_META, PERM_EDIT_SCRIPTINFO, PERM_EDIT_STYLES, PERM_EDIT_TEXT, PERM_EDIT_TIME,
    PERM_LOCK_LINES, PERM_MANAGE_MEMBERS, PERM_NONE, PERM_REORDER_LINES, PERM_REPLACE_DOC,
};
pub use protocol::{
    build_lan_ws_uri, build_share_protocol_uri, build_share_web_link, build_voice_room_url,
    decode_app_message, encode_app_message, encode_binary_frame, is_valid_collab_nickname,
    parse_binary_header, parse_sync_target, relay_http_origin, url_decode, url_encode,
    validate_collab_nickname, zlib_compress, zlib_decompress, BinaryFrame, BinaryHeader,
    DecodedAppMessage, NonceReplayFilter, ParsedSyncTarget, ProtocolError, SyncTargetKind,
    BINARY_HEADER_SIZE, BINARY_MAGIC, DEFAULT_ZLIB_MAX_OUTPUT, FLAG_BROADCAST, FLAG_COMPRESSED,
    FLAG_ENCRYPTED_E2E, FLAG_EXCLUDE_SELF, PROTOCOL_VERSION,
};
pub use state::{
    apply_fields_to_snapshot, apply_ops, compute_document_hash, compute_inverse_ops,
    describe_field_mask, deserialize_ops, diff_dialogue_fields, diff_shadows, fields_equal_on_mask,
    serialize_ops, DialogueSnapshot, DocumentShadow, ExtradataEntry, FieldMask, SyncOp,
    SyncUidGenerator,
};
pub use transport::{
    build_lan_hello, build_lan_key, build_lan_welcome, create_invite, get_local_lan_ips,
    parse_lan_discovery_packet, revoke_invite, CreateInviteRequest, CreateInviteResponse,
    DiscoveredLanRoom, LanDiscovery, LanDiscoveryPacket, LanHostServer, OutboundMessage,
    RelayClient, TransportError, TransportEvent, DEFAULT_DISCOVERY_PORT, DEFAULT_LAN_PORT,
    LAN_DISCOVERY_MAGIC,
};
