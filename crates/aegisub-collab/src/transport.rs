//! Cross-platform async networking transports for Aegisub real-time collaboration:
//! - [`RelayClient`]: WSS / WS client via `tokio-tungstenite` (rustls, zero OpenSSL)
//! - [`LanHostServer`]: Embedded WebSocket server on TCP port 36921 (max 64 peers)
//! - [`LanDiscovery`]: UDP port 36922 (`AEGISUB_SYNC_LAN_V1`) room announcer & listener
//! - Relay HTTP Invite API (`create_invite` POST, `revoke_invite` DELETE) via `reqwest`
//!
//! Matches upstream `samgum/Aegisub` (`libaegisub/collab/transport.h`, `transport_beast.cpp`, `transport_wss.cpp`).

use crate::permissions::Role;
use crate::protocol::{relay_http_origin, url_encode};
use futures_util::{SinkExt, StreamExt};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket as StdUdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, USER_AGENT};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_async_with_config, connect_async_with_config};
use tracing::{debug, warn};

/// Default TCP port for LAN / direct WebSocket host server.
pub const DEFAULT_LAN_PORT: u16 = 36921;

/// Default UDP port for LAN broadcast room discovery.
pub const DEFAULT_DISCOVERY_PORT: u16 = 36922;

/// Magic identifier carried in UDP LAN discovery JSON beacons.
pub const LAN_DISCOVERY_MAGIC: &str = "AEGISUB_SYNC_LAN_V1";

/// Maximum WebSocket message & frame size: 16 MiB.
pub const MAX_WS_MESSAGE_SIZE: usize = 16 * 1024 * 1024;

/// Maximum queued outbound WebSocket messages before backpressure disconnect.
pub const MAX_OUTBOUND_QUEUE: usize = 1024;

/// Maximum concurrent connected/pending peers allowed by [`LanHostServer`].
pub const MAX_LAN_PEERS: usize = 64;

/// WebSocket keepalive Ping interval for relay & direct connections.
pub const KEEPALIVE_PING_INTERVAL: Duration = Duration::from_secs(20);

/// HTTP/WebSocket User-Agent header sent to relay servers.
pub const COLLAB_USER_AGENT: &str = "Aegisub-Collab/1";

/// Transport-level errors.
#[derive(Debug, Error)]
pub enum TransportError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("WebSocket error: {0}")]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("HTTP status {status}: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("outbound send queue overflow (cap {MAX_OUTBOUND_QUEUE})")]
    QueueOverflow,
    #[error("transport channel closed")]
    Closed,
}

/// Outbound WebSocket message payload.
#[derive(Debug, Clone)]
pub enum OutboundMessage {
    Text(String),
    Binary(Vec<u8>),
}

/// Inbound transport lifecycle and message events.
#[derive(Debug, Clone)]
pub enum TransportEvent {
    Connected,
    Disconnected(String),
    /// Server mode only: fired when a LAN peer completes WebSocket handshake.
    PeerConnected(u32),
    /// Server mode only: fired when a LAN peer disconnects.
    PeerDisconnected(u32),
    /// `peer_id == 0` in client mode; server-assigned authoritative `peer_id >= 2` in LAN host mode.
    Text { peer_id: u32, text: String },
    /// `peer_id == 0` in client mode; server-assigned authoritative `peer_id >= 2` in LAN host mode.
    Binary { peer_id: u32, data: Vec<u8> },
    Error(String),
}

fn collab_ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_WS_MESSAGE_SIZE);
    cfg.max_frame_size = Some(MAX_WS_MESSAGE_SIZE);
    cfg
}

/// Async WSS / WS client for public relays, self-hosted relays, and LAN peer connections.
pub struct RelayClient {
    outbound_tx: mpsc::Sender<OutboundMessage>,
    shutdown_tx: watch::Sender<bool>,
    connected: Arc<AtomicBool>,
    task_handle: Option<JoinHandle<()>>,
}

