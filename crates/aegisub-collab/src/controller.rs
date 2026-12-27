//! High-level collaboration session coordinator (`CollabController`).
//!
//! Combines [`CollabEngine`], [`CollabUndoStack`], [`HostFailoverMachine`],
//! [`NonceReplayFilter`], presence throttling (120 ms), chat sanitization (4000 B / 200 history),
//! RAM-only shared image ring (20 images / 450 KiB cap), and a UI event channel.
//!
//! Matches upstream `samgum/Aegisub` (`src/collab_controller.h` & `.cpp`).

use crate::crypto::{
    base64url_decode, base64url_encode, format_room_code, generate_invite_code, generate_room_key,
    invite_code_hint, invite_code_index_hash, unwrap_room_key_from_invite,
    wrap_room_key_for_invite, Key256,
};
use crate::engine::{
    CollabEngine, CollabUndoStack, ConflictKind, HostFailoverMachine, MemberInfo, PeerIdentity,
};
use crate::permissions::{
    can_modify_locked_line, check_op_allowed, parse_role, OpKind, Role, RoomPolicy, PERM_ALL,
    PERM_LOCK_LINES, PERM_NONE,
};
use crate::protocol::{
    build_lan_ws_uri, build_share_protocol_uri, build_share_web_link, build_voice_room_url,
    decode_app_message, encode_app_message, is_valid_collab_nickname, validate_collab_nickname,
    NonceReplayFilter, ProtocolError,
};
use crate::state::{
    apply_ops, compute_document_hash, compute_inverse_ops, describe_field_mask, deserialize_ops,
    diff_shadows, serialize_ops, DocumentShadow, FieldMask, SyncOp, SyncUidGenerator,
};
use crate::transport::{build_lan_hello, build_lan_key, build_lan_welcome, DEFAULT_LAN_PORT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use tokio::sync::mpsc;

/// Presence broadcast throttle window (120 ms).
pub const PRESENCE_THROTTLE_MS: i64 = 120;

/// Maximum plain chat message length in UTF-8 bytes.
pub const MAX_CHAT_BYTES: usize = 4000;

/// Maximum retained chat history entries.
pub const MAX_CHAT_HISTORY: usize = 200;

/// Maximum RAM-only shared chat images kept in the ring buffer.
pub const MAX_SHARED_IMAGES: usize = 20;

/// Maximum decoded JPEG size for a shared chat image (450 KiB).
pub const MAX_SHARED_IMAGE_BYTES: usize = 450 * 1024;

/// Maximum accepted base64url payload string length for `chat_img`.
pub const MAX_SHARED_IMAGE_B64_LEN: usize = 650_000;

/// Maximum retained collaborative edit history records.
pub const MAX_EDIT_HISTORY: usize = 2000;

/// Collaborator cursor/badge RGB palette (matches upstream `ColorForPeer`).
pub const PEER_PALETTE: [[u8; 3]; 8] = [
    [79, 140, 255],  // Blue
    [63, 185, 80],   // Green
    [240, 136, 62],  // Orange
    [188, 140, 255], // Purple
    [247, 120, 186], // Pink
    [57, 197, 207],  // Cyan
    [210, 153, 34],  // Gold
    [248, 81, 73],   // Red
];

/// Returns deterministic RGB badge color for `peer_id`.
pub const fn color_for_peer(peer_id: u32) -> [u8; 3] {
    PEER_PALETTE[(peer_id as usize) % PEER_PALETTE.len()]
}

/// Active session topology mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SessionMode {
    Offline,
    LanHost,
    RelayHost,
    LanPeer,
    RelayPeer,
}

impl Default for SessionMode {
    fn default() -> Self {
        Self::Offline
    }
}

/// Transport connection lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
}

impl Default for ConnectionState {
    fn default() -> Self {
        Self::Disconnected
    }
}

/// Plain text or system chat message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub sender_peer_id: u32,
    pub sender_name: String,
    pub text: String,
    pub is_system: bool,
    pub timestamp: i64,
    pub image_id: u64,
}

/// RAM-only shared JPEG image record (never written to relay disk).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatImageRecord {
    pub id: u64,
    pub sender_peer_id: u32,
    pub sender_name: String,
    pub width: u32,
    pub height: u32,
    pub timestamp: i64,
    pub jpeg_bytes: Vec<u8>,
}

/// Collaborative audit log entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollabEditRecord {
    pub rev: u64,
    pub author_peer_id: u32,
    pub author_name: String,
    pub line_uid: u64,
    pub row_index: i32,
    pub change_type: String,
    pub before_preview: String,
    pub after_preview: String,
    pub timestamp: i64,
}

/// Single-use invite record managed by the Host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalInviteRecord {
    pub id: i64,
    pub code_hint: String,
    pub label: String,
    pub role: Role,
    pub perm_mask: u32,
    pub max_uses: i32,
    pub used_count: i32,
    pub revoked: bool,
    pub code_hash: String,
    pub wrapped_room_key: String,
}

/// Outgoing wire actions produced by [`CollabController`] for the transport driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutgoingWirePacket {
    ControlText { target_peer: u32, json: String },
    AppBinary { target_peer: u32, frame: Vec<u8> },
    DisconnectPeer(u32),
}

/// Events emitted to the UI layer via an unbounded channel.
#[derive(Debug, Clone)]
pub enum CollabUiEvent {
    StateChanged,
    PresenceChanged,
    DocumentUpdated { rev: u64, ops: Vec<SyncOp> },
    SnapshotApplied { rev: u64, project_name: String },
    ChatReceived(ChatMessage),
    ImageReceived(ChatImageRecord),
    ConflictRejected { reason: String, is_conflict: bool },
    StatusNotice(String),
    Error(String),
}

/// Sanitizes plain chat text matching upstream `SanitizePlainChatText`:
/// removes `\r`, control characters `< 0x20` (except `\n` and `\t`), and `0x7F`,
/// then truncates cleanly at a valid UTF-8 character boundary within `max_bytes`.
pub fn sanitize_plain_chat_text(raw: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    for ch in raw.chars() {
        let code = ch as u32;
        if ch == '\r' || code == 0x7F {
            continue;
        }
        if code < 0x20 && ch != '\n' && ch != '\t' {
            continue;
        }
        let ch_len = ch.len_utf8();
        if out.len() + ch_len > max_bytes {
            break;
        }
        out.push(ch);
    }
    out
}

/// Validates JPEG magic bytes (`FF D8` SOI and `FF D9` EOI or SOF segment) and extracts `(width, height)` if present.
pub fn inspect_jpeg_bytes(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 3 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        // Standalone markers without length
        if marker == 0xD8 || marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 1 >= bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15 contain image height/width
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) && seg_len >= 7
        {
            let height = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            if width > 0 && height > 0 {
                return Some((width, height));
            }
        }
        i += seg_len;
    }
    // Minimal valid SOI..EOI JPEG without parsed SOF
    if bytes.ends_with(&[0xFF, 0xD9]) {
        Some((0, 0))
    } else {
        None
    }
}

/// High-level collaboration session coordinator.
pub struct CollabController {
    mode: SessionMode,
    state: ConnectionState,

    relay_url: String,
    relay_access_token: String,
    room_code: String,
    project_name: String,
    host_secret: String,
    nickname: String,
    pending_invite_code: String,
    pending_join_pass: String,
    peer_reconnect_token: String,
    lan_host: String,
    lan_port: u16,
    room_key: Option<Key256>,

    self_peer_id: u32,
    host_peer_id: u32,
    follow_peer_id: u32,
    uid_gen: SyncUidGenerator,
    tx_seq: u32,
    client_op_seq: u64,
    document_synced: bool,
    next_local_invite_id: i64,

    engine: CollabEngine,
    undo_stack: CollabUndoStack,
    failover: HostFailoverMachine,
    replay_filter: NonceReplayFilter,

    members: HashMap<u32, MemberInfo>,
    chat_history: Vec<ChatMessage>,
    shared_images: VecDeque<ChatImageRecord>,
    edit_history: Vec<CollabEditRecord>,
    issued_invites: Vec<LocalInviteRecord>,
    voice_speakers: HashMap<u32, String>,

    unread_messages: usize,
    next_image_id: u64,
    last_presence_sent_ms: Option<i64>,
    last_sent_presence_uid: u64,
    last_sent_presence_video_ms: i32,
    last_resync_req_ms: Option<i64>,

    outgoing: VecDeque<OutgoingWirePacket>,
    ui_tx: mpsc::UnboundedSender<CollabUiEvent>,
}

impl CollabController {
    /// Creates a new offline [`CollabController`] along with its UI event receiver.
    pub fn new(nickname: impl Into<String>) -> (Self, mpsc::UnboundedReceiver<CollabUiEvent>) {
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();
        let ctrl = Self {
            mode: SessionMode::Offline,
            state: ConnectionState::Disconnected,
            relay_url: String::new(),
            relay_access_token: String::new(),
            room_code: String::new(),
            project_name: String::new(),
            host_secret: String::new(),
            nickname: nickname.into(),
            pending_invite_code: String::new(),
            pending_join_pass: String::new(),
            peer_reconnect_token: String::new(),
            lan_host: String::new(),
            lan_port: DEFAULT_LAN_PORT,
            room_key: None,
            self_peer_id: 0,
            host_peer_id: 0,
            follow_peer_id: 0,
            uid_gen: SyncUidGenerator::new(1),
            tx_seq: 0,
            client_op_seq: 0,
            document_synced: false,
            next_local_invite_id: 1,
            engine: CollabEngine::default(),
            undo_stack: CollabUndoStack::new(),
            failover: HostFailoverMachine::default(),
            replay_filter: NonceReplayFilter::new(),
            members: HashMap::new(),
            chat_history: Vec::new(),
            shared_images: VecDeque::new(),
            edit_history: Vec::new(),
            issued_invites: Vec::new(),
            voice_speakers: HashMap::new(),
            unread_messages: 0,
            next_image_id: 1,
            last_presence_sent_ms: None,
            last_sent_presence_uid: 0,
            last_sent_presence_video_ms: -2,
            last_resync_req_ms: None,
            outgoing: VecDeque::new(),
            ui_tx,
        };
        (ctrl, ui_rx)
    }

    // --- State Queries ---

    pub fn is_active(&self) -> bool {
        self.mode != SessionMode::Offline
    }

    pub fn is_host(&self) -> bool {
        matches!(self.mode, SessionMode::LanHost | SessionMode::RelayHost)
    }

    pub fn mode(&self) -> SessionMode {
        self.mode
    }

    pub fn state(&self) -> ConnectionState {
        self.state
    }

    pub fn self_peer_id(&self) -> u32 {
        self.self_peer_id
    }

    pub fn host_peer_id(&self) -> u32 {
        self.host_peer_id
    }

    pub fn host_epoch(&self) -> u64 {
        self.failover.epoch()
    }

    pub fn revision(&self) -> u64 {
        self.engine.rev
    }

    pub fn room_code(&self) -> &str {
        &self.room_code
    }

    pub fn project_name(&self) -> &str {
        &self.project_name
    }

    pub fn room_key(&self) -> Option<&Key256> {
        self.room_key.as_ref()
    }

    pub fn engine(&self) -> &CollabEngine {
        &self.engine
    }

    /// A host starts with its own document. A joining editor must first
    /// receive the host snapshot before turning local edits into proposals.
    pub fn document_synced(&self) -> bool {
        self.document_synced
    }

