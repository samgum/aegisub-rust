//! Unified non-blocking Tokio async worker layer for `aegisub-app`.
//!
//! All network and heavy background tasks (AI Grammar Analysis, AI Settings Fetch Models /
//! Test Connection, AI Batch Translate, AI Batch Review, AI Audio Timing, GitHub Releases
//! Update Check, and Real-Time Collaboration WebSocket/LAN Transports) run off the GUI thread
//! and stream results back into `AegisubApp::update` via [`AsyncJobResult`] without ever
//! blocking frame rendering.

use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use aegisub_ai::{
    AiClient, AlignedLine, AnalysisConfig, ChunkSpan, GrammarAnalysisService, ReviewConfig,
    ReviewItem, ReviewService, ReviewSuggestion, TimingConfig, TimingService, TranslateConfig,
    TranslateItem, TranslateReport, TranslateService,
};
use aegisub_audio::{extract_mono_16k_wav, plan_silence_aware_chunks, AudioProvider};
use aegisub_collab::{
    CollabUiEvent, LanHostServer, OutgoingWirePacket, RelayClient, TransportEvent,
};
use aegisub_core::update_checker::{parse_release, Release};
use tokio::sync::{mpsc as tokio_mpsc, watch};

/// Official SGMY Fork GitHub Releases API endpoint for update checks.
pub const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/samgum/Aegisub/releases/latest";

/// Unified asynchronous task completion & event message sent from Tokio workers to the UI thread.
#[derive(Debug)]
pub enum AsyncJobResult {
    AiAnalysis(Result<String, String>),
    AiTranslate(Result<TranslateReport, String>),
    AiReview(Result<Vec<ReviewSuggestion>, String>),
    AiTiming(Result<Vec<AlignedLine>, String>),
    AiModels(Result<Vec<String>, String>),
    AiTestConnection(Result<String, String>),
    UpdateCheck(Result<Option<Release>, String>),
    CollabEvent(CollabUiEvent),
}

fn send_and_repaint(
    tx: &mpsc::Sender<AsyncJobResult>,
    repaint: &Option<egui::Context>,
    msg: AsyncJobResult,
) {
    let _ = tx.send(msg);
    if let Some(ref ctx) = repaint {
        ctx.request_repaint();
    }
}