impl RelayClient {
    /// Connects to a `wss://` or `ws://` URL with `User-Agent: Aegisub-Collab/1`,
    /// optional `Authorization: Bearer <token>`, 16 MiB message limit, 1024 outbound queue cap,
    /// and 20s keepalive Ping interval.
    pub async fn connect(
        url: &str,
        bearer_token: Option<&str>,
    ) -> Result<(Self, mpsc::UnboundedReceiver<TransportEvent>), TransportError> {
        let mut req = url
            .into_client_request()
            .map_err(|e| TransportError::InvalidUrl(e.to_string()))?;

        req.headers_mut()
            .insert(USER_AGENT, HeaderValue::from_static(COLLAB_USER_AGENT));

        if let Some(tok) = bearer_token {
            if !tok.is_empty() {
                let header_val = format!("Bearer {}", tok);
                let hv = HeaderValue::from_str(&header_val)
                    .map_err(|e| TransportError::InvalidUrl(e.to_string()))?;
                req.headers_mut().insert(AUTHORIZATION, hv);
            }
        }

        let (ws_stream, _response) =
            connect_async_with_config(req, Some(collab_ws_config()), false).await?;

        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<OutboundMessage>(MAX_OUTBOUND_QUEUE);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let connected = Arc::new(AtomicBool::new(true));
        let connected_task = Arc::clone(&connected);

        let _ = event_tx.send(TransportEvent::Connected);

        let task_handle = tokio::spawn(async move {
            let (mut ws_sink, mut ws_read) = ws_stream.split();
            let mut ping_interval = tokio::time::interval(KEEPALIVE_PING_INTERVAL);
            ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Consume the immediate first tick so first ping happens after 20s
            ping_interval.tick().await;

            let disconnect_reason: String = loop {
                tokio::select! {
                    res = shutdown_rx.changed() => {
                        let should_stop = res.is_err() || *shutdown_rx.borrow();
                        if should_stop {
                            let _ = ws_sink.close().await;
                            break "client closed".to_string();
                        }
                    }
                    _ = ping_interval.tick() => {
                        if let Err(e) = ws_sink.send(Message::Ping(Vec::new())).await {
                            break format!("keepalive ping failed: {}", e);
                        }
                    }
                    maybe_out = outbound_rx.recv() => {
                        match maybe_out {
                            Some(OutboundMessage::Text(text)) => {
                                if let Err(e) = ws_sink.send(Message::Text(text)).await {
                                    break format!("send text failed: {}", e);
                                }
                            }
                            Some(OutboundMessage::Binary(data)) => {
                                if let Err(e) = ws_sink.send(Message::Binary(data)).await {
                                    break format!("send binary failed: {}", e);
                                }
                            }
                            None => {
                                let _ = ws_sink.close().await;
                                break "outbound channel closed".to_string();
                            }
                        }
                    }
                    maybe_in = ws_read.next() => {
                        match maybe_in {
                            Some(Ok(Message::Text(text))) => {
                                let _ = event_tx.send(TransportEvent::Text { peer_id: 0, text });
                            }
                            Some(Ok(Message::Binary(data))) => {
                                let _ = event_tx.send(TransportEvent::Binary { peer_id: 0, data });
                            }
                            Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) | Some(Ok(Message::Frame(_))) => {}
                            Some(Ok(Message::Close(frame))) => {
                                let reason = frame
                                    .map(|f| f.reason.to_string())
                                    .filter(|r| !r.is_empty())
                                    .unwrap_or_else(|| "remote closed".to_string());
                                break reason;
                            }
                            Some(Err(e)) => {
                                let msg = e.to_string();
                                let _ = event_tx.send(TransportEvent::Error(msg.clone()));
                                break msg;
                            }
                            None => {
                                break "connection closed".to_string();
                            }
                        }
                    }
                }
            };

            connected_task.store(false, Ordering::SeqCst);
            let _ = event_tx.send(TransportEvent::Disconnected(disconnect_reason));
        });

        Ok((
            Self {
                outbound_tx,
                shutdown_tx,
                connected,
                task_handle: Some(task_handle),
            },
            event_rx,
        ))
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// Enqueues a UTF-8 text control frame (non-blocking, bounded to 1024 entries).
    pub fn send_text(&self, text: String) -> Result<(), TransportError> {
        self.enqueue(OutboundMessage::Text(text))
    }