    pub fn line_lock_owner(&self, uid: u64) -> Option<u32> {
        self.engine.line_locks.get(&uid).copied().filter(|&id| id != 0)
    }

    pub fn shadow(&self) -> &DocumentShadow {
        &self.engine.shadow
    }

    pub fn policy(&self) -> &RoomPolicy {
        &self.engine.policy
    }

    pub fn undo_stack(&self) -> &CollabUndoStack {
        &self.undo_stack
    }

    pub fn failover(&self) -> &HostFailoverMachine {
        &self.failover
    }

    pub fn chat_history(&self) -> &[ChatMessage] {
        &self.chat_history
    }

    pub fn shared_images(&self) -> &VecDeque<ChatImageRecord> {
        &self.shared_images
    }

    pub fn edit_history(&self) -> &[CollabEditRecord] {
        &self.edit_history
    }

    pub fn issued_invites(&self) -> &[LocalInviteRecord] {
        &self.issued_invites
    }

    pub fn unread_messages(&self) -> usize {
        self.unread_messages
    }

    pub fn clear_unread_messages(&mut self) {
        if self.unread_messages != 0 {
            self.unread_messages = 0;
            self.emit_ui(CollabUiEvent::StateChanged);
        }
    }

    pub fn active_voice_speaker(&self) -> Option<&str> {
        self.voice_speakers.values().next().map(String::as_str)
    }

    pub fn self_role(&self) -> Role {
        if let Some(m) = self.members.get(&self.self_peer_id) {
            return m.role;
        }
        if self.is_host() {
            Role::Host
        } else {
            Role::Viewer
        }
    }

    pub fn self_perm_mask(&self) -> u32 {
        if let Some(m) = self.members.get(&self.self_peer_id) {
            return m.perm_mask;
        }
        if self.is_host() {
            PERM_ALL
        } else {
            PERM_NONE
        }
    }

    pub fn can_local_edit_text(&self) -> bool {
        if !self.is_active() {
            return true;
        }
        check_op_allowed(
            self.self_role(),
            self.self_perm_mask(),
            OpKind::EditText,
            1,
            &self.engine.policy,
        )
        .allowed
    }

    pub fn can_local_edit_time(&self) -> bool {
        if !self.is_active() {
            return true;
        }
        check_op_allowed(
            self.self_role(),
            self.self_perm_mask(),
            OpKind::EditTime,
            1,
            &self.engine.policy,
        )
        .allowed
    }

    pub fn can_local_edit_meta(&self) -> bool {
        if !self.is_active() {
            return true;
        }
        check_op_allowed(
            self.self_role(),
            self.self_perm_mask(),
            OpKind::EditMeta,
            1,
            &self.engine.policy,
        )
        .allowed
    }

    /// Returns members sorted with Host first, then ascending `peer_id`.
    pub fn members(&self) -> Vec<MemberInfo> {
        let mut out: Vec<MemberInfo> = self.members.values().cloned().collect();
        out.sort_by(|a, b| {
            b.is_host
                .cmp(&a.is_host)
                .then_with(|| a.peer_id.cmp(&b.peer_id))
        });
        out
    }

    pub fn share_web_link(&self) -> Option<String> {
        if matches!(self.mode, SessionMode::LanHost | SessionMode::LanPeer) {
            return self.share_protocol_uri();
        }
        build_share_web_link(&self.relay_url, &self.room_code, self.room_key.as_ref())
    }

    pub fn share_protocol_uri(&self) -> Option<String> {
        match self.mode {
            SessionMode::LanHost => {
                let host = if self.lan_host.is_empty() {
                    "127.0.0.1"
                } else {
                    &self.lan_host
                };
                Some(build_lan_ws_uri(host, self.lan_port, self.room_key.as_ref()))
            }
            SessionMode::LanPeer | SessionMode::Offline => None,
            SessionMode::RelayHost | SessionMode::RelayPeer => {
                build_share_protocol_uri(&self.relay_url, &self.room_code, self.room_key.as_ref())
            }
        }
    }

    pub fn voice_room_url(&self) -> Option<String> {
        if !matches!(self.mode, SessionMode::RelayHost | SessionMode::RelayPeer) {
            return None;
        }
        build_voice_room_url(&self.relay_url, &self.room_code, Some(&self.nickname))
    }

    /// Drains all queued outgoing wire packets for transmission by the transport layer.
    pub fn drain_outgoing(&mut self) -> Vec<OutgoingWirePacket> {
        self.outgoing.drain(..).collect()
    }

    // --- Session Lifecycle ---

    /// Initializes the controller as an authoritative LAN Host.
    pub fn start_lan_host(
        &mut self,
        project_name: impl Into<String>,
        lan_host_ip: impl Into<String>,
        bound_port: u16,
        policy: RoomPolicy,
        mut initial_doc: DocumentShadow,
    ) {
        self.leave("");
        self.mode = SessionMode::LanHost;
        self.state = ConnectionState::Connected;
        self.project_name = project_name.into();
        self.lan_host = lan_host_ip.into();
        self.lan_port = if bound_port == 0 {
            DEFAULT_LAN_PORT
        } else {
            bound_port
        };
        self.room_code = format!("LAN:{}", self.lan_port);
        self.room_key = Some(generate_room_key());
        self.self_peer_id = 1;
        self.host_peer_id = 1;
        self.uid_gen = SyncUidGenerator::new(1);
        self.uid_gen.ensure_uids(&mut initial_doc);
        self.engine = CollabEngine::new(initial_doc, policy);
        self.failover.reset(1, 1);
        self.document_synced = true;

        self.members.insert(
            1,
            MemberInfo {
                peer_id: 1,
                nickname: self.nickname.clone(),
                color_rgb: color_for_peer(1),
                role: Role::Host,
                perm_mask: PERM_ALL,
                is_self: true,
                is_host: true,
                ..Default::default()
            },
        );
        self.push_system_chat(format!("LAN collaboration room started on {}", self.room_code));
        self.emit_ui(CollabUiEvent::StateChanged);
    }

    /// Prepares the controller to host a room on a Relay server (call [`Self::on_transport_connected`] once WSS opens).
    pub fn start_relay_host(
        &mut self,
        relay_url: impl Into<String>,
        access_token: impl Into<String>,
        project_name: impl Into<String>,
        policy: RoomPolicy,
        mut initial_doc: DocumentShadow,
    ) {
        self.leave("");
        self.mode = SessionMode::RelayHost;
        self.state = ConnectionState::Connecting;
        self.relay_url = relay_url.into();
        self.relay_access_token = access_token.into();
        self.project_name = project_name.into();
        self.room_key = Some(generate_room_key());
        self.uid_gen = SyncUidGenerator::new(1);
        self.uid_gen.ensure_uids(&mut initial_doc);
        self.engine = CollabEngine::new(initial_doc, policy);
        self.document_synced = true;
        self.emit_ui(CollabUiEvent::StateChanged);
    }

    /// Prepares the controller to join a LAN host as a peer.
    pub fn start_lan_peer(
        &mut self,
        host: impl Into<String>,
        port: u16,
        nickname: impl Into<String>,
        room_key: Option<Key256>,
        invite_code: Option<String>,
    ) -> Result<(), String> {
        let nick = nickname.into();
        validate_collab_nickname(&nick)?;
        self.leave("");
        self.mode = SessionMode::LanPeer;
        self.state = ConnectionState::Connecting;
        self.lan_host = host.into();
        self.lan_port = port;
        self.room_code = format!("{}:{}", self.lan_host, self.lan_port);
        self.nickname = nick;
        self.room_key = room_key;
        self.pending_invite_code = invite_code.unwrap_or_default();
        self.emit_ui(CollabUiEvent::StateChanged);
        Ok(())
    }

    /// Prepares the controller to join a Relay room as a peer.
    pub fn start_relay_peer(
        &mut self,
        relay_url: impl Into<String>,
        room_code: impl Into<String>,
        nickname: impl Into<String>,
        room_key: Option<Key256>,
        invite_code: Option<String>,
        join_pass: Option<String>,
    ) -> Result<(), String> {
        let nick = nickname.into();
        validate_collab_nickname(&nick)?;
        self.leave("");
        self.mode = SessionMode::RelayPeer;
        self.state = ConnectionState::Connecting;
        self.relay_url = relay_url.into();
        self.room_code = format_room_code(&room_code.into());
        self.nickname = nick;
        self.room_key = room_key;
        self.pending_invite_code = invite_code.unwrap_or_default();
        self.pending_join_pass = join_pass.unwrap_or_default();
        self.emit_ui(CollabUiEvent::StateChanged);
        Ok(())
    }

    /// Leaves the active collaboration session and clears all ephemeral session state.
    pub fn leave(&mut self, reason: &str) {
        let was_active = self.is_active();
        self.mode = SessionMode::Offline;
        self.state = ConnectionState::Disconnected;
        self.self_peer_id = 0;
        self.host_peer_id = 0;
        self.follow_peer_id = 0;
        self.document_synced = false;
        self.room_key = None;
        self.room_code.clear();
        self.host_secret.clear();
        self.pending_invite_code.clear();
        self.pending_join_pass.clear();
        self.peer_reconnect_token.clear();
        self.lan_host.clear();
        self.members.clear();
        self.outgoing.clear();
        self.engine.line_locks.clear();
        self.engine.rev_history.clear();
        self.engine.rev = 0;
        self.edit_history.clear();
        self.issued_invites.clear();
        self.replay_filter.clear();
        self.shared_images.clear();
        self.voice_speakers.clear();
        self.failover.reset(0, 1);
        self.unread_messages = 0;
        self.last_presence_sent_ms = None;
        self.last_sent_presence_uid = 0;
        self.last_sent_presence_video_ms = -2;
        self.undo_stack.clear();

        if was_active {
            if !reason.is_empty() {
                self.push_system_chat(format!("Disconnected: {}", reason));
            }
            self.emit_ui(CollabUiEvent::StateChanged);
            self.emit_ui(CollabUiEvent::PresenceChanged);
        }
    }

    // --- Transport Event Hooks ---

    /// Called once the underlying WebSocket transport connects; enqueues initial handshake JSON.
    pub fn on_transport_connected(&mut self) {
        match self.mode {
            SessionMode::RelayHost => {
                let msg = if !self.host_secret.is_empty() && !self.room_code.is_empty() {
                    json!({
                        "t": "reconnect_host",
                        "room_code": self.room_code,
                        "host_secret": self.host_secret,
                    })
                } else {
                    let mut m = json!({
                        "t": "create_room",
                        "project_name": self.project_name,
                        "link_enabled": self.engine.policy.link_enabled,
                        "approval_required": self.engine.policy.approval_required,
                        "default_join_role": self.engine.policy.default_join_role.as_str(),
                        "max_peers": 16,
                    });
                    if !self.relay_access_token.is_empty() {
                        m["access_token"] = Value::String(self.relay_access_token.clone());
                    }
                    m
                };
                self.send_control_json(0, &msg);
            }
            SessionMode::RelayPeer => {
                let msg = if !self.peer_reconnect_token.is_empty() && !self.room_code.is_empty() {
                    json!({
                        "t": "reconnect_peer",
                        "nickname": self.nickname,
                        "room_code": self.room_code,
                        "reconnect_token": self.peer_reconnect_token,
                    })
                } else if !self.pending_invite_code.is_empty() {
                    json!({
                        "t": "redeem_invite",
                        "nickname": self.nickname,
                        "invite_code_hash": invite_code_index_hash(&self.pending_invite_code),
                    })
                } else {
                    let mut m = json!({
                        "t": "join_room",
                        "nickname": self.nickname,
                        "room_code": self.room_code,
                    });
                    if !self.pending_join_pass.is_empty() {
                        m["join_pass"] = Value::String(self.pending_join_pass.clone());
                    }
                    m
                };
                self.send_control_json(0, &msg);
            }
            SessionMode::LanPeer => {
                self.state = ConnectionState::Connected;
                let inv_hash = if self.pending_invite_code.is_empty() {
                    None
                } else {
                    Some(invite_code_index_hash(&self.pending_invite_code))
                };
                let hello = build_lan_hello(&self.nickname, inv_hash.as_deref());
                self.send_control_json(0, &hello);
            }
            SessionMode::LanHost | SessionMode::Offline => {}
        }
        self.emit_ui(CollabUiEvent::StateChanged);
    }

