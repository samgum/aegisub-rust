//! `clap` 4.5 CLI definition and command dispatcher for `aegisub-cli`.
//!
//! Faithful port of the CLI interface in upstream `src/cli_main.cpp`.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use serde_json::{json, Map, Value};

use crate::discovery::{discover_bridge, BridgeClient, DiscoveryOverrides};
use crate::mcp::run_mcp_stdio;
use crate::offline::{convert_file, inspect_file_with_encoding};

/// Output produced by [`execute_cli`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// Text to print to stdout (omitted if empty).
    pub stdout: String,
    /// Process exit code (`0` = success, non-zero = HTTP/bridge error).
    pub exit_code: i32,
}

/// Native CLI & MCP (Model Context Protocol stdio) server for Aegisub.
#[derive(Parser, Debug, Clone)]
#[command(
    name = "aegisub-cli",
    version,
    about = "Native CLI & MCP Server for Aegisub (SGMY Fork v3.5.1)"
)]
pub struct Cli {
    /// Override Control Bridge base URL (e.g. http://127.0.0.1:12345).
    #[arg(long, global = true, value_name = "URL")]
    pub url: Option<String>,

    /// Override Control Bridge Bearer token.
    #[arg(long, global = true, value_name = "TOKEN")]
    pub token: Option<String>,

    /// Explicit path to control_bridge.json discovery file.
    #[arg(long = "control-file", global = true, value_name = "PATH")]
    pub control_file: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

impl Cli {
    /// Extract [`DiscoveryOverrides`] from the global CLI options.
    pub fn discovery_overrides(&self) -> DiscoveryOverrides {
        DiscoveryOverrides {
            url: self.url.clone(),
            token: self.token.clone(),
            control_file: self.control_file.clone(),
        }
    }
}

/// Top-level `aegisub-cli` subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum Command {
    /// Start MCP JSON-RPC 2.0 stdio server on stdin/stdout.
    Mcp,

    /// Headless offline subtitle format conversion (no GUI required).
    Convert {
        /// Input subtitle file path.
        input: PathBuf,
        /// Output subtitle file path.
        output: PathBuf,
        /// Optional character encoding override (defaults to auto-detect / UTF-8).
        #[arg(long)]
        encoding: Option<String>,
    },

    /// Headless offline subtitle inspection (no GUI required).
    Inspect {
        /// Input subtitle file path.
        file: PathBuf,
        /// First 1-based row to include.
        #[arg(long)]
        from: Option<usize>,
        /// Last 1-based row to include (inclusive).
        #[arg(long)]
        to: Option<usize>,
        /// Optional character encoding override.
        #[arg(long)]
        encoding: Option<String>,
    },

    /// Check Control Bridge reachability (`GET /health`).
    Health,

    /// Show active project, video, styles, and AI configuration (`POST /api/status`).
    Status,

    /// List, shift, or batch-edit subtitle lines.
    Lines {
        #[command(subcommand)]
        action: LinesCommand,
    },

    /// Inspect or manage `[V4+ Styles]`.
    Styles {
        #[command(subcommand)]
        action: StylesCommand,
    },

    /// Open a subtitle, video, or audio file in Aegisub.
    Open {
        /// File path to open.
        path: String,
    },

    /// Save or export the current subtitles.
    Save {
        /// Optional destination path (saves in place if omitted).
        path: Option<String>,
        /// Optional output encoding (defaults to UTF-8).
        #[arg(long)]
        encoding: Option<String>,
    },

    /// Undo the last commit in Aegisub.
    Undo,

    /// Redo the last undone commit in Aegisub.
    Redo,

    /// Seek Aegisub's video preview to a frame or timestamp.
    Seek {
        /// 0-based video frame number.
        #[arg(long)]
        frame: Option<i64>,
        /// Timestamp in milliseconds.
        #[arg(long = "time-ms")]
        time_ms: Option<i64>,
    },