    /// Enqueues a binary E2EE frame (non-blocking, bounded to 1024 entries).
    pub fn send_binary(&self, data: Vec<u8>) -> Result<(), TransportError> {
        self.enqueue(OutboundMessage::Binary(data))
    }

    fn enqueue(&self, msg: OutboundMessage) -> Result<(), TransportError> {
        match self.outbound_tx.try_send(msg) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                let _ = self.shutdown_tx.send(true);
                Err(TransportError::QueueOverflow)
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Err(TransportError::Closed),
        }
    }

    /// Gracefully closes the WebSocket connection.
    pub fn close(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for RelayClient {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(handle) = self.task_handle.take() {
            handle.abort();
        }
    }
}

struct PeerHandle {
    tx: mpsc::Sender<OutboundMessage>,
    shutdown_tx: watch::Sender<bool>,
}

/// Embedded async WebSocket server for Direct / LAN Host mode.
///
/// Enforces max 64 concurrent peers, 16 MiB message limit, 1024 outbound queue cap per peer,
/// 20s keepalive pings, and authoritative server-assigned `lan_peer_id` tagging on all inbound frames.
pub struct LanHostServer {
    bound_port: u16,
    peers: Arc<RwLock<HashMap<u32, PeerHandle>>>,
    shutdown_tx: watch::Sender<bool>,
    running: Arc<AtomicBool>,
    accept_handle: Option<JoinHandle<()>>,
}