/// Spawn a non-blocking task to fetch available model IDs from an OpenAI-compatible endpoint.
pub fn spawn_fetch_models(
    rt: &tokio::runtime::Runtime,
    tx: mpsc::Sender<AsyncJobResult>,
    repaint: Option<egui::Context>,
    base_url: String,
    api_key: Option<String>,
) {
    rt.spawn(async move {
        let res = match AiClient::new() {
            Ok(c) => c
                .fetch_models(&base_url, api_key.as_deref(), 20)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        send_and_repaint(&tx, &repaint, AsyncJobResult::AiModels(res));
    });
}

/// Spawn a non-blocking task to test AI provider connectivity & model availability.
pub fn spawn_test_connection(
    rt: &tokio::runtime::Runtime,
    tx: mpsc::Sender<AsyncJobResult>,
    repaint: Option<egui::Context>,
    base_url: String,
    api_key: Option<String>,
    model: String,
) {
    rt.spawn(async move {
        let res = match AiClient::new() {
            Ok(c) => c
                .test_connection(&base_url, api_key.as_deref(), &model)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        send_and_repaint(&tx, &repaint, AsyncJobResult::AiTestConnection(res));
    });
}

/// Spawn a non-blocking AI Grammar & Translation Analysis request for a single subtitle line.
pub fn spawn_grammar_analysis(
    rt: &tokio::runtime::Runtime,
    tx: mpsc::Sender<AsyncJobResult>,
    repaint: Option<egui::Context>,
    cfg: AnalysisConfig,
    raw_text: String,
    cancel: Arc<AtomicBool>,
) {
    rt.spawn(async move {
        let res = match AiClient::new() {
            Ok(c) => GrammarAnalysisService::new(c)
                .analyze_raw(&cfg, &raw_text, Some(cancel))
                .await
                .map(|r| r.content)
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        send_and_repaint(&tx, &repaint, AsyncJobResult::AiAnalysis(res));
    });
}

/// Spawn a non-blocking AI Batch Translation job over selected or full subtitle lines.
pub fn spawn_batch_translate(
    rt: &tokio::runtime::Runtime,
    tx: mpsc::Sender<AsyncJobResult>,
    repaint: Option<egui::Context>,
    cfg: TranslateConfig,
    items: Vec<TranslateItem>,
    cancel: Arc<AtomicBool>,
) {
    rt.spawn(async move {
        let res = match AiClient::new() {
            Ok(c) => TranslateService::new(c)
                .translate_lines(&cfg, &items, Some(cancel))
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        send_and_repaint(&tx, &repaint, AsyncJobResult::AiTranslate(res));
    });
}

/// Spawn a non-blocking AI Batch Proofreading & Review job.
pub fn spawn_batch_review(
    rt: &tokio::runtime::Runtime,
    tx: mpsc::Sender<AsyncJobResult>,
    repaint: Option<egui::Context>,
    cfg: ReviewConfig,
    items: Vec<ReviewItem>,
    cancel: Arc<AtomicBool>,
) {
    rt.spawn(async move {
        let res = match AiClient::new() {
            Ok(c) => ReviewService::new(c)
                .review_lines(&cfg, &items, Some(cancel))
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        send_and_repaint(&tx, &repaint, AsyncJobResult::AiReview(res));
    });
}

/// Spawn a non-blocking AI Audio Timing & Forced Alignment job (chunks audio off the UI thread).
#[allow(clippy::too_many_arguments)]
pub fn spawn_audio_timing(
    rt: &tokio::runtime::Runtime,
    tx: mpsc::Sender<AsyncJobResult>,
    repaint: Option<egui::Context>,
    provider: Arc<dyn AudioProvider>,
    cfg: TimingConfig,
    target_lines: Vec<(i64, String)>,
    range_start_ms: i64,
    range_end_ms: i64,
    chunk_seconds: i32,
    silence_window_seconds: i32,
    cancel: Arc<AtomicBool>,
) {
    rt.spawn(async move {
        let plan = plan_silence_aware_chunks(
            provider.as_ref(),
            range_start_ms,
            range_end_ms,
            chunk_seconds,
            silence_window_seconds,
            Some(&cancel),
        );
        let mut wav_chunks = Vec::with_capacity(plan.len());
        for c in plan {
            let wav = extract_mono_16k_wav(provider.as_ref(), c.start_ms, c.end_ms, Some(&cancel));
            wav_chunks.push((
                ChunkSpan {
                    start_ms: c.start_ms,
                    end_ms: c.end_ms,
                },
                wav,
            ));
        }
        let res = match AiClient::new() {
            Ok(client) => TimingService::new(client)
                .align_chunks(
                    &cfg,
                    &wav_chunks,
                    &target_lines,
                    range_start_ms,
                    range_end_ms,
                    Some(cancel),
                )
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        send_and_repaint(&tx, &repaint, AsyncJobResult::AiTiming(res));
    });
}

/// Spawn a non-blocking GitHub Releases API check validated by `aegisub_core::update_checker::parse_release`.
pub fn spawn_update_check(
    rt: &tokio::runtime::Runtime,
    tx: mpsc::Sender<AsyncJobResult>,
    repaint: Option<egui::Context>,
) {
    rt.spawn(async move {
        let res = fetch_latest_sgmy_release().await;
        send_and_repaint(&tx, &repaint, AsyncJobResult::UpdateCheck(res));
    });
}

async fn fetch_latest_sgmy_release() -> Result<Option<Release>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Aegisub-Rust/3.5.1")
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let resp = client
        .get(GITHUB_LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub API returned HTTP {}", resp.status()));
    }

    let val: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid JSON response: {e}"))?;

    parse_release(&val).map_err(|e| e.to_string())
}

// ============================================================================
// Non-blocking Live Collaboration Transport Driver (LAN Host / WSS Client)
// ============================================================================

/// Owns the active background Tokio WebSocket transport (LAN Host server or WSS/WS peer client)
/// and bridges [`OutgoingWirePacket`]s and [`TransportEvent`]s without blocking the UI thread.
#[derive(Default)]
pub struct CollabTransportDriver {
    outbound_tx: Option<tokio_mpsc::UnboundedSender<OutgoingWirePacket>>,
    inbound_rx: Option<mpsc::Receiver<TransportEvent>>,
    shutdown_tx: Option<watch::Sender<bool>>,
}

impl CollabTransportDriver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop any active background transport cleanly.
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        self.outbound_tx = None;
        self.inbound_rx = None;
    }

    /// Start an embedded LAN WebSocket host server (`0.0.0.0:{port}`) on the Tokio runtime.
    pub fn start_lan_host(
        &mut self,
        rt: &tokio::runtime::Runtime,
        port: u16,
        async_tx: mpsc::Sender<AsyncJobResult>,
        repaint: Option<egui::Context>,
    ) {
        self.stop();
        let (out_tx, mut out_rx) = tokio_mpsc::unbounded_channel::<OutgoingWirePacket>();
        let (in_tx, in_rx) = mpsc::channel::<TransportEvent>();
        let (shut_tx, mut shut_rx) = watch::channel(false);

        self.outbound_tx = Some(out_tx);
        self.inbound_rx = Some(in_rx);
        self.shutdown_tx = Some(shut_tx);

        rt.spawn(async move {
            match LanHostServer::bind("0.0.0.0", port).await {
                Ok((server, mut ev_rx)) => {
                    let bound = server.bound_port();
                    send_and_repaint(
                        &async_tx,
                        &repaint,
                        AsyncJobResult::CollabEvent(CollabUiEvent::StatusNotice(format!(
                            "LAN Collaboration Host listening on port {bound}"
                        ))),
                    );
                    let _ = in_tx.send(TransportEvent::Connected);
                    if let Some(ref c) = repaint {
                        c.request_repaint();
                    }
                    loop {
                        tokio::select! {
                            _ = shut_rx.changed() => {
                                server.shutdown();
                                break;
                            }
                            maybe_ev = ev_rx.recv() => {
                                match maybe_ev {
                                    Some(ev) => {
                                        let _ = in_tx.send(ev);
                                        if let Some(ref c) = repaint {
                                            c.request_repaint();
                                        }
                                    }
                                    None => break,
                                }
                            }
                            maybe_pkt = out_rx.recv() => {
                                match maybe_pkt {
                                    Some(OutgoingWirePacket::ControlText { target_peer, json }) => {
                                        server.send_text(target_peer, json);
                                    }
                                    Some(OutgoingWirePacket::AppBinary { target_peer, frame }) => {
                                        server.send_binary(target_peer, frame);
                                    }
                                    Some(OutgoingWirePacket::DisconnectPeer(pid)) => {
                                        server.disconnect_peer(pid);
                                    }
                                    None => {
                                        server.shutdown();
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    send_and_repaint(
                        &async_tx,
                        &repaint,
                        AsyncJobResult::CollabEvent(CollabUiEvent::Error(format!(
                            "Failed to bind LAN Host port {port}: {e}"
                        ))),
                    );
                }
            }
        });
    }

    /// Connect to a `ws://` or `wss://` collaboration relay or LAN host on the Tokio runtime.
    pub fn start_ws_client(
        &mut self,
        rt: &tokio::runtime::Runtime,
        url: String,
        bearer_token: Option<String>,
        async_tx: mpsc::Sender<AsyncJobResult>,
        repaint: Option<egui::Context>,
    ) {
        self.stop();
        let (out_tx, mut out_rx) = tokio_mpsc::unbounded_channel::<OutgoingWirePacket>();
        let (in_tx, in_rx) = mpsc::channel::<TransportEvent>();
        let (shut_tx, mut shut_rx) = watch::channel(false);

        self.outbound_tx = Some(out_tx);
        self.inbound_rx = Some(in_rx);
        self.shutdown_tx = Some(shut_tx);

        rt.spawn(async move {
            match RelayClient::connect(&url, bearer_token.as_deref()).await {
                Ok((client, mut ev_rx)) => {
                    send_and_repaint(
                        &async_tx,
                        &repaint,
                        AsyncJobResult::CollabEvent(CollabUiEvent::StatusNotice(format!(
                            "Connected to collaboration endpoint {url}"
                        ))),
                    );
                    let _ = in_tx.send(TransportEvent::Connected);
                    if let Some(ref c) = repaint {
                        c.request_repaint();
                    }
                    loop {
                        tokio::select! {
                            _ = shut_rx.changed() => {
                                client.close();
                                break;
                            }
                            maybe_ev = ev_rx.recv() => {
                                match maybe_ev {
                                    Some(ev) => {
                                        let _ = in_tx.send(ev);
                                        if let Some(ref c) = repaint {
                                            c.request_repaint();
                                        }
                                    }
                                    None => break,
                                }
                            }
                            maybe_pkt = out_rx.recv() => {
                                match maybe_pkt {
                                    Some(OutgoingWirePacket::ControlText { json, .. }) => {
                                        let _ = client.send_text(json);
                                    }
                                    Some(OutgoingWirePacket::AppBinary { frame, .. }) => {
                                        let _ = client.send_binary(frame);
                                    }
                                    Some(OutgoingWirePacket::DisconnectPeer(_)) => {
                                        client.close();
                                        break;
                                    }
                                    None => {
                                        client.close();
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    send_and_repaint(
                        &async_tx,
                        &repaint,
                        AsyncJobResult::CollabEvent(CollabUiEvent::Error(format!(
                            "Collaboration connect failed ({url}): {e}"
                        ))),
                    );
                }
            }
        });
    }

    /// Forward outgoing wire packets generated by `CollabController::drain_outgoing()`.
    pub fn send_packets(&self, packets: Vec<OutgoingWirePacket>) {
        if let Some(ref tx) = self.outbound_tx {
            for pkt in packets {
                let _ = tx.send(pkt);
            }
        }
    }

    /// Drain all pending inbound [`TransportEvent`]s without blocking.
    pub fn drain_events(&self) -> Vec<TransportEvent> {
        let mut out = Vec::new();
        if let Some(ref rx) = self.inbound_rx {
            while let Ok(ev) = rx.try_recv() {
                out.push(ev);
            }
        }
        out
    }
}