    /// Render and save a video frame with subtitles as a PNG.
    Capture {
        /// Destination PNG file path.
        #[arg(long)]
        output: Option<String>,
        /// Optional 0-based frame number to seek before capturing.
        #[arg(long)]
        frame: Option<i64>,
        /// Optional timestamp in milliseconds to seek before capturing.
        #[arg(long = "time-ms")]
        time_ms: Option<i64>,
        /// Capture raw video frame without subtitles.
        #[arg(long)]
        raw: bool,
        /// Render subtitles on a blank canvas without video pixels.
        #[arg(long = "subs-only")]
        subs_only: bool,
    },

    /// Run subtitle QA checks (overlaps, duration, CPS, empty text, unbalanced tags).
    Qa {
        /// Maximum allowed characters per second.
        #[arg(long = "max-cps")]
        max_cps: Option<f64>,
        /// Minimum allowed line duration in milliseconds.
        #[arg(long = "min-dur")]
        min_dur: Option<i64>,
        /// Maximum allowed line duration in milliseconds.
        #[arg(long = "max-dur")]
        max_dur: Option<i64>,
        /// Disable overlap detection.
        #[arg(long = "no-overlaps")]
        no_overlaps: bool,
    },

    /// Run Aegisub's built-in multi-model AI subtitle translator.
    Translate {
        /// Target language name (e.g. "Simplified Chinese", "English", "Japanese").
        #[arg(long)]
        target: Option<String>,
        /// Source language name (defaults to auto-detect).
        #[arg(long)]
        source: Option<String>,
        /// Output mode: replace | bilingual_trans_top | bilingual_orig_top | dual_track.
        #[arg(long)]
        mode: Option<String>,
        /// Style name for dual-track translation lines.
        #[arg(long = "dual-style")]
        dual_style: Option<String>,
        /// Custom terminology glossary.
        #[arg(long)]
        glossary: Option<String>,
        /// Override OpenAI-compatible API base URL.
        #[arg(long = "base-url")]
        base_url: Option<String>,
        /// Override AI model identifier.
        #[arg(long)]
        model: Option<String>,
        /// Session-only API key override.
        #[arg(long = "api-key")]
        api_key: Option<String>,
        /// Lines per API batch (1..=50).
        #[arg(long = "batch-size")]
        batch_size: Option<i64>,
        /// Translate only selected rows.
        #[arg(long)]
        selected: bool,
        /// Preview translations without modifying the open document.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },

    /// Call any Control Bridge endpoint directly.
    Raw {
        /// Endpoint path (e.g. `/api/status` or `/health`).
        endpoint: String,
        /// JSON body passed via `--json`.
        #[arg(long = "json", value_name = "JSON")]
        json_flag: Option<String>,
        /// Optional positional JSON body.
        #[arg(value_name = "JSON")]
        json_pos: Option<String>,
        /// Send HTTP GET instead of POST.
        #[arg(long)]
        get: bool,
    },
}

/// Subcommands under `aegisub-cli lines`.
#[derive(Subcommand, Debug, Clone)]
pub enum LinesCommand {
    /// List or search subtitle lines.
    List {
        /// First 1-based row to include.
        #[arg(long)]
        from: Option<i64>,
        /// Last 1-based row to include.
        #[arg(long)]
        to: Option<i64>,
        /// Maximum number of lines to return.
        #[arg(long)]
        limit: Option<i64>,
        /// Filter by exact style name.
        #[arg(long)]
        style: Option<String>,
        /// Case-insensitive substring search in line text.
        #[arg(long)]
        search: Option<String>,
        /// Restrict to currently selected rows.
        #[arg(long)]
        selected: bool,
        /// Exclude commented lines.
        #[arg(long = "no-comments")]
        no_comments: bool,
    },

    /// Shift subtitle start/end times by a delta in milliseconds.
    Shift {
        /// Milliseconds to shift (negative values supported).
        #[arg(long, allow_hyphen_values = true)]
        ms: i64,
        /// Optional single 1-based row to shift.
        #[arg(long)]
        row: Option<i64>,
        /// Shift only currently selected rows.
        #[arg(long)]
        selected: bool,
    },