impl LanHostServer {
    /// Binds a TCP WebSocket listener (use `bind_addr = "0.0.0.0"` and `port = 36921`, or `port = 0` for ephemeral).
    pub async fn bind(
        bind_addr: &str,
        port: u16,
    ) -> Result<(Self, mpsc::UnboundedReceiver<TransportEvent>), TransportError> {
        let addr_str = if bind_addr.is_empty() {
            format!("0.0.0.0:{}", port)
        } else {
            format!("{}:{}", bind_addr, port)
        };
        let listener = TcpListener::bind(&addr_str).await?;
        let bound_port = listener.local_addr()?.port();

        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let peers: Arc<RwLock<HashMap<u32, PeerHandle>>> = Arc::new(RwLock::new(HashMap::new()));
        let active_slots = Arc::new(AtomicUsize::new(0));
        let next_peer_id = Arc::new(AtomicU32::new(2)); // 1 is reserved for Host
        let running = Arc::new(AtomicBool::new(true));

        let peers_accept = Arc::clone(&peers);
        let active_accept = Arc::clone(&active_slots);
        let next_id_accept = Arc::clone(&next_peer_id);
        let running_accept = Arc::clone(&running);
        let server_shutdown_tx = shutdown_tx.clone();

        let _ = event_tx.send(TransportEvent::Connected);

        let accept_handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    res = shutdown_rx.changed() => {
                        if res.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accept_res = listener.accept() => {
                        let (tcp_stream, remote_addr) = match accept_res {
                            Ok(pair) => pair,
                            Err(e) => {
                                warn!("LAN accept error: {}", e);
                                continue;
                            }
                        };

                        // Enforce MAX_LAN_PEERS = 64 atomically across pending + connected sessions
                        let prev = active_accept.fetch_add(1, Ordering::SeqCst);
                        if prev >= MAX_LAN_PEERS {
                            active_accept.fetch_sub(1, Ordering::SeqCst);
                            debug!("Rejecting LAN connection from {}: peer cap ({}) reached", remote_addr, MAX_LAN_PEERS);
                            drop(tcp_stream);
                            continue;
                        }

                        let peer_id = next_id_accept.fetch_add(1, Ordering::SeqCst);
                        let peers_conn = Arc::clone(&peers_accept);
                        let active_conn = Arc::clone(&active_accept);
                        let event_tx_conn = event_tx.clone();
                        let mut server_stop_rx = server_shutdown_tx.subscribe();

                        tokio::spawn(async move {
                            let ws_stream = match accept_async_with_config(tcp_stream, Some(collab_ws_config())).await {
                                Ok(ws) => ws,
                                Err(e) => {
                                    debug!("LAN WS handshake failed for peer #{}: {}", peer_id, e);
                                    active_conn.fetch_sub(1, Ordering::SeqCst);
                                    return;
                                }
                            };

                            let (out_tx, mut out_rx) = mpsc::channel::<OutboundMessage>(MAX_OUTBOUND_QUEUE);
                            let (peer_stop_tx, mut peer_stop_rx) = watch::channel(false);

                            {
                                let mut map = peers_conn.write();
                                if *server_stop_rx.borrow() {
                                    active_conn.fetch_sub(1, Ordering::SeqCst);
                                    return;
                                }
                                map.insert(peer_id, PeerHandle { tx: out_tx, shutdown_tx: peer_stop_tx });
                            }

                            let _ = event_tx_conn.send(TransportEvent::PeerConnected(peer_id));

                            let (mut ws_sink, mut ws_read) = ws_stream.split();
                            let mut ping_interval = tokio::time::interval(KEEPALIVE_PING_INTERVAL);
                            ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                            ping_interval.tick().await;

                            loop {
                                tokio::select! {
                                    res = server_stop_rx.changed() => {
                                        let should_stop = res.is_err() || *server_stop_rx.borrow();
                                        if should_stop {
                                            let _ = ws_sink.close().await;
                                            break;
                                        }
                                    }
                                    res = peer_stop_rx.changed() => {
                                        let should_stop = res.is_err() || *peer_stop_rx.borrow();
                                        if should_stop {
                                            let _ = ws_sink.close().await;
                                            break;
                                        }
                                    }
                                    _ = ping_interval.tick() => {
                                        if ws_sink.send(Message::Ping(Vec::new())).await.is_err() {
                                            break;
                                        }
                                    }
                                    maybe_out = out_rx.recv() => {
                                        match maybe_out {
                                            Some(OutboundMessage::Text(text)) => {
                                                if ws_sink.send(Message::Text(text)).await.is_err() {
                                                    break;
                                                }
                                            }
                                            Some(OutboundMessage::Binary(data)) => {
                                                if ws_sink.send(Message::Binary(data)).await.is_err() {
                                                    break;
                                                }
                                            }
                                            None => break,
                                        }
                                    }
                                    maybe_in = ws_read.next() => {
                                        match maybe_in {
                                            Some(Ok(Message::Text(text))) => {
                                                // Authoritatively tagged with server-assigned peer_id
                                                let _ = event_tx_conn.send(TransportEvent::Text { peer_id, text });
                                            }
                                            Some(Ok(Message::Binary(data))) => {
                                                // Authoritatively tagged with server-assigned peer_id
                                                let _ = event_tx_conn.send(TransportEvent::Binary { peer_id, data });
                                            }
                                            Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) | Some(Ok(Message::Frame(_))) => {}
                                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                                        }
                                    }
                                }
                            }

                            let existed = peers_conn.write().remove(&peer_id).is_some();
                            active_conn.fetch_sub(1, Ordering::SeqCst);
                            if existed {
                                let _ = event_tx_conn.send(TransportEvent::PeerDisconnected(peer_id));
                            }
                        });
                    }
                }
            }

            // Close all connected peer handles on shutdown
            let mut map = peers_accept.write();
            for handle in map.values() {
                let _ = handle.shutdown_tx.send(true);
            }
            map.clear();
            running_accept.store(false, Ordering::SeqCst);
        });

        Ok((
            Self {
                bound_port,
                peers,
                shutdown_tx,
                running,
                accept_handle: Some(accept_handle),
            },
            event_rx,
        ))
    }

    pub fn bound_port(&self) -> u16 {
        self.bound_port
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn peer_count(&self) -> usize {
        self.peers.read().len()
    }

    /// Sends a text control message to `target_peer_id`, or broadcasts to all peers if `target_peer_id == 0`.
    pub fn send_text(&self, target_peer_id: u32, text: String) {
        self.dispatch(target_peer_id, OutboundMessage::Text(text));
    }

    /// Sends a binary E2EE frame to `target_peer_id`, or broadcasts to all peers if `target_peer_id == 0`.
    pub fn send_binary(&self, target_peer_id: u32, data: Vec<u8>) {
        self.dispatch(target_peer_id, OutboundMessage::Binary(data));
    }

    fn dispatch(&self, target_peer_id: u32, msg: OutboundMessage) {
        let map = self.peers.read();
        if target_peer_id != 0 {
            if let Some(handle) = map.get(&target_peer_id) {
                if matches!(handle.tx.try_send(msg), Err(mpsc::error::TrySendError::Full(_))) {
                    let _ = handle.shutdown_tx.send(true);
                }
            }
        } else {
            for handle in map.values() {
                if matches!(
                    handle.tx.try_send(msg.clone()),
                    Err(mpsc::error::TrySendError::Full(_))
                ) {
                    let _ = handle.shutdown_tx.send(true);
                }
            }
        }
    }

    /// Forcefully disconnects a specific LAN peer.
    pub fn disconnect_peer(&self, peer_id: u32) {
        if let Some(handle) = self.peers.read().get(&peer_id) {
            let _ = handle.shutdown_tx.send(true);
        }
    }

    /// Stops accepting connections and closes all active LAN peers.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for LanHostServer {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(handle) = self.accept_handle.take() {
            handle.abort();
        }
    }
}