    /// LAN host hook when a raw peer WebSocket connects.
    pub fn on_lan_peer_connected(&mut self, peer_id: u32) {
        if self.mode != SessionMode::LanHost {
            return;
        }
        let role = self.engine.policy.default_join_role;
        self.members.insert(
            peer_id,
            MemberInfo {
                peer_id,
                nickname: format!("Peer #{}", peer_id),
                color_rgb: color_for_peer(peer_id),
                role,
                perm_mask: role.default_perm_mask(),
                pending_approval: self.engine.policy.approval_required,
                ..Default::default()
            },
        );
        self.emit_ui(CollabUiEvent::StateChanged);
    }

    /// LAN host hook when a peer WebSocket disconnects.
    pub fn on_lan_peer_disconnected(&mut self, peer_id: u32) {
        if self.mode != SessionMode::LanHost {
            return;
        }
        let name = self
            .members
            .remove(&peer_id)
            .map(|m| m.nickname)
            .unwrap_or_else(|| format!("Peer #{}", peer_id));
        self.engine.release_locks_for_peer(peer_id);
        self.push_system_chat(format!("{} left the room.", name));
        self.broadcast_room_state();
        self.emit_ui(CollabUiEvent::StateChanged);
        self.emit_ui(CollabUiEvent::PresenceChanged);
    }

    /// Processes an incoming plaintext WebSocket control JSON message.
    pub fn handle_control_text(&mut self, from_peer: u32, text: &str, now_ms: i64) {
        let Ok(msg) = serde_json::from_str::<Value>(text) else {
            return;
        };
        self.handle_control_json(from_peer, &msg, now_ms);
    }