    /// Send a raw JSON `/api/lines/batch_edit` payload.
    Edit {
        /// JSON payload passed via `--json`.
        #[arg(long = "json", value_name = "JSON")]
        json_flag: Option<String>,
        /// Optional positional JSON payload.
        #[arg(value_name = "JSON")]
        json_pos: Option<String>,
    },
}

/// Subcommands under `aegisub-cli styles`.
#[derive(Subcommand, Debug, Clone)]
pub enum StylesCommand {
    /// List all `[V4+ Styles]` definitions.
    List,
}

/// Execute a parsed [`Cli`] command and return its output and exit code.
pub async fn execute_cli(cli: Cli) -> anyhow::Result<CommandOutput> {
    let overrides = cli.discovery_overrides();

    match cli.command {
        Command::Mcp => {
            run_mcp_stdio(&overrides).await?;
            Ok(CommandOutput {
                stdout: String::new(),
                exit_code: 0,
            })
        }
        Command::Convert {
            input,
            output,
            encoding,
        } => {
            let val = convert_file(&input, &output, encoding.as_deref())?;
            Ok(CommandOutput {
                stdout: serde_json::to_string_pretty(&val)?,
                exit_code: 0,
            })
        }
        Command::Inspect {
            file,
            from,
            to,
            encoding,
        } => {
            let val = inspect_file_with_encoding(&file, from, to, encoding.as_deref())?;
            Ok(CommandOutput {
                stdout: serde_json::to_string_pretty(&val)?,
                exit_code: 0,
            })
        }
        Command::Health => {
            let conn = discover_bridge(&overrides)?;
            let client = BridgeClient::new(conn)?;
            let resp = client.get_health().await?;
            Ok(CommandOutput {
                exit_code: if resp.is_success() { 0 } else { 1 },
                stdout: resp.body,
            })
        }
        Command::Status => call_bridge_post(&overrides, "/api/status", json!({})).await,
        Command::Undo => call_bridge_post(&overrides, "/api/undo", json!({})).await,
        Command::Redo => call_bridge_post(&overrides, "/api/redo", json!({})).await,
        Command::Styles {
            action: StylesCommand::List,
        } => call_bridge_post(&overrides, "/api/styles/list", json!({})).await,
        Command::Open { path } => {
            call_bridge_post(&overrides, "/api/file/open", json!({ "path": path })).await
        }
        Command::Save { path, encoding } => {
            let mut obj = Map::new();
            if let Some(p) = path {
                obj.insert("path".into(), Value::String(p));
            }
            if let Some(e) = encoding {
                obj.insert("encoding".into(), Value::String(e));
            }
            call_bridge_post(&overrides, "/api/file/save", Value::Object(obj)).await
        }
        Command::Lines { action } => match action {
            LinesCommand::List {
                from,
                to,
                limit,
                style,
                search,
                selected,
                no_comments,
            } => {
                let mut obj = Map::new();
                if let Some(v) = from {
                    obj.insert("from".into(), json!(v));
                }
                if let Some(v) = to {
                    obj.insert("to".into(), json!(v));
                }
                if let Some(v) = limit {
                    obj.insert("limit".into(), json!(v));
                }
                if let Some(v) = style {
                    obj.insert("style".into(), json!(v));
                }
                if let Some(v) = search {
                    obj.insert("search".into(), json!(v));
                }
                if selected {
                    obj.insert("selected_only".into(), json!(true));
                }
                if no_comments {
                    obj.insert("include_comments".into(), json!(false));
                }
                call_bridge_post(&overrides, "/api/lines/list", Value::Object(obj)).await
            }
            LinesCommand::Shift { ms, row, selected } => {
                let mut op = Map::new();
                op.insert("op".into(), json!("shift"));
                op.insert("delta_ms".into(), json!(ms));
                if let Some(r) = row {
                    op.insert("row".into(), json!(r));
                }
                if selected {
                    op.insert("selected_only".into(), json!(true));
                }
                let payload = json!({
                    "commit_message": "CLI shift times",
                    "ops": [Value::Object(op)],
                });
                call_bridge_post(&overrides, "/api/lines/batch_edit", payload).await
            }
            LinesCommand::Edit {
                json_flag,
                json_pos,
            } => {
                let raw = json_flag.or(json_pos).unwrap_or_else(|| "{}".to_string());
                let conn = discover_bridge(&overrides)?;
                let client = BridgeClient::new(conn)?;
                let resp = client.post_raw("/api/lines/batch_edit", &raw).await?;
                Ok(CommandOutput {
                    exit_code: if resp.is_success() { 0 } else { 1 },
                    stdout: resp.body,
                })
            }
        },
        Command::Seek { frame, time_ms } => {
            let mut obj = Map::new();
            if let Some(f) = frame {
                obj.insert("frame".into(), json!(f));
            }
            if let Some(t) = time_ms {
                obj.insert("time_ms".into(), json!(t));
            }
            call_bridge_post(&overrides, "/api/video/seek", Value::Object(obj)).await
        }
        Command::Capture {
            output,
            frame,
            time_ms,
            raw,
            subs_only,
        } => {
            let mut obj = Map::new();
            if let Some(o) = output {
                obj.insert("output_path".into(), json!(o));
            }
            if let Some(f) = frame {
                obj.insert("frame".into(), json!(f));
            }
            if let Some(t) = time_ms {
                obj.insert("time_ms".into(), json!(t));
            }
            if raw {
                obj.insert("raw".into(), json!(true));
            }
            if subs_only {
                obj.insert("subs_only".into(), json!(true));
            }
            call_bridge_post(&overrides, "/api/video/capture", Value::Object(obj)).await
        }
        Command::Qa {
            max_cps,
            min_dur,
            max_dur,
            no_overlaps,
        } => {
            let mut obj = Map::new();
            if let Some(v) = max_cps {
                obj.insert("max_cps".into(), json!(v));
            }
            if let Some(v) = min_dur {
                obj.insert("min_dur_ms".into(), json!(v));
            }
            if let Some(v) = max_dur {
                obj.insert("max_dur_ms".into(), json!(v));
            }
            if no_overlaps {
                obj.insert("check_overlaps".into(), json!(false));
            }
            call_bridge_post(&overrides, "/api/qa/check", Value::Object(obj)).await
        }
        Command::Translate {
            target,
            source,
            mode,
            dual_style,
            glossary,
            base_url,
            model,
            api_key,
            batch_size,
            selected,
            dry_run,
        } => {
            let mut obj = Map::new();
            if let Some(v) = target {
                obj.insert("target_language".into(), json!(v));
            }
            if let Some(v) = source {
                obj.insert("source_language".into(), json!(v));
            }
            if let Some(v) = mode {
                obj.insert("output_mode".into(), json!(v));
            }
            if let Some(v) = dual_style {
                obj.insert("dual_style".into(), json!(v));
            }
            if let Some(v) = glossary {
                obj.insert("glossary".into(), json!(v));
            }
            if let Some(v) = base_url {
                obj.insert("base_url".into(), json!(v));
            }
            if let Some(v) = model {
                obj.insert("model".into(), json!(v));
            }
            if let Some(v) = api_key {
                obj.insert("api_key".into(), json!(v));
            }
            if let Some(v) = batch_size {
                obj.insert("batch_size".into(), json!(v));
            }
            if selected {
                obj.insert("selected_only".into(), json!(true));
            }
            if dry_run {
                obj.insert("dry_run".into(), json!(true));
            }
            call_bridge_post(&overrides, "/api/ai/translate", Value::Object(obj)).await
        }
        Command::Raw {
            endpoint,
            json_flag,
            json_pos,
            get,
        } => {
            let conn = discover_bridge(&overrides)?;
            let client = BridgeClient::new(conn)?;
            let resp = if get {
                client.get_api(&endpoint).await?
            } else {
                let raw = json_flag.or(json_pos).unwrap_or_else(|| "{}".to_string());
                client.post_raw(&endpoint, &raw).await?
            };
            Ok(CommandOutput {
                exit_code: if resp.is_success() { 0 } else { 1 },
                stdout: resp.body,
            })
        }
    }
}

async fn call_bridge_post(
    overrides: &DiscoveryOverrides,
    endpoint: &str,
    payload: Value,
) -> anyhow::Result<CommandOutput> {
    let conn = discover_bridge(overrides)?;
    let client = BridgeClient::new(conn)?;
    let resp = client.post_api(endpoint, &payload).await?;
    Ok(CommandOutput {
        exit_code: if resp.is_success() { 0 } else { 1 },
        stdout: resp.body,
    })
}