/// Builds a wire-compatible `lan_hello` handshake JSON message sent by LAN peers.
pub fn build_lan_hello(nickname: &str, invite_code_hash: Option<&str>) -> Value {
    let mut obj = json!({
        "t": "lan_hello",
        "nickname": nickname,
    });
    if let Some(hash) = invite_code_hash {
        if !hash.is_empty() {
            obj["invite_code_hash"] = Value::String(hash.to_string());
        }
    }
    obj
}

/// Builds a wire-compatible `lan_welcome` handshake response sent by LAN host.
pub fn build_lan_welcome(
    peer_id: u32,
    host_peer_id: u32,
    room_code: &str,
    role: Role,
    perm_mask: u32,
    wrapped_room_key: Option<&str>,
    lan_session_key_b64u: Option<&str>,
) -> Value {
    let mut obj = json!({
        "t": "lan_welcome",
        "peer_id": peer_id,
        "host_peer_id": host_peer_id,
        "room_code": room_code,
        "assigned_role": role.as_str(),
        "assigned_perm_mask": perm_mask,
    });
    if let Some(wrapped) = wrapped_room_key {
        if !wrapped.is_empty() {
            obj["wrapped_room_key"] = Value::String(wrapped.to_string());
        }
    } else if let Some(lan_key) = lan_session_key_b64u {
        if !lan_key.is_empty() {
            obj["lan_session_key"] = Value::String(lan_key.to_string());
        }
    }
    obj
}

/// Builds a wire-compatible `lan_key` message sent to an approved waiting-room LAN peer.
pub fn build_lan_key(lan_session_key_b64u: &str) -> Value {
    json!({
        "t": "lan_key",
        "lan_session_key": lan_session_key_b64u,
    })
}

/// Wire JSON format for UDP LAN discovery beacons (`AEGISUB_SYNC_LAN_V1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanDiscoveryPacket {
    pub magic: String,
    pub port: u16,
    pub room: String,
    pub host: String,
    pub peers: u32,
    pub max_peers: u32,
    pub enc: bool,
}

impl LanDiscoveryPacket {
    pub fn new(
        ws_port: u16,
        room_name: impl Into<String>,
        host_name: impl Into<String>,
        peers: u32,
        max_peers: u32,
        encrypted: bool,
    ) -> Self {
        Self {
            magic: LAN_DISCOVERY_MAGIC.to_string(),
            port: ws_port,
            room: room_name.into(),
            host: host_name.into(),
            peers,
            max_peers,
            enc: encrypted,
        }
    }
}

/// A collaboration room discovered on the local subnet via UDP broadcast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredLanRoom {
    pub ip: String,
    pub port: u16,
    pub room_name: String,
    pub host_name: String,
    pub peer_count: u32,
    pub max_peers: u32,
    pub encrypted: bool,
    pub last_seen_ms: i64,
}