    /// Processes a parsed control JSON object.
    pub fn handle_control_json(&mut self, from_peer: u32, msg: &Value, now_ms: i64) {
        let t = jstr(msg, "t");
        match t.as_str() {
            "pong" => {}
            "error" => {
                let code = jstr(msg, "code");
                let m = jstr(msg, "message");
                self.push_system_chat(format!("Server error [{}]: {}", code, m));
                self.emit_ui(CollabUiEvent::Error(m.clone()));
                if code == "RECONNECT_DENIED"
                    && self.mode == SessionMode::RelayPeer
                    && !self.room_code.is_empty()
                {
                    self.peer_reconnect_token.clear();
                    let retry = json!({
                        "t": "join_room",
                        "room_code": self.room_code,
                        "nickname": self.nickname,
                    });
                    self.send_control_json(0, &retry);
                    return;
                }
                if matches!(
                    code.as_str(),
                    "AUTH_REQUIRED"
                        | "ROOM_NOT_FOUND"
                        | "INVITE_UNAVAILABLE"
                        | "LINK_DISABLED"
                        | "BANNED"
                        | "UNAUTHORIZED"
                ) {
                    self.leave(&m);
                }
            }
            "room_created" | "host_attached" => {
                let was_reattach = t == "host_attached" && !self.members.is_empty();
                self.room_code = jstr(msg, "room_code");
                let hs = jstr(msg, "host_secret");
                if !hs.is_empty() {
                    self.host_secret = hs;
                }
                self.self_peer_id = jint(msg, "peer_id", 1) as u32;
                self.host_peer_id = self.self_peer_id;
                self.uid_gen.set_peer_id(self.self_peer_id);
                let msg_epoch = jint(msg, "host_epoch", 0) as u64;
                if was_reattach {
                    self.failover.on_host_reconnected(self.host_peer_id, msg_epoch);
                } else {
                    self.failover
                        .reset(self.host_peer_id, if msg_epoch == 0 { 1 } else { msg_epoch });
                }
                self.state = ConnectionState::Connected;
                self.members.insert(
                    self.self_peer_id,
                    MemberInfo {
                        peer_id: self.self_peer_id,
                        nickname: self.nickname.clone(),
                        color_rgb: color_for_peer(self.self_peer_id),
                        role: Role::Host,
                        perm_mask: PERM_ALL,
                        is_self: true,
                        is_host: true,
                        ..Default::default()
                    },
                );
                let notice = if was_reattach {
                    format!("Reconnected as Host to room {}", self.room_code)
                } else {
                    format!("Relay room ready: {}", self.room_code)
                };
                self.push_system_chat(notice);
                if was_reattach {
                    self.broadcast_room_state();
                    self.broadcast_full_snapshot("");
                }
                self.emit_ui(CollabUiEvent::StateChanged);
            }
            "host_reconnected" if !self.is_host() => {
                let new_host = jint(msg, "host_peer_id", i64::from(self.host_peer_id)) as u32;
                let msg_epoch = jint(msg, "host_epoch", 0) as u64;
                if !self.failover.on_host_reconnected(new_host, msg_epoch) {
                    return;
                }
                self.host_peer_id = self.failover.host_peer_id();
                self.push_system_chat(format!(
                    "Host reconnected to room (epoch #{}).",
                    self.failover.epoch()
                ));
                let hello = json!({
                    "t": "hello",
                    "nickname": self.nickname,
                    "role": self.self_role().as_str(),
                    "perm_mask": self.self_perm_mask(),
                });
                self.send_app_message(self.host_peer_id, &hello, false, false);
                self.emit_ui(CollabUiEvent::StateChanged);
            }
            "room_joined" => {
                self.room_code = jstr(msg, "room_code");
                self.self_peer_id = jint(msg, "peer_id", 0) as u32;
                self.host_peer_id = jint(msg, "host_peer_id", 1) as u32;
                self.uid_gen.set_peer_id(self.self_peer_id.max(1));
                let joined_epoch = jint(msg, "host_epoch", 1) as u64;
                self.failover.reset(
                    self.host_peer_id,
                    if joined_epoch == 0 { 1 } else { joined_epoch },
                );
                self.peer_reconnect_token = jstr(msg, "reconnect_token");
                self.state = ConnectionState::Connected;

                let wrapped = jstr(msg, "wrapped_room_key");
                if !wrapped.is_empty() && !self.pending_invite_code.is_empty() {
                    if let Some(unwrapped) = unwrap_room_key_from_invite(
                        &self.pending_invite_code,
                        &self.room_code,
                        &wrapped,
                    ) {
                        self.room_key = Some(unwrapped);
                    } else {
                        self.push_system_chat(
                            "Failed to unwrap E2EE room key with invite code.".to_string(),
                        );
                    }
                }

                let role = parse_role(&jstr(msg, "assigned_role"));
                let raw_mask = jint(msg, "assigned_perm_mask", 0) as u32;
                let perm_mask = if raw_mask != 0 || role == Role::Viewer {
                    raw_mask
                } else {
                    role.default_perm_mask()
                };
                self.members.insert(
                    self.self_peer_id,
                    MemberInfo {
                        peer_id: self.self_peer_id,
                        nickname: self.nickname.clone(),
                        color_rgb: color_for_peer(self.self_peer_id),
                        role,
                        perm_mask,
                        is_self: true,
                        is_host: self.self_peer_id == self.host_peer_id,
                        ..Default::default()
                    },
                );

                let hello = json!({
                    "t": "hello",
                    "nickname": self.nickname,
                    "role": role.as_str(),
                    "perm_mask": perm_mask,
                    "invite_id": jint(msg, "invite_id", 0),
                    "invite_label": jstr(msg, "invite_label"),
                });
                self.send_app_message(self.host_peer_id, &hello, false, false);
                self.push_system_chat(format!(
                    "Joined room {} as {}",
                    self.room_code,
                    role.as_str()
                ));
                self.emit_ui(CollabUiEvent::StateChanged);
            }
            "peer_joined" if self.is_host() => {
                let pid = jint(msg, "peer_id", 0) as u32;
                if pid == 0 || pid == self.self_peer_id {
                    return;
                }
                let lbl = jstr(msg, "invite_label");
                let rstr = jstr(msg, "assigned_role");
                let role = if rstr.is_empty() {
                    self.engine.policy.default_join_role
                } else {
                    parse_role(&rstr)
                };
                let pmask = jint(msg, "assigned_perm_mask", 0) as u32;
                let perm_mask = if pmask != 0 || role == Role::Viewer {
                    pmask
                } else {
                    role.default_perm_mask()
                };
                let invite_id = jint(msg, "invite_id", 0);
                let pending_approval = invite_id == 0 && self.engine.policy.approval_required;

                self.members.insert(
                    pid,
                    MemberInfo {
                        peer_id: pid,
                        nickname: if lbl.is_empty() {
                            format!("Peer #{}", pid)
                        } else {
                            lbl
                        },
                        color_rgb: color_for_peer(pid),
                        role,
                        perm_mask,
                        invite_id,
                        pending_approval,
                        ..Default::default()
                    },
                );
                self.emit_ui(CollabUiEvent::StateChanged);
            }
            "peer_left" => {
                let pid = jint(msg, "peer_id", 0) as u32;
                if let Some(m) = self.members.remove(&pid) {
                    self.push_system_chat(format!("{} left the room.", m.nickname));
                }
                self.engine.release_locks_for_peer(pid);
                if self.is_host() {
                    self.broadcast_room_state();
                }
                self.emit_ui(CollabUiEvent::StateChanged);
                self.emit_ui(CollabUiEvent::PresenceChanged);
            }
            "kicked" | "room_closed" => {
                let why = jstr(msg, "message");
                self.leave(&why);
            }
            "host_disconnected" => {
                let grace_sec = jint(msg, "grace_sec", 30) as i32;
                self.failover.on_host_disconnected(now_ms, grace_sec);
                self.push_system_chat(format!(
                    "Host temporarily disconnected (grace window {}s)...",
                    grace_sec
                ));
                self.emit_ui(CollabUiEvent::StateChanged);
            }
            "host_timeout" if !self.is_host() => {
                self.tick_failover(now_ms, true);
            }
            "host_changed" => {
                let new_host = jint(msg, "host_peer_id", 0) as u32;
                let msg_epoch = jint(msg, "host_epoch", 0) as u64;
                let prev_host = self.host_peer_id;
                if !self.failover.on_host_changed(new_host, msg_epoch) {
                    return;
                }
                self.host_peer_id = self.failover.host_peer_id();
                if prev_host != 0 && prev_host != new_host {
                    self.engine.release_locks_for_peer(prev_host);
                }
                for (pid, member) in &mut self.members {
                    member.is_host = *pid == new_host;
                    if *pid == new_host {
                        member.role = Role::Host;
                        member.perm_mask = PERM_ALL;
                    } else if *pid == prev_host && member.role == Role::Host {
                        member.role = Role::CoHost;
                        member.perm_mask = Role::CoHost.default_perm_mask();
                    }
                }
                if new_host == self.self_peer_id {
                    self.mode = SessionMode::RelayHost;
                    self.host_secret = jstr(msg, "host_secret");
                    self.engine.rev_history.clear();
                    self.engine.rev += 1;
                    let note = format!(
                        "Host failover completed (epoch #{})",
                        self.failover.epoch()
                    );
                    self.push_system_chat(format!(
                        "You are now the room Host (epoch #{}).",
                        self.failover.epoch()
                    ));
                    self.broadcast_room_state();
                    self.broadcast_full_snapshot(&note);
                } else if self.is_host() {
                    self.mode = SessionMode::RelayPeer;
                    self.host_secret.clear();
                    self.push_system_chat(format!(
                        "Host authority moved to Peer #{} (epoch #{}); demoted to Co-Host.",
                        new_host,
                        self.failover.epoch()
                    ));
                    self.request_resync_from_host(now_ms);
                } else {
                    self.push_system_chat(format!(
                        "Host transferred to Peer #{} (epoch #{}).",
                        new_host,
                        self.failover.epoch()
                    ));
                }
                self.emit_ui(CollabUiEvent::StateChanged);
                self.emit_ui(CollabUiEvent::PresenceChanged);
            }
            "voice_state" => {
                let vpid = jint(msg, "peer_id", 0) as u32;
                let vnick = sanitize_plain_chat_text(&jstr(msg, "nickname"), 64);
                let speaking = jbool(msg, "speaking", false);
                if vpid != 0 {
                    if speaking && !vnick.is_empty() {
                        self.voice_speakers.insert(vpid, vnick);
                    } else {
                        self.voice_speakers.remove(&vpid);
                    }
                    self.emit_ui(CollabUiEvent::StateChanged);
                }
            }
            "voice_peer_joined" => {
                let vnick = sanitize_plain_chat_text(&jstr(msg, "nickname"), 64);
                if !vnick.is_empty() {
                    self.push_system_chat(format!("{} joined P2P voice channel.", vnick));
                }
            }
            "voice_peer_left" => {
                let vpid = jint(msg, "peer_id", 0) as u32;
                self.voice_speakers.remove(&vpid);
                self.emit_ui(CollabUiEvent::StateChanged);
            }
            // LAN direct handshake
            "lan_hello" if self.mode == SessionMode::LanHost && from_peer != 0 => {
                let nick = jstr(msg, "nickname");
                if let Err(nick_err) = validate_collab_nickname(&nick) {
                    let err = json!({
                        "t": "error",
                        "code": "INVALID_NICKNAME",
                        "message": nick_err,
                    });
                    self.send_control_json(from_peer, &err);
                    self.outgoing
                        .push_back(OutgoingWirePacket::DisconnectPeer(from_peer));
                    return;
                }

                let default_role = self.engine.policy.default_join_role;
                let default_approval = self.engine.policy.approval_required;
                let member = self.members.entry(from_peer).or_insert_with(|| MemberInfo {
                    peer_id: from_peer,
                    nickname: nick.clone(),
                    color_rgb: color_for_peer(from_peer),
                    role: default_role,
                    perm_mask: default_role.default_perm_mask(),
                    pending_approval: default_approval,
                    ..Default::default()
                });
                member.nickname = nick;
                member.color_rgb = color_for_peer(from_peer);

                let inv_hash = jstr(msg, "invite_code_hash");
                let mut wrapped_out: Option<String> = None;
                if !inv_hash.is_empty() {
                    let mut matched = false;
                    for inv in &mut self.issued_invites {
                        if !inv.revoked && inv.used_count < inv.max_uses && inv.code_hash == inv_hash
                        {
                            inv.used_count += 1;
                            member.role = inv.role;
                            member.perm_mask = inv.perm_mask;
                            member.invite_id = inv.id;
                            member.pending_approval = false;
                            if !inv.label.is_empty() {
                                member.nickname = inv.label.clone();
                            }
                            wrapped_out = Some(inv.wrapped_room_key.clone());
                            matched = true;
                            break;
                        }
                    }
                    if !matched {
                        let err = json!({
                            "t": "error",
                            "code": "INVITE_UNAVAILABLE",
                            "message": "LAN invite code is invalid, revoked, or already used",
                        });
                        self.send_control_json(from_peer, &err);
                        self.outgoing
                            .push_back(OutgoingWirePacket::DisconnectPeer(from_peer));
                        return;
                    }
                }

                let m_role = member.role;
                let m_mask = member.perm_mask;
                let m_pending = member.pending_approval;
                let m_nick = member.nickname.clone();

                let lan_key_b64 = if wrapped_out.is_none()
                    && self.engine.policy.link_enabled
                    && !m_pending
                {
                    self.room_key.as_ref().map(|k| base64url_encode(k))
                } else {
                    None
                };

                let ack = build_lan_welcome(
                    from_peer,
                    1,
                    &self.room_code,
                    m_role,
                    m_mask,
                    wrapped_out.as_deref(),
                    lan_key_b64.as_deref(),
                );
                self.send_control_json(from_peer, &ack);

                if !m_pending {
                    self.send_full_snapshot_to(from_peer);
                    self.broadcast_room_state();
                    self.push_system_chat(format!("{} joined the LAN room.", m_nick));
                } else {
                    self.push_system_chat(format!("{} is waiting for Host approval.", m_nick));
                }
                self.emit_ui(CollabUiEvent::StateChanged);
            }
            "lan_welcome" if self.mode == SessionMode::LanPeer => {
                self.self_peer_id = jint(msg, "peer_id", 0) as u32;
                self.host_peer_id = jint(msg, "host_peer_id", 1) as u32;
                self.uid_gen.set_peer_id(self.self_peer_id.max(1));
                let rc = jstr(msg, "room_code");
                if !rc.is_empty() {
                    self.room_code = rc;
                }
                let wrapped = jstr(msg, "wrapped_room_key");
                if !wrapped.is_empty() && !self.pending_invite_code.is_empty() {
                    if let Some(unwrapped) = unwrap_room_key_from_invite(
                        &self.pending_invite_code,
                        &self.room_code,
                        &wrapped,
                    ) {
                        self.room_key = Some(unwrapped);
                    }
                } else if self.room_key.is_none() {
                    let lan_key_b64 = jstr(msg, "lan_session_key");
                    if let Some(raw) = base64url_decode(&lan_key_b64) {
                        if raw.len() == 32 {
                            let mut k = [0u8; 32];
                            k.copy_from_slice(&raw);
                            self.room_key = Some(k);
                        }
                    }
                }
                let role = parse_role(&jstr(msg, "assigned_role"));
                let perm_mask = jint(msg, "assigned_perm_mask", 0) as u32;
                self.members.insert(
                    self.self_peer_id,
                    MemberInfo {
                        peer_id: self.self_peer_id,
                        nickname: self.nickname.clone(),
                        color_rgb: color_for_peer(self.self_peer_id),
                        role,
                        perm_mask,
                        is_self: true,
                        ..Default::default()
                    },
                );
                self.push_system_chat(format!("Connected to LAN room {}", self.room_code));
                self.emit_ui(CollabUiEvent::StateChanged);
            }
            "lan_key" if self.mode == SessionMode::LanPeer => {
                if self.room_key.is_none() {
                    let lan_key_b64 = jstr(msg, "lan_session_key");
                    if let Some(raw) = base64url_decode(&lan_key_b64) {
                        if raw.len() == 32 {
                            let mut k = [0u8; 32];
                            k.copy_from_slice(&raw);
                            self.room_key = Some(k);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Processes an incoming binary frame (decrypts E2EE, enforces 8192-nonce replay filter, decompresses zlib).
    pub fn handle_binary_frame(
        &mut self,
        lan_peer_id: u32,
        data: &[u8],
        now_ms: i64,
    ) -> Result<(), ProtocolError> {
        let auth_lan_id = if self.mode == SessionMode::LanHost && lan_peer_id != 0 {
            Some(lan_peer_id)
        } else {
            None
        };
        let decoded = decode_app_message(
            data,
            self.room_key.as_ref(),
            Some(&mut self.replay_filter),
            auth_lan_id,
        )?;
        self.handle_app_message(decoded.sender_peer_id, &decoded.message, now_ms);
        Ok(())
    }

    /// Dispatches a decrypted JSON application message.
    pub fn handle_app_message(&mut self, from_peer: u32, msg: &Value, now_ms: i64) {
        let t = jstr(msg, "t");
        match t.as_str() {
            "hello" if self.is_host() => {
                let nick = jstr(msg, "nickname");
                if !is_valid_collab_nickname(&nick) {
                    self.kick_member(from_peer);
                    self.push_system_chat(format!(
                        "Blocked peer #{} due to invalid nickname.",
                        from_peer
                    ));
                    return;
                }
                let default_role = self.engine.policy.default_join_role;
                let default_approval = self.engine.policy.approval_required;
                let member = self.members.entry(from_peer).or_insert_with(|| MemberInfo {
                    peer_id: from_peer,
                    nickname: nick.clone(),
                    color_rgb: color_for_peer(from_peer),
                    role: default_role,
                    perm_mask: default_role.default_perm_mask(),
                    pending_approval: default_approval,
                    ..Default::default()
                });
                member.nickname = nick.clone();
                member.color_rgb = color_for_peer(from_peer);
                let pending = member.pending_approval;
                if !pending {
                    self.send_full_snapshot_to(from_peer);
                    self.broadcast_room_state();
                    self.push_system_chat(format!("{} joined the room.", nick));
                } else {
                    self.push_system_chat(format!("{} is requesting approval to join.", nick));
                }
                self.emit_ui(CollabUiEvent::StateChanged);
            }
            "resync_req" if self.is_host() => {
                self.send_full_snapshot_to(from_peer);
            }
            "snapshot_full" if !self.is_host() => {
                let msg_epoch = jint(msg, "host_epoch", 0) as u64;
                if !self.failover.accept_authority_message(msg_epoch, from_peer) {
                    return;
                }
                if msg_epoch > self.failover.epoch() {
                    let next_host = if from_peer != 0 {
                        from_peer
                    } else {
                        self.host_peer_id
                    };
                    self.failover.on_host_changed(next_host, msg_epoch);
                }
                let rev = jint(msg, "rev", 1) as u64;
                self.project_name = jstr(msg, "project_name");
                let note = jstr(msg, "note");
                if let Some(doc_val) = msg.get("doc") {
                    let incoming = DocumentShadow::from_json(doc_val);
                    self.engine.reset_document(incoming, rev);
                    self.document_synced = true;
                    self.undo_stack.clear();
                    self.emit_ui(CollabUiEvent::SnapshotApplied {
                        rev,
                        project_name: self.project_name.clone(),
                    });
                }
                if !note.is_empty() {
                    self.push_system_chat(note);
                }
                self.emit_ui(CollabUiEvent::StateChanged);
                self.emit_ui(CollabUiEvent::PresenceChanged);
            }
            "room_state" if !self.is_host() => {
                let msg_epoch = jint(msg, "host_epoch", 0) as u64;
                if !self.failover.accept_authority_message(msg_epoch, from_peer) {
                    return;
                }
                self.engine.policy.global_frozen = jbool(msg, "frozen", false);
                self.engine.policy.link_enabled = jbool(msg, "link_enabled", true);
                self.engine.policy.approval_required = jbool(msg, "approval_required", false);
                self.engine.policy.bulk_op_threshold = jint(msg, "bulk_threshold", 50) as u32;

                if let Some(marr) = msg.get("members").and_then(Value::as_array) {
                    let mut next = HashMap::new();
                    for el in marr {
                        let pid = jint(el, "peer_id", 0) as u32;
                        let mut m = MemberInfo {
                            peer_id: pid,
                            nickname: jstr(el, "nickname"),
                            color_rgb: color_for_peer(pid),
                            role: parse_role(&jstr(el, "role")),
                            perm_mask: jint(el, "perm_mask", 0) as u32,
                            is_host: jbool(el, "is_host", false),
                            is_self: pid == self.self_peer_id,
                            pending_approval: jbool(el, "pending", false),
                            ..Default::default()
                        };
                        if let Some(old) = self.members.get(&pid) {
                            m.active_uid = old.active_uid;
                            m.active_row = old.active_row;
                            m.video_ms = old.video_ms;
                        }
                        next.insert(pid, m);
                    }
                    self.members = next;
                }
                if let Some(larr) = msg.get("locks").and_then(Value::as_array) {
                    self.engine.line_locks.clear();
                    for el in larr {
                        let uid = jstr(el, "uid").parse::<u64>().unwrap_or(0);
                        let owner = jint(el, "owner", 0) as u32;
                        if uid != 0 && owner != 0 {
                            self.engine.line_locks.insert(uid, owner);
                        }
                    }
                }
                self.emit_ui(CollabUiEvent::StateChanged);
                self.emit_ui(CollabUiEvent::PresenceChanged);
            }
            "op_propose" if self.is_host() => {
                let Some(member) = self.members.get(&from_peer) else {
                    return;
                };
                if member.pending_approval {
                    return;
                }
                let proposer = member.identity();
                let member_nick = member.nickname.clone();

                let Some(ops_val) = msg.get("ops") else {
                    return;
                };
                let ops = deserialize_ops(ops_val);
                if ops.is_empty() {
                    return;
                }
                let base_rev = jint(msg, "base_rev", 0) as u64;
                let client_op_id = jstr(msg, "client_op_id");

                let before = self.engine.shadow.clone();
                let outcome = self.engine.submit_proposal(&proposer, base_rev, &ops);

                if !outcome.accepted {
                    let is_conflict = outcome.conflict_kind != ConflictKind::PermissionOrLockDenied;
                    let mut rej = json!({
                        "t": "op_reject",
                        "host_epoch": self.failover.epoch(),
                        "client_op_id": client_op_id,
                        "reason": outcome.reason,
                        "is_conflict": is_conflict,
                    });
                    if let Some(fc) = outcome.conflicts.first() {
                        rej["conflict_uid"] = Value::String(fc.uid.to_string());
                        rej["conflict_fields"] =
                            Value::String(describe_field_mask(fc.conflicting_fields));
                        rej["remote_preview"] = Value::String(fc.remote_preview.clone());
                        rej["local_preview"] = Value::String(fc.local_preview.clone());
                    }
                    self.send_app_message(from_peer, &rej, false, false);
                    self.send_full_snapshot_to(from_peer);
                    if is_conflict {
                        self.push_system_chat(format!(
                            "Blocked conflicting edit from {}: {}",
                            member_nick, outcome.reason
                        ));
                    }
                    return;
                }

                let new_rev = self.engine.rev;
                self.record_edit_history(new_rev, from_peer, &before, &outcome.resolved_ops);

                let commit = json!({
                    "t": "op_commit",
                    "host_epoch": self.failover.epoch(),
                    "rev": new_rev,
                    "author_id": from_peer,
                    "client_op_id": client_op_id,
                    "auto_merged": outcome.auto_merged,
                    "ops": serialize_ops(&outcome.resolved_ops),
                    "hash": self.engine.document_hash(),
                });
                self.send_app_message(0, &commit, true, false);
                self.emit_ui(CollabUiEvent::DocumentUpdated {
                    rev: new_rev,
                    ops: outcome.resolved_ops,
                });
            }
            "op_commit" if !self.is_host() => {
                let msg_epoch = jint(msg, "host_epoch", 0) as u64;
                if !self.failover.accept_authority_message(msg_epoch, from_peer) {
                    return;
                }
                let incoming_rev = jint(msg, "rev", 0) as u64;
                let author = jint(msg, "author_id", 0) as u32;
                let auto_merged = jbool(msg, "auto_merged", false);
                let rev_gap = self.engine.rev > 0 && incoming_rev > self.engine.rev + 1;
                self.engine.rev = incoming_rev;

                if author != self.self_peer_id {
                    if let Some(ops_val) = msg.get("ops") {
                        let ops = deserialize_ops(ops_val);
                        let before = self.engine.shadow.clone();
                        apply_ops(&mut self.engine.shadow, &ops);
                        self.record_edit_history(incoming_rev, author, &before, &ops);
                        self.emit_ui(CollabUiEvent::DocumentUpdated {
                            rev: incoming_rev,
                            ops,
                        });
                    }
                } else if auto_merged {
                    self.emit_ui(CollabUiEvent::StatusNotice(
                        "Concurrent edit auto-merged across different fields.".to_string(),
                    ));
                }

                let expected_hash = jstr(msg, "hash");
                if rev_gap
                    || (!expected_hash.is_empty()
                        && compute_document_hash(&self.engine.shadow) != expected_hash)
                {
                    self.request_resync_from_host(now_ms);
                }
            }
            "op_reject" if !self.is_host() => {
                let msg_epoch = jint(msg, "host_epoch", 0) as u64;
                if !self.failover.accept_authority_message(msg_epoch, from_peer) {
                    return;
                }
                let reason = jstr(msg, "reason");
                let is_conflict = jbool(msg, "is_conflict", false);
                if is_conflict {
                    self.push_system_chat(format!(
                        "Conflict rejected (your text preserved in log): {}",
                        reason
                    ));
                } else {
                    self.push_system_chat(format!("Edit rejected: {}", reason));
                }
                self.emit_ui(CollabUiEvent::ConflictRejected {
                    reason,
                    is_conflict,
                });
            }
            "presence" => {
                let pid = jint(msg, "peer_id", i64::from(from_peer)) as u32;
                if pid == self.self_peer_id {
                    return;
                }
                let uid = jstr(msg, "uid").parse::<u64>().unwrap_or(0);
                let video_ms = jint(msg, "video_ms", -1) as i32;
                let row = self
                    .engine
                    .shadow
                    .line_order
                    .iter()
                    .position(|&u| u == uid)
                    .map(|idx| idx as i32)
                    .unwrap_or(-1);
                if let Some(member) = self.members.get_mut(&pid) {
                    member.active_uid = uid;
                    member.video_ms = video_ms;
                    member.active_row = row;
                }
                if self.mode == SessionMode::LanHost {
                    let targets: Vec<u32> = self
                        .members
                        .keys()
                        .copied()
                        .filter(|&k| k != self.self_peer_id && k != pid)
                        .collect();
                    for target in targets {
                        self.send_app_message(target, msg, false, false);
                    }
                }
                self.emit_ui(CollabUiEvent::PresenceChanged);
            }
            "lock_req" if self.is_host() => {
                let Some(member) = self.members.get(&from_peer) else {
                    return;
                };
                if member.pending_approval || (member.perm_mask & PERM_LOCK_LINES) == 0 {
                    return;
                }
                let actor = member.identity();
                let lock = jbool(msg, "lock", true);
                if let Some(uids) = msg.get("uids").and_then(Value::as_array) {
                    for u in uids {
                        let uid = u.as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                        if uid == 0 || (lock && !self.engine.shadow.lines.contains_key(&uid)) {
                            continue;
                        }
                        if lock {
                            self.engine.lock_line(uid, &actor);
                        } else {
                            self.engine.unlock_line(uid, &actor);
                        }
                    }
                    self.broadcast_room_state();
                    self.emit_ui(CollabUiEvent::PresenceChanged);
                }
            }
            "chat" => {
                let spid = jint(msg, "peer_id", i64::from(from_peer)) as u32;
                let mut sname = sanitize_plain_chat_text(&jstr(msg, "name"), 64);
                let text = sanitize_plain_chat_text(&jstr(msg, "text"), MAX_CHAT_BYTES);
                if text.is_empty() {
                    return;
                }
                if sname.is_empty() {
                    if let Some(m) = self.members.get(&spid) {
                        sname = m.nickname.clone();
                    }
                }
                let ts = jint(msg, "ts", chrono::Utc::now().timestamp());
                let cm = ChatMessage {
                    sender_peer_id: spid,
                    sender_name: sname,
                    text,
                    is_system: false,
                    timestamp: ts,
                    image_id: 0,
                };
                self.push_chat_entry(cm.clone());
                if self.mode == SessionMode::LanHost && from_peer != self.self_peer_id {
                    let targets: Vec<u32> = self
                        .members
                        .keys()
                        .copied()
                        .filter(|&k| k != self.self_peer_id && k != from_peer)
                        .collect();
                    for target in targets {
                        self.send_app_message(target, msg, false, false);
                    }
                }
                if spid != self.self_peer_id {
                    self.unread_messages += 1;
                    self.emit_ui(CollabUiEvent::StateChanged);
                }
                self.emit_ui(CollabUiEvent::ChatReceived(cm));
            }
            "chat_img" => {
                let spid = jint(msg, "peer_id", i64::from(from_peer)) as u32;
                let mut sname = sanitize_plain_chat_text(&jstr(msg, "name"), 64);
                if sname.is_empty() {
                    if let Some(m) = self.members.get(&spid) {
                        sname = m.nickname.clone();
                    }
                }
                let b64 = jstr(msg, "b64");
                if b64.is_empty() || b64.len() > MAX_SHARED_IMAGE_B64_LEN {
                    return;
                }
                let Some(raw) = base64url_decode(&b64) else {
                    return;
                };
                if raw.is_empty() || raw.len() > MAX_SHARED_IMAGE_BYTES {
                    return;
                }
                let Some((parsed_w, parsed_h)) = inspect_jpeg_bytes(&raw) else {
                    return;
                };
                let width = if parsed_w > 0 {
                    parsed_w
                } else {
                    jint(msg, "w", 0).max(0) as u32
                };
                let height = if parsed_h > 0 {
                    parsed_h
                } else {
                    jint(msg, "h", 0).max(0) as u32
                };
                let ts = jint(msg, "ts", chrono::Utc::now().timestamp());

                let img_id = self.next_image_id;
                self.next_image_id += 1;
                let rec = ChatImageRecord {
                    id: img_id,
                    sender_peer_id: spid,
                    sender_name: sname.clone(),
                    width,
                    height,
                    timestamp: ts,
                    jpeg_bytes: raw,
                };
                self.shared_images.push_back(rec.clone());
                while self.shared_images.len() > MAX_SHARED_IMAGES {
                    self.shared_images.pop_front();
                }

                let cm = ChatMessage {
                    sender_peer_id: spid,
                    sender_name: sname,
                    text: format!(
                        "[Image #{} ({}x{}) - click View Images]",
                        img_id, width, height
                    ),
                    is_system: false,
                    timestamp: ts,
                    image_id: img_id,
                };
                self.push_chat_entry(cm.clone());
                if self.mode == SessionMode::LanHost && from_peer != self.self_peer_id {
                    let targets: Vec<u32> = self
                        .members
                        .keys()
                        .copied()
                        .filter(|&k| k != self.self_peer_id && k != from_peer)
                        .collect();
                    for target in targets {
                        self.send_app_message(target, msg, false, false);
                    }
                }
                if spid != self.self_peer_id {
                    self.unread_messages += 1;
                    self.emit_ui(CollabUiEvent::StateChanged);
                }
                self.emit_ui(CollabUiEvent::ImageReceived(rec));
                self.emit_ui(CollabUiEvent::ChatReceived(cm));
            }
            _ => {}
        }
    }

    // --- Local Actions ---

    /// Request the selected line locks, or release them. On peers the host's
    /// room_state reply remains authoritative; no optimistic local lock is set.
    pub fn set_line_locks(&mut self, uids: &[u64], lock: bool) -> Result<(), String> {
        if !self.document_synced || self.state != ConnectionState::Connected || self.self_peer_id == 0 {
            return Err("Waiting for the collaboration document".into());
        }
        if !self.is_host() && self.self_perm_mask() & PERM_LOCK_LINES == 0 {
            return Err("You do not have permission to lock lines.".into());
        }
        let mut seen = std::collections::HashSet::new();
        let targets: Vec<_> = uids.iter().copied().filter(|&uid| {
            uid != 0
                && seen.insert(uid)
                && if lock { self.engine.shadow.lines.contains_key(&uid) }
                   else { self.engine.line_locks.contains_key(&uid) }
        }).collect();
        if targets.is_empty() {
            return Err("No matching subtitle lines".into());
        }
        if targets.iter().any(|&uid| !self.can_peer_modify_line(self.self_peer_id, uid)) {
            return Err("Line is locked by another collaborator".into());
        }
        if self.is_host() {
            let actor = PeerIdentity {
                peer_id: self.self_peer_id,
                role: Role::Host,
                perm_mask: PERM_ALL,
                is_host: true,
                pending_approval: false,
            };
            for uid in targets {
                if lock {
                    self.engine.lock_line(uid, &actor);
                } else {
                    self.engine.unlock_line(uid, &actor);
                }
            }
            self.broadcast_room_state();
            self.emit_ui(CollabUiEvent::PresenceChanged);
        } else {
            if self.host_peer_id == 0 {
                return Err("Waiting for the room host".into());
            }
            let ids: Vec<_> = targets.iter().map(u64::to_string).collect();
            let request = json!({"t": "lock_req", "lock": lock, "uids": ids});
            self.send_app_message(self.host_peer_id, &request, false, false);
        }
        Ok(())
    }

    /// Submits local edits (diffed from `next_shadow` against current shadow) to the session.
    /// Returns `Err(reason)` if blocked locally by role permissions or mandatory line locks.
    pub fn submit_local_document_change(
        &mut self,
        description: impl Into<String>,
        mut next_shadow: DocumentShadow,
    ) -> Result<Vec<SyncOp>, String> {
        if !self.is_active() || !self.document_synced {
            return Ok(Vec::new());
        }
        self.uid_gen.ensure_uids(&mut next_shadow);
        let ops = diff_shadows(&self.engine.shadow, &next_shadow);
        if ops.is_empty() {
            return Ok(Vec::new());
        }

        let self_identity = PeerIdentity {
            peer_id: self.self_peer_id,
            role: self.self_role(),
            perm_mask: self.self_perm_mask(),
            is_host: self.is_host(),
            pending_approval: false,
        };
        self.engine
            .validate_ops_against_policy_and_locks(&self_identity, &ops)?;

        let before = self.engine.shadow.clone();
        let inv = compute_inverse_ops(&before, &ops);
        self.engine.shadow = next_shadow;
        self.record_edit_history(self.engine.rev + 1, self.self_peer_id, &before, &ops);
        self.submit_local_ops(description.into(), ops.clone(), inv, true);
        Ok(ops)
    }

    /// Triggers per-user local Undo without reverting teammates' edits.
    pub fn undo(&mut self) -> Option<Vec<SyncOp>> {
        if !self.is_active() {
            return None;
        }
        let entry = self.undo_stack.pop_undo()?;
        apply_ops(&mut self.engine.shadow, &entry.inverse_ops);
        self.submit_local_ops(
            entry.description,
            entry.inverse_ops.clone(),
            entry.forward_ops,
            false,
        );
        self.emit_ui(CollabUiEvent::DocumentUpdated {
            rev: self.engine.rev,
            ops: entry.inverse_ops.clone(),
        });
        Some(entry.inverse_ops)
    }

    /// Triggers per-user local Redo.
    pub fn redo(&mut self) -> Option<Vec<SyncOp>> {
        if !self.is_active() {
            return None;
        }
        let entry = self.undo_stack.pop_redo()?;
        apply_ops(&mut self.engine.shadow, &entry.forward_ops);
        self.submit_local_ops(
            entry.description,
            entry.forward_ops.clone(),
            entry.inverse_ops,
            false,
        );
        self.emit_ui(CollabUiEvent::DocumentUpdated {
            rev: self.engine.rev,
            ops: entry.forward_ops.clone(),
        });
        Some(entry.forward_ops)
    }

    fn submit_local_ops(
        &mut self,
        desc: String,
        forward_ops: Vec<SyncOp>,
        inverse_ops: Vec<SyncOp>,
        record_undo: bool,
    ) {
        if record_undo && !inverse_ops.is_empty() {
            self.undo_stack
                .push(desc, inverse_ops, forward_ops.clone());
        }
        if self.is_host() {
            self.engine.rev += 1;
            let rev = self.engine.rev;
            self.engine
                .push_revision(rev, self.self_peer_id, forward_ops.clone());
            let commit = json!({
                "t": "op_commit",
                "host_epoch": self.failover.epoch(),
                "rev": rev,
                "author_id": self.self_peer_id,
                "ops": serialize_ops(&forward_ops),
                "hash": self.engine.document_hash(),
            });
            self.send_app_message(0, &commit, true, true);
        } else {
            self.client_op_seq += 1;
            let prop = json!({
                "t": "op_propose",
                "host_epoch": self.failover.epoch(),
                "base_rev": self.engine.rev,
                "client_op_id": self.client_op_seq.to_string(),
                "ops": serialize_ops(&forward_ops),
            });
            self.send_app_message(self.host_peer_id, &prop, false, false);
        }
    }

    /// Updates local cursor/video presence, enforcing the 120 ms throttle window and suppressing duplicates.
    /// Returns `true` if a presence message was actually queued for broadcast.
    pub fn update_local_presence(
        &mut self,
        now_ms: i64,
        active_uid: u64,
        video_ms: i32,
    ) -> bool {
        if !self.is_active() || self.state != ConnectionState::Connected {
            return false;
        }
        if active_uid == self.last_sent_presence_uid && video_ms == self.last_sent_presence_video_ms
        {
            return false;
        }
        if let Some(last_ms) = self.last_presence_sent_ms {
            if now_ms - last_ms < PRESENCE_THROTTLE_MS {
                return false;
            }
        }
        self.last_presence_sent_ms = Some(now_ms);
        self.last_sent_presence_uid = active_uid;
        self.last_sent_presence_video_ms = video_ms;

        if let Some(m) = self.members.get_mut(&self.self_peer_id) {
            m.active_uid = active_uid;
            m.video_ms = video_ms;
        }

        let msg = json!({
            "t": "presence",
            "peer_id": self.self_peer_id,
            "uid": active_uid.to_string(),
            "video_ms": video_ms,
        });
        let target = if self.is_host() { 0 } else { self.host_peer_id };
        self.send_app_message(target, &msg, self.mode != SessionMode::LanPeer, true);
        true
    }

    /// Sends a sanitized plain chat message (4000 B cap, 200 history ring).
    pub fn send_chat(&mut self, text: &str) -> Option<ChatMessage> {
        if !self.is_active() || self.state != ConnectionState::Connected {
            return None;
        }
        let clean = sanitize_plain_chat_text(text, MAX_CHAT_BYTES);
        if clean.is_empty() {
            return None;
        }
        let ts = chrono::Utc::now().timestamp();
        let cm = ChatMessage {
            sender_peer_id: self.self_peer_id,
            sender_name: self.nickname.clone(),
            text: clean.clone(),
            is_system: false,
            timestamp: ts,
            image_id: 0,
        };
        self.push_chat_entry(cm.clone());
        self.emit_ui(CollabUiEvent::ChatReceived(cm.clone()));

        let msg = json!({
            "t": "chat",
            "peer_id": self.self_peer_id,
            "name": self.nickname,
            "text": clean,
            "ts": ts,
        });
        let target = if self.is_host() { 0 } else { self.host_peer_id };
        self.send_app_message(target, &msg, self.mode != SessionMode::LanPeer, true);
        Some(cm)
    }

    /// Sends a validated JPEG image over the E2EE channel and stores it in the RAM-only 20-image ring.
    pub fn send_chat_image_jpeg(
        &mut self,
        jpeg_bytes: Vec<u8>,
        fallback_width: u32,
        fallback_height: u32,
    ) -> Result<ChatImageRecord, String> {
        if !self.is_active() || self.state != ConnectionState::Connected {
            return Err("Not connected to a collaboration room.".to_string());
        }
        if jpeg_bytes.is_empty() || jpeg_bytes.len() > MAX_SHARED_IMAGE_BYTES {
            return Err(format!(
                "Image exceeds size limit ({} bytes).",
                MAX_SHARED_IMAGE_BYTES
            ));
        }
        let (parsed_w, parsed_h) = inspect_jpeg_bytes(&jpeg_bytes)
            .ok_or_else(|| "Invalid JPEG image payload.".to_string())?;
        let width = if parsed_w > 0 { parsed_w } else { fallback_width };
        let height = if parsed_h > 0 { parsed_h } else { fallback_height };

        let b64 = base64url_encode(&jpeg_bytes);
        let ts = chrono::Utc::now().timestamp();
        let img_id = self.next_image_id;
        self.next_image_id += 1;

        let rec = ChatImageRecord {
            id: img_id,
            sender_peer_id: self.self_peer_id,
            sender_name: self.nickname.clone(),
            width,
            height,
            timestamp: ts,
            jpeg_bytes,
        };
        self.shared_images.push_back(rec.clone());
        while self.shared_images.len() > MAX_SHARED_IMAGES {
            self.shared_images.pop_front();
        }

        let cm = ChatMessage {
            sender_peer_id: self.self_peer_id,
            sender_name: self.nickname.clone(),
            text: format!(
                "[Image #{} ({}x{}) - click View Images]",
                img_id, width, height
            ),
            is_system: false,
            timestamp: ts,
            image_id: img_id,
        };
        self.push_chat_entry(cm.clone());
        self.emit_ui(CollabUiEvent::ChatReceived(cm));

        let msg = json!({
            "t": "chat_img",
            "peer_id": self.self_peer_id,
            "name": self.nickname,
            "w": width,
            "h": height,
            "ts": ts,
            "b64": b64,
        });
        let target = if self.is_host() { 0 } else { self.host_peer_id };
        self.send_app_message(target, &msg, self.mode != SessionMode::LanPeer, true);
        Ok(rec)
    }

    // --- Host Management & Failover ---

    pub fn set_member_role_and_perms(&mut self, peer_id: u32, role: Role, perm_mask: u32) {
        if !self.is_host() {
            return;
        }
        let Some(m) = self.members.get_mut(&peer_id) else {
            return;
        };
        if m.is_host {
            return;
        }
        m.role = role;
        m.perm_mask = perm_mask;
        let nick = m.nickname.clone();
        self.push_system_chat(format!("Updated {} -> {}", nick, role.as_str()));
        self.broadcast_room_state();
        self.emit_ui(CollabUiEvent::StateChanged);
    }

    pub fn set_global_frozen(&mut self, frozen: bool) {
        if !self.is_host() {
            return;
        }
        self.engine.policy.global_frozen = frozen;
        self.push_system_chat(if frozen {
            "Host froze the document (read-only for non-admins).".to_string()
        } else {
            "Host unfroze the document.".to_string()
        });
        self.broadcast_room_state();
        self.emit_ui(CollabUiEvent::StateChanged);
    }

    pub fn approve_pending_peer(&mut self, peer_id: u32, accept: bool) {
        if !self.is_host() {
            return;
        }
        let Some(m) = self.members.get_mut(&peer_id) else {
            return;
        };
        if !m.pending_approval {
            return;
        }
        if !accept {
            self.kick_member(peer_id);
            return;
        }
        m.pending_approval = false;
        let nick = m.nickname.clone();
        if self.mode == SessionMode::LanHost {
            if let Some(key) = &self.room_key {
                let key_msg = build_lan_key(&base64url_encode(key));
                self.send_control_json(peer_id, &key_msg);
            }
        }
        self.send_full_snapshot_to(peer_id);
        self.broadcast_room_state();
        self.push_system_chat(format!("Approved {} to join.", nick));
        self.emit_ui(CollabUiEvent::StateChanged);
    }

    pub fn kick_member(&mut self, peer_id: u32) {
        if !self.is_host() || peer_id == self.self_peer_id {
            return;
        }
        if self.mode == SessionMode::LanHost {
            let k = json!({ "t": "kicked", "message": "Removed by host" });
            self.send_control_json(peer_id, &k);
            self.outgoing
                .push_back(OutgoingWirePacket::DisconnectPeer(peer_id));
        } else if self.mode == SessionMode::RelayHost {
            let k = json!({ "t": "kick_peer", "target_peer_id": peer_id });
            self.send_control_json(0, &k);
        }
        self.members.remove(&peer_id);
        self.engine.release_locks_for_peer(peer_id);
        self.broadcast_room_state();
        self.emit_ui(CollabUiEvent::StateChanged);
    }

    /// Issues a single-use invite locally (also prepares the zero-knowledge `LocalInviteRecord` for relay POST).
    pub fn issue_local_invite(
        &mut self,
        label: impl Into<String>,
        custom_code: Option<&str>,
        role: Role,
        perm_mask: u32,
        max_uses: i32,
    ) -> Result<(String, LocalInviteRecord), String> {
        if !self.is_host() {
            return Err("Only the room host can issue invite codes.".to_string());
        }
        let code = match custom_code {
            Some(c) if !c.is_empty() => c.to_string(),
            _ => generate_invite_code(),
        };
        let code_hash = invite_code_index_hash(&code);
        let hint = invite_code_hint(&code);
        let wrapped = self
            .room_key
            .as_ref()
            .map(|k| wrap_room_key_for_invite(&code, &self.room_code, k))
            .unwrap_or_default();
        let id = self.next_local_invite_id;
        self.next_local_invite_id += 1;

        let rec = LocalInviteRecord {
            id,
            code_hint: hint.clone(),
            label: label.into(),
            role,
            perm_mask,
            max_uses: if max_uses <= 0 { 1 } else { max_uses },
            used_count: 0,
            revoked: false,
            code_hash,
            wrapped_room_key: wrapped,
        };
        self.issued_invites.push(rec.clone());
        self.push_system_chat(format!(
            "Issued single-use invite ({}) for {}",
            hint,
            if rec.label.is_empty() {
                role.as_str()
            } else {
                &rec.label
            }
        ));
        self.emit_ui(CollabUiEvent::StateChanged);
        Ok((code, rec))
    }

    /// Revokes an issued invite by ID and kicks any live LAN peer bound to it.
    pub fn revoke_local_invite(&mut self, invite_id: i64) -> Result<(), String> {
        if !self.is_host() {
            return Err("Only host can revoke invites.".to_string());
        }
        for inv in &mut self.issued_invites {
            if inv.id == invite_id {
                inv.revoked = true;
            }
        }
        if self.mode == SessionMode::LanHost {
            let to_kick: Vec<u32> = self
                .members
                .values()
                .filter(|m| m.invite_id == invite_id)
                .map(|m| m.peer_id)
                .collect();
            for pid in to_kick {
                self.kick_member(pid);
            }
        }
        self.emit_ui(CollabUiEvent::StateChanged);
        Ok(())
    }

    /// Advances the host failover election timer; emits `claim_host` if it is this peer's turn.
    pub fn tick_failover(&mut self, now_ms: i64, relay_signaled_timeout: bool) -> bool {
        if !self.is_active() || self.is_host() {
            return false;
        }
        let identities: Vec<PeerIdentity> = self.members.values().map(MemberInfo::identity).collect();
        let act = self.failover.tick(
            now_ms,
            self.self_peer_id,
            &identities,
            relay_signaled_timeout,
            3000,
        );
        if act.should_claim_host {
            let claim = json!({
                "t": "claim_host",
                "expected_epoch": act.expected_epoch,
                "proposed_epoch": act.proposed_epoch,
            });
            self.send_control_json(0, &claim);
            self.push_system_chat(format!(
                "Claiming host authority (rank #{}, epoch #{})...",
                act.candidate_rank, act.proposed_epoch
            ));
            return true;
        }
        false
    }

    // --- Internal Wire & Helper Methods ---

    fn send_control_json(&mut self, target_peer: u32, obj: &Value) {
        self.outgoing.push_back(OutgoingWirePacket::ControlText {
            target_peer,
            json: obj.to_string(),
        });
    }

    fn send_app_message(
        &mut self,
        target_peer: u32,
        obj: &Value,
        broadcast: bool,
        exclude_self: bool,
    ) {
        self.tx_seq = self.tx_seq.wrapping_add(1);
        let frame = encode_app_message(
            obj,
            self.room_key.as_ref(),
            self.self_peer_id,
            target_peer,
            self.tx_seq,
            broadcast,
            exclude_self,
        );
        self.outgoing.push_back(OutgoingWirePacket::AppBinary {
            target_peer: if broadcast { 0 } else { target_peer },
            frame,
        });
    }

    fn send_full_snapshot_to(&mut self, target_peer: u32) {
        let msg = json!({
            "t": "snapshot_full",
            "host_epoch": self.failover.epoch(),
            "rev": self.engine.rev,
            "project_name": self.project_name,
            "doc": self.engine.shadow.to_json(),
        });
        self.send_app_message(target_peer, &msg, false, false);
    }

    fn broadcast_full_snapshot(&mut self, note: &str) {
        if !self.is_host() {
            return;
        }
        let mut msg = json!({
            "t": "snapshot_full",
            "host_epoch": self.failover.epoch(),
            "rev": self.engine.rev,
            "project_name": self.project_name,
            "doc": self.engine.shadow.to_json(),
        });
        if !note.is_empty() {
            msg["note"] = Value::String(note.to_string());
        }
        self.send_app_message(0, &msg, true, true);
    }

    fn request_resync_from_host(&mut self, now_ms: i64) {
        if self.is_host() || !self.is_active() || self.state != ConnectionState::Connected {
            return;
        }
        if let Some(last) = self.last_resync_req_ms {
            if now_ms - last < 2000 {
                return;
            }
        }
        self.last_resync_req_ms = Some(now_ms);
        let req = json!({ "t": "resync_req" });
        self.send_app_message(self.host_peer_id, &req, false, false);
    }

    fn broadcast_room_state(&mut self) {
        if !self.is_host() {
            return;
        }
        let members: Vec<Value> = self
            .members
            .values()
            .map(|m| {
                json!({
                    "peer_id": m.peer_id,
                    "nickname": m.nickname,
                    "role": m.role.as_str(),
                    "perm_mask": m.perm_mask,
                    "is_host": m.is_host,
                    "pending": m.pending_approval,
                })
            })
            .collect();
        let locks: Vec<Value> = self
            .engine
            .line_locks
            .iter()
            .map(|(&uid, &owner)| {
                json!({
                    "uid": uid.to_string(),
                    "owner": owner,
                })
            })
            .collect();

        let msg = json!({
            "t": "room_state",
            "host_epoch": self.failover.epoch(),
            "frozen": self.engine.policy.global_frozen,
            "link_enabled": self.engine.policy.link_enabled,
            "approval_required": self.engine.policy.approval_required,
            "bulk_threshold": self.engine.policy.bulk_op_threshold,
            "members": members,
            "locks": locks,
        });
        self.send_app_message(0, &msg, true, true);
    }

    fn push_system_chat(&mut self, text: String) {
        let cm = ChatMessage {
            sender_peer_id: 0,
            sender_name: "System".to_string(),
            text,
            is_system: true,
            timestamp: chrono::Utc::now().timestamp(),
            image_id: 0,
        };
        self.push_chat_entry(cm.clone());
        self.emit_ui(CollabUiEvent::ChatReceived(cm));
    }

    fn push_chat_entry(&mut self, cm: ChatMessage) {
        self.chat_history.push(cm);
        if self.chat_history.len() > MAX_CHAT_HISTORY {
            self.chat_history.remove(0);
        }
    }

    fn record_edit_history(
        &mut self,
        rev: u64,
        author_peer_id: u32,
        before: &DocumentShadow,
        ops: &[SyncOp],
    ) {
        if ops.is_empty() {
            return;
        }
        let author_name = self
            .members
            .get(&author_peer_id)
            .map(|m| m.nickname.clone())
            .unwrap_or_else(|| format!("Peer #{}", author_peer_id));
        let now = chrono::Utc::now().timestamp();

        if ops.len() > 40 {
            self.edit_history.push(CollabEditRecord {
                rev,
                author_peer_id,
                author_name,
                line_uid: 0,
                row_index: -1,
                change_type: "Batch".to_string(),
                before_preview: String::new(),
                after_preview: format!("{} changes", ops.len()),
                timestamp: now,
            });
            if self.edit_history.len() > MAX_EDIT_HISTORY {
                self.edit_history.remove(0);
            }
            return;
        }

        let row_by_uid: HashMap<u64, i32> = self
            .engine
            .shadow
            .line_order
            .iter()
            .enumerate()
            .map(|(i, &u)| (u, i as i32))
            .collect();

        for op in ops {
            let (line_uid, change_type, before_preview, after_preview) = match op {
                SyncOp::LineInsert { uid, line, .. } => {
                    (*uid, "Insert".to_string(), String::new(), clip_str(&line.text, 80))
                }
                SyncOp::LineDelete { uid } => {
                    let prev = before
                        .lines
                        .get(uid)
                        .map(|l| clip_str(&l.text, 80))
                        .unwrap_or_default();
                    (*uid, "Delete".to_string(), prev, String::new())
                }
                SyncOp::LinePatch {
                    uid,
                    field_mask,
                    line,
                } => {
                    let mut parts = Vec::new();
                    if field_mask.intersects(FieldMask::TEXT) {
                        parts.push("Text");
                    }
                    if field_mask.intersects(FieldMask::START | FieldMask::END) {
                        parts.push("Time");
                    }
                    if field_mask.intersects(
                        FieldMask::COMMENT
                            | FieldMask::LAYER
                            | FieldMask::MARGIN
                            | FieldMask::STYLE
                            | FieldMask::ACTOR
                            | FieldMask::EFFECT,
                    ) {
                        parts.push("Meta");
                    }
                    let ct = if parts.is_empty() {
                        "Edit".to_string()
                    } else {
                        parts.join(" ")
                    };
                    let (bp, ap) = if let Some(prev) = before.lines.get(uid) {
                        if field_mask.intersects(FieldMask::TEXT) {
                            (clip_str(&prev.text, 80), clip_str(&line.text, 80))
                        } else if field_mask.intersects(FieldMask::START | FieldMask::END) {
                            (
                                format!("{}ms -> {}ms", prev.start_ms, prev.end_ms),
                                format!("{}ms -> {}ms", line.start_ms, line.end_ms),
                            )
                        } else {
                            (
                                format!("{} / {}", prev.style, prev.actor),
                                format!("{} / {}", line.style, line.actor),
                            )
                        }
                    } else {
                        (String::new(), String::new())
                    };
                    (*uid, ct, bp, ap)
                }
                SyncOp::LineOrder { order } => (
                    0,
                    "Reorder".to_string(),
                    String::new(),
                    format!("{} lines", order.len()),
                ),
                SyncOp::StylesReplace { styles_raw } => (
                    0,
                    "Styles".to_string(),
                    String::new(),
                    format!("{} styles", styles_raw.len()),
                ),
                SyncOp::InfoReplace { .. } => {
                    (0, "ScriptInfo".to_string(), String::new(), String::new())
                }
                SyncOp::ExtradataReplace { .. } => {
                    (0, "Extradata".to_string(), String::new(), String::new())
                }
            };

            let row_index = if line_uid != 0 {
                row_by_uid.get(&line_uid).copied().unwrap_or(-1)
            } else {
                -1
            };
            self.edit_history.push(CollabEditRecord {
                rev,
                author_peer_id,
                author_name: author_name.clone(),
                line_uid,
                row_index,
                change_type,
                before_preview,
                after_preview,
                timestamp: now,
            });
            if self.edit_history.len() > MAX_EDIT_HISTORY {
                self.edit_history.remove(0);
            }
        }
    }

    fn emit_ui(&self, ev: CollabUiEvent) {
        let _ = self.ui_tx.send(ev);
    }

    /// Helper checking whether a peer can modify a specific locked line.
    pub fn can_peer_modify_line(&self, peer_id: u32, line_uid: u64) -> bool {
        let Some(&owner) = self.engine.line_locks.get(&line_uid) else {
            return true;
        };
        let Some(member) = self.members.get(&peer_id) else {
            return false;
        };
        can_modify_locked_line(peer_id, member.role, member.perm_mask, owner)
    }
}

fn clip_str(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

fn jstr(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn jint(v: &Value, key: &str, default: i64) -> i64 {
    v.get(key).and_then(Value::as_i64).unwrap_or(default)
}

fn jbool(v: &Value, key: &str, default: bool) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::DialogueSnapshot;

    fn sample_doc() -> DocumentShadow {
        let mut sh = DocumentShadow::default();
        sh.info.push(("Title".to_string(), "Collab Test".to_string()));
        sh.styles_raw.push("Style: Default,Arial,48".to_string());
        sh.line_order.push(101);
        sh.lines.insert(
            101,
            DialogueSnapshot {
                uid: 101,
                start_ms: 1000,
                end_ms: 4000,
                text: "Original".to_string(),
                ..Default::default()
            },
        );
        sh
    }

    fn minimal_jpeg_bytes(width: u16, height: u16) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8]; // SOI
        // SOF0 marker: FF C0, length = 11, precision = 8, height, width, 1 component
        v.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        v.extend_from_slice(&height.to_be_bytes());
        v.extend_from_slice(&width.to_be_bytes());
        v.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
        v.extend_from_slice(&[0xFF, 0xD9]); // EOI
        v
    }

    fn pump_lan_exchange(host: &mut CollabController, peer: &mut CollabController, peer_id: u32, now_ms: i64) {
        loop {
            let p_out = peer.drain_outgoing();
            let h_out = host.drain_outgoing();
            if p_out.is_empty() && h_out.is_empty() {
                break;
            }
            for pkt in p_out {
                match pkt {
                    OutgoingWirePacket::ControlText { json, .. } => {
                        host.handle_control_text(peer_id, &json, now_ms);
                    }
                    OutgoingWirePacket::AppBinary { frame, .. } => {
                        host.handle_binary_frame(peer_id, &frame, now_ms).unwrap();
                    }
                    OutgoingWirePacket::DisconnectPeer(_) => {}
                }
            }
            for pkt in h_out {
                match pkt {
                    OutgoingWirePacket::ControlText { target_peer, json }
                        if target_peer == 0 || target_peer == peer_id =>
                    {
                        peer.handle_control_text(0, &json, now_ms);
                    }
                    OutgoingWirePacket::AppBinary { target_peer, frame }
                        if target_peer == 0 || target_peer == peer_id =>
                    {
                        peer.handle_binary_frame(0, &frame, now_ms).unwrap();
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn lan_host_and_peer_end_to_end_sync_with_single_use_invite() {
        let (mut host, _host_ui) = CollabController::new("HostAlice");
        let (mut peer, _peer_ui) = CollabController::new("GuestBob");

        let mut policy = RoomPolicy::default();
        policy.approval_required = true; // Invite must bypass approval
        host.start_lan_host("Episode 01", "192.168.1.10", 36921, policy, sample_doc());

        let (plain_code, _rec) = host
            .issue_local_invite(
                "BobTrans",
                None,
                Role::Editor,
                Role::Editor.default_perm_mask(),
                1,
            )
            .unwrap();

        peer.start_lan_peer("192.168.1.10", 36921, "GuestBob", None, Some(plain_code))
            .unwrap();
        host.on_lan_peer_connected(2);
        peer.on_transport_connected();

        pump_lan_exchange(&mut host, &mut peer, 2, 1000);

        // Peer received wrapped E2EE key, unwrapped it, and received full document snapshot!
        assert_eq!(peer.self_peer_id(), 2);
        assert_eq!(peer.room_key(), host.room_key());
        assert_eq!(
            compute_document_hash(peer.shadow()),
            compute_document_hash(host.shadow())
        );

        // Peer edits line 101 -> Host commits -> both converge
        let mut peer_next = peer.shadow().clone();
        peer_next.lines.get_mut(&101).unwrap().text = "Translated line".to_string();
        peer.submit_local_document_change("Translate", peer_next)
            .unwrap();

        pump_lan_exchange(&mut host, &mut peer, 2, 2000);

        assert_eq!(host.shadow().lines[&101].text, "Translated line");
        assert_eq!(
            compute_document_hash(peer.shadow()),
            compute_document_hash(host.shadow())
        );
    }

    #[test]
    fn lock_request_waits_for_host_and_release_reaches_both_controllers() {
        let (mut host, _host_ui) = CollabController::new("Alice");
        let (mut peer, _peer_ui) = CollabController::new("Bob");
        host.start_lan_host("Test", "127.0.0.1", 36921, RoomPolicy::default(), sample_doc());
        assert!(host.document_synced());
        peer.start_lan_peer("127.0.0.1", 36921, "Bob", host.room_key().copied(), None).unwrap();
        assert!(!peer.document_synced());
        assert!(peer.set_line_locks(&[101], true).is_err());
        host.on_lan_peer_connected(2);
        peer.on_transport_connected();
        pump_lan_exchange(&mut host, &mut peer, 2, 1000);
        assert!(peer.document_synced());

        peer.set_line_locks(&[0, 101, 101], true).unwrap();
        assert_eq!(peer.line_lock_owner(101), None);
        pump_lan_exchange(&mut host, &mut peer, 2, 1001);
        assert_eq!(host.line_lock_owner(101), Some(2));
        assert_eq!(peer.line_lock_owner(101), Some(2));
        peer.set_line_locks(&[101], false).unwrap();
        pump_lan_exchange(&mut host, &mut peer, 2, 1002);
        assert_eq!(host.line_lock_owner(101), None);
        assert_eq!(peer.line_lock_owner(101), None);

        host.set_line_locks(&[101], true).unwrap();
        pump_lan_exchange(&mut host, &mut peer, 2, 1003);
        assert_eq!(peer.line_lock_owner(101), Some(1));
        assert!(peer.set_line_locks(&[101], false).is_err());
        host.set_line_locks(&[101], false).unwrap();
        host.set_member_role_and_perms(2, Role::Viewer, PERM_NONE);
        pump_lan_exchange(&mut host, &mut peer, 2, 1004);
        assert_eq!(peer.line_lock_owner(101), None);
        assert!(peer.set_line_locks(&[101], true).is_err());
        host.set_line_locks(&[101], true).unwrap();
        host.leave("");
        assert!(!host.document_synced());
        assert!(host.drain_outgoing().is_empty());
        assert_eq!(host.line_lock_owner(101), None);
    }

    #[test]
    fn presence_throttling_120ms_and_dedup() {
        let (mut host, _ui) = CollabController::new("Host");
        host.start_lan_host("Proj", "127.0.0.1", 36921, RoomPolicy::default(), sample_doc());
        host.drain_outgoing();

        // First presence update sends immediately
        assert!(host.update_local_presence(1000, 101, 1500));
        // Duplicate values suppressed even after 120ms
        assert!(!host.update_local_presence(1500, 101, 1500));
        // Different values within 120ms throttled
        assert!(!host.update_local_presence(1050, 101, 2000));
        // Different values at +120ms allowed
        assert!(host.update_local_presence(1120, 101, 2000));
    }

    #[test]
    fn chat_sanitization_4000b_and_200_history_cap() {
        let raw = "Hello\r\n\tWorld\x00\x07\x1B\x7F!";
        assert_eq!(sanitize_plain_chat_text(raw, 4000), "Hello\n\tWorld!");

        // Multi-byte UTF-8 truncation never splits a character
        let cjk = "你".repeat(2000); // 6000 bytes
        let truncated = sanitize_plain_chat_text(&cjk, MAX_CHAT_BYTES);
        assert!(truncated.len() <= MAX_CHAT_BYTES);
        assert_eq!(truncated.len() % 3, 0);

        let (mut host, _ui) = CollabController::new("Host");
        host.start_lan_host("Proj", "127.0.0.1", 36921, RoomPolicy::default(), sample_doc());
        for i in 0..220 {
            host.send_chat(&format!("msg {}", i));
        }
        assert_eq!(host.chat_history().len(), MAX_CHAT_HISTORY);
        assert_eq!(host.chat_history().last().unwrap().text, "msg 219");
    }

    #[test]
    fn ram_only_image_ring_20_cap_and_450kb_limit() {
        let (mut host, _ui) = CollabController::new("Host");
        host.start_lan_host("Proj", "127.0.0.1", 36921, RoomPolicy::default(), sample_doc());

        // Reject invalid non-JPEG bytes
        assert!(host.send_chat_image_jpeg(b"not a jpeg".to_vec(), 10, 10).is_err());

        // Reject oversized > 450 KiB payload
        let mut huge = minimal_jpeg_bytes(640, 360);
        huge.resize(MAX_SHARED_IMAGE_BYTES + 1, 0);
        assert!(host.send_chat_image_jpeg(huge, 640, 360).is_err());

        // Push 25 valid JPEGs -> ring caps strictly at 20 images
        let valid = minimal_jpeg_bytes(320, 240);
        for _ in 0..25 {
            let rec = host.send_chat_image_jpeg(valid.clone(), 0, 0).unwrap();
            assert_eq!(rec.width, 320);
            assert_eq!(rec.height, 240);
        }
        assert_eq!(host.shared_images().len(), MAX_SHARED_IMAGES);
        assert_eq!(host.shared_images().front().unwrap().id, 6);
        assert_eq!(host.shared_images().back().unwrap().id, 25);
    }
}