/// Parses a raw UDP payload into a [`DiscoveredLanRoom`] if `magic == "AEGISUB_SYNC_LAN_V1"`.
pub fn parse_lan_discovery_packet(
    payload: &[u8],
    sender_ip: IpAddr,
    now_ms: i64,
) -> Option<DiscoveredLanRoom> {
    let pkt: LanDiscoveryPacket = serde_json::from_slice(payload).ok()?;
    if pkt.magic != LAN_DISCOVERY_MAGIC {
        return None;
    }
    Some(DiscoveredLanRoom {
        ip: sender_ip.to_string(),
        port: pkt.port,
        room_name: pkt.room,
        host_name: pkt.host,
        peer_count: pkt.peers,
        max_peers: pkt.max_peers,
        encrypted: pkt.enc,
        last_seen_ms: now_ms,
    })
}

/// UDP broadcast LAN room discovery service (default port 36922).
pub struct LanDiscovery {
    shutdown_tx: Option<watch::Sender<bool>>,
    task_handle: Option<JoinHandle<()>>,
}

impl Default for LanDiscovery {
    fn default() -> Self {
        Self::new()
    }
}

impl LanDiscovery {
    pub fn new() -> Self {
        Self {
            shutdown_tx: None,
            task_handle: None,
        }
    }

    /// Starts broadcasting an `AEGISUB_SYNC_LAN_V1` JSON beacon every 2 seconds.
    pub async fn start_announcing(
        &mut self,
        ws_port: u16,
        room_name: String,
        host_name: String,
        peer_count_fn: Arc<dyn Fn() -> u32 + Send + Sync>,
        max_peers: u32,
        encrypted: bool,
        discovery_port: u16,
    ) -> Result<(), TransportError> {
        self.stop();
        let sock = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await?;
        sock.set_broadcast(true)?;
        let broadcast_target = SocketAddr::from((Ipv4Addr::BROADCAST, discovery_port));

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    res = shutdown_rx.changed() => {
                        if res.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        let pkt = LanDiscoveryPacket::new(
                            ws_port,
                            room_name.clone(),
                            host_name.clone(),
                            peer_count_fn(),
                            max_peers,
                            encrypted,
                        );
                        if let Ok(bytes) = serde_json::to_vec(&pkt) {
                            let _ = sock.send_to(&bytes, broadcast_target).await;
                        }
                    }
                }
            }
        });

        self.shutdown_tx = Some(shutdown_tx);
        self.task_handle = Some(handle);
        Ok(())
    }

    /// Starts listening for UDP `AEGISUB_SYNC_LAN_V1` room beacons on `discovery_port`.
    pub async fn start_listening(
        &mut self,
        discovery_port: u16,
    ) -> Result<mpsc::UnboundedReceiver<DiscoveredLanRoom>, TransportError> {
        self.stop();
        let sock = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, discovery_port))).await?;
        let (found_tx, found_rx) = mpsc::unbounded_channel();
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let handle = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            loop {
                tokio::select! {
                    res = shutdown_rx.changed() => {
                        if res.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    recv_res = sock.recv_from(&mut buf) => {
                        if let Ok((n, sender)) = recv_res {
                            let now_ms = chrono::Utc::now().timestamp_millis();
                            if let Some(room) = parse_lan_discovery_packet(&buf[..n], sender.ip(), now_ms) {
                                let _ = found_tx.send(room);
                            }
                        }
                    }
                }
            }
        });

        self.shutdown_tx = Some(shutdown_tx);
        self.task_handle = Some(handle);
        Ok(found_rx)
    }

    /// Stops any active LAN announcing or listening task.
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(handle) = self.task_handle.take() {
            handle.abort();
        }
    }
}

impl Drop for LanDiscovery {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Returns local non-loopback IPv4 addresses (portable across Windows, macOS, Linux, and Android).
pub fn get_local_lan_ips() -> Vec<String> {
    let mut ips = Vec::new();
    // Portable route probe: no packets are actually transmitted for UDP connect()
    if let Ok(sock) = StdUdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(SocketAddr::V4(v4)) = sock.local_addr() {
                let ip = *v4.ip();
                if !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() {
                    ips.push(ip.to_string());
                }
            }
        }
    }
    if ips.is_empty() {
        ips.push("127.0.0.1".to_string());
    }
    ips
}

/// JSON request payload for `POST /api/v1/rooms/:room_code/invites`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateInviteRequest {
    pub code_hash: String,
    pub code_hint: String,
    pub label: String,
    pub role: String,
    pub perm_mask: u32,
    pub wrapped_room_key: String,
    pub max_uses: i32,
    pub expires_minutes: i32,
}

/// Parsed response from `POST /api/v1/rooms/:room_code/invites`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateInviteResponse {
    pub invite_id: Option<i64>,
    pub status: u16,
    pub raw_body: String,
}

fn build_http_client() -> Result<reqwest::Client, TransportError> {
    reqwest::Client::builder()
        .user_agent(COLLAB_USER_AGENT)
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(TransportError::Http)
}

/// Issues a single-use invite on a relay server via `POST {origin}/api/v1/rooms/{room_code}/invites`.
pub async fn create_invite(
    relay_url: &str,
    bearer_token: Option<&str>,
    room_code: &str,
    req: &CreateInviteRequest,
) -> Result<CreateInviteResponse, TransportError> {
    let origin = relay_http_origin(relay_url)
        .ok_or_else(|| TransportError::InvalidUrl(relay_url.to_string()))?;
    let url = format!("{}/api/v1/rooms/{}/invites", origin, url_encode(room_code));

    let client = build_http_client()?;
    let mut builder = client.post(&url).json(req);
    if let Some(tok) = bearer_token {
        if !tok.is_empty() {
            builder = builder.bearer_auth(tok);
        }
    }

    let resp = builder.send().await?;
    let status = resp.status().as_u16();
    let raw_body = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(TransportError::HttpStatus {
            status,
            body: raw_body,
        });
    }

    let invite_id = serde_json::from_str::<Value>(&raw_body)
        .ok()
        .and_then(|v| v.get("invite")?.get("id")?.as_i64());

    Ok(CreateInviteResponse {
        invite_id,
        status,
        raw_body,
    })
}

/// Revokes an issued invite on a relay server via `DELETE {origin}/api/v1/invites/{invite_id}`.
pub async fn revoke_invite(
    relay_url: &str,
    bearer_token: Option<&str>,
    invite_id: i64,
) -> Result<u16, TransportError> {
    let origin = relay_http_origin(relay_url)
        .ok_or_else(|| TransportError::InvalidUrl(relay_url.to_string()))?;
    let url = format!("{}/api/v1/invites/{}", origin, invite_id);

    let client = build_http_client()?;
    let mut builder = client.delete(&url);
    if let Some(tok) = bearer_token {
        if !tok.is_empty() {
            builder = builder.bearer_auth(tok);
        }
    }

    let resp = builder.send().await?;
    let status = resp.status().as_u16();
    let raw_body = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(TransportError::HttpStatus {
            status,
            body: raw_body,
        });
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{generate_room_key, base64url_encode};
    use crate::protocol::{decode_app_message, encode_app_message, NonceReplayFilter};

    #[test]
    fn lan_discovery_packet_roundtrip() {
        let pkt = LanDiscoveryPacket::new(36921, "Episode 01", "HostAlex", 3, 16, true);
        let bytes = serde_json::to_vec(&pkt).unwrap();
        let parsed = parse_lan_discovery_packet(
            &bytes,
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
            123_456,
        )
        .expect("valid beacon");

        assert_eq!(parsed.ip, "192.168.1.50");
        assert_eq!(parsed.port, 36921);
        assert_eq!(parsed.room_name, "Episode 01");
        assert_eq!(parsed.host_name, "HostAlex");
        assert_eq!(parsed.peer_count, 3);
        assert_eq!(parsed.max_peers, 16);
        assert!(parsed.encrypted);
        assert_eq!(parsed.last_seen_ms, 123_456);

        // Wrong magic must be rejected
        let bad = br#"{"magic":"OTHER","port":36921,"room":"x","host":"y","peers":1,"max_peers":16,"enc":true}"#;
        assert!(parse_lan_discovery_packet(bad, IpAddr::V4(Ipv4Addr::LOCALHOST), 0).is_none());
    }

    #[test]
    fn lan_handshake_json_builders() {
        let hello = build_lan_hello("Alex_01", Some("deadbeef"));
        assert_eq!(hello["t"], "lan_hello");
        assert_eq!(hello["nickname"], "Alex_01");
        assert_eq!(hello["invite_code_hash"], "deadbeef");

        let key_b64 = base64url_encode(&[0x55u8; 32]);
        let welcome = build_lan_welcome(
            2,
            1,
            "LAN:36921",
            Role::Editor,
            Role::Editor.default_perm_mask(),
            None,
            Some(&key_b64),
        );
        assert_eq!(welcome["t"], "lan_welcome");
        assert_eq!(welcome["peer_id"], 2);
        assert_eq!(welcome["assigned_role"], "editor");
        assert_eq!(welcome["lan_session_key"], key_b64);

        let key_msg = build_lan_key(&key_b64);
        assert_eq!(key_msg["t"], "lan_key");
        assert_eq!(key_msg["lan_session_key"], key_b64);
    }

    #[tokio::test]
    async fn lan_host_and_ws_client_e2ee_loopback() {
        let (server, mut server_rx) = LanHostServer::bind("127.0.0.1", 0).await.unwrap();
        let port = server.bound_port();
        assert_ne!(port, 0);

        let url = format!("ws://127.0.0.1:{}/", port);
        let (client, mut client_rx) = RelayClient::connect(&url, None).await.unwrap();

        // Wait for server Connected + PeerConnected(2)
        let mut connected_peer = 0u32;
        for _ in 0..4 {
            match tokio::time::timeout(Duration::from_secs(2), server_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                TransportEvent::PeerConnected(pid) => {
                    connected_peer = pid;
                    break;
                }
                TransportEvent::Connected => continue,
                other => panic!("unexpected server event: {:?}", other),
            }
        }
        assert_eq!(connected_peer, 2);

        // Client sends lan_hello text and spoofed-header E2EE binary frame
        let hello = build_lan_hello("Tester", None);
        client.send_text(hello.to_string()).unwrap();

        let room_key = generate_room_key();
        let app_msg = json!({"t": "chat", "text": "hello over loopback"});
        // Peer intentionally puts wrong from_peer_id=999 in header; server must tag it as 2!
        let frame = encode_app_message(&app_msg, Some(&room_key), 999, 1, 1, false, false);
        client.send_binary(frame).unwrap();

        let mut got_text = false;
        let mut got_binary = false;
        let mut filter = NonceReplayFilter::new();

        for _ in 0..4 {
            if got_text && got_binary {
                break;
            }
            match tokio::time::timeout(Duration::from_secs(2), server_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                TransportEvent::Text { peer_id, text } => {
                    assert_eq!(peer_id, 2);
                    let v: Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(v["t"], "lan_hello");
                    got_text = true;
                }
                TransportEvent::Binary { peer_id, data } => {
                    assert_eq!(peer_id, 2);
                    let dec =
                        decode_app_message(&data, Some(&room_key), Some(&mut filter), Some(peer_id))
                            .unwrap();
                    assert_eq!(dec.sender_peer_id, 2);
                    assert_eq!(dec.message["text"], "hello over loopback");
                    got_binary = true;
                }
                _ => {}
            }
        }
        assert!(got_text && got_binary);

        // Server sends lan_welcome back to peer 2
        let welcome = build_lan_welcome(2, 1, "LAN:0", Role::Editor, 0x1BF, None, None);
        server.send_text(2, welcome.to_string());

        let mut got_welcome = false;
        for _ in 0..4 {
            match tokio::time::timeout(Duration::from_secs(2), client_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                TransportEvent::Connected => continue,
                TransportEvent::Text { peer_id, text } => {
                    assert_eq!(peer_id, 0);
                    let v: Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(v["t"], "lan_welcome");
                    assert_eq!(v["peer_id"], 2);
                    got_welcome = true;
                    break;
                }
                other => panic!("unexpected client event: {:?}", other),
            }
        }
        assert!(got_welcome);

        client.close();
        server.shutdown();
    }
}
