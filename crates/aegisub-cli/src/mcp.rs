//! Model Context Protocol (MCP) JSON-RPC 2.0 stdio server (`aegisub-cli mcp`).
//!
//! Faithful port of the MCP server in upstream `src/cli_main.cpp`:
//! - Newline-delimited JSON-RPC 2.0 (NDJSON) over stdin/stdout
//! - `protocolVersion`: `"2024-11-05"`
//! - `serverInfo`: `{ "name": "aegisub-mcp", "version": "1.0.0" }`
//! - Methods: `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`
//! - All 15 upstream MCP tools (14 live GUI bridge tools + 1 offline `aegisub_convert_file`)

use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::{json, Value};

use crate::discovery::{discover_bridge, BridgeClient, BridgeConnection, DiscoveryOverrides};
use crate::offline::convert_file;
use crate::Result;

/// MCP protocol version advertised during `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// MCP server name advertised in `serverInfo`.
pub const MCP_SERVER_NAME: &str = "aegisub-mcp";

/// MCP server version advertised in `serverInfo`.
pub const MCP_SERVER_VERSION: &str = "1.0.0";

fn make_tool_def(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

/// Build the complete list of all 15 upstream MCP tool definitions with exact JSON schemas.
pub fn build_mcp_tools_list() -> Vec<Value> {
    vec![
        make_tool_def(
            "aegisub_status",
            "Get live Aegisub project status: active file, line count, selection, styles, video/audio state, and AI model config.",
            json!({
                "type": "object",
                "properties": {}
            }),
        ),
        make_tool_def(
            "aegisub_list_lines",
            "List or search subtitle lines from the open Aegisub document.",
            json!({
                "type": "object",
                "properties": {
                    "from": { "type": "integer" },
                    "to": { "type": "integer" },
                    "limit": { "type": "integer" },
                    "style": { "type": "string" },
                    "search": { "type": "string" },
                    "include_comments": { "type": "boolean" },
                    "selected_only": { "type": "boolean" }
                }
            }),
        ),
        make_tool_def(
            "aegisub_batch_edit",
            "Atomically update, insert, delete, or shift subtitle lines in Aegisub with full Ctrl+Z undo support.",
            json!({
                "type": "object",
                "required": ["ops"],
                "properties": {
                    "commit_message": { "type": "string" },
                    "ops": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["op"],
                            "properties": {
                                "op": { "type": "string", "enum": ["update", "insert", "delete", "shift"] },
                                "row": { "type": "integer" },
                                "id": { "type": "integer" },
                                "before_row": { "type": "integer" },
                                "start_ms": { "type": "integer" },
                                "end_ms": { "type": "integer" },
                                "delta_ms": { "type": "integer" },
                                "selected_only": { "type": "boolean" },
                                "style": { "type": "string" },
                                "actor": { "type": "string" },
                                "effect": { "type": "string" },
                                "layer": { "type": "integer" },
                                "comment": { "type": "boolean" },
                                "text": { "type": "string" }
                            }
                        }
                    }
                }
            }),
        ),
        make_tool_def(
            "aegisub_select_lines",
            "Select specific 1-based subtitle rows and set the active row in Aegisub GUI.",
            json!({
                "type": "object",
                "properties": {
                    "rows": { "type": "array", "items": { "type": "integer" } },
                    "active_row": { "type": "integer" }
                }
            }),
        ),
        make_tool_def(
            "aegisub_list_styles",
            "List all [V4+ Styles] definitions in the current Aegisub project.",
            json!({
                "type": "object",
                "properties": {}
            }),
        ),
        make_tool_def(
            "aegisub_upsert_style",
            "Create or update a [V4+ Styles] style in Aegisub (Ctrl+Z undoable).",
            json!({
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": { "type": "string" },
                    "font": { "type": "string" },
                    "fontsize": { "type": "number" },
                    "bold": { "type": "boolean" },
                    "italic": { "type": "boolean" },
                    "alignment": { "type": "integer" },
                    "outline_w": { "type": "number" },
                    "shadow_w": { "type": "number" },
                    "primary": { "type": "string" },
                    "secondary": { "type": "string" },
                    "outline": { "type": "string" },
                    "shadow": { "type": "string" }
                }
            }),
        ),
        make_tool_def(
            "aegisub_set_script_info",
            "Update [Script Info] metadata key-value pairs (e.g. Title, PlayResX, PlayResY).",
            json!({
                "type": "object",
                "additionalProperties": { "type": "string" }
            }),
        ),
        make_tool_def(
            "aegisub_open_file",
            "Open a subtitle (.ass/.srt/.lrc/.ttml), video, or audio file in Aegisub.",
            json!({
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" }
                }
            }),
        ),
        make_tool_def(
            "aegisub_save_file",
            "Save or export the current subtitles to .ass, .srt, .lrc (incl. enhanced karaoke), or .ttml.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "encoding": { "type": "string" }
                }
            }),
        ),
        make_tool_def(
            "aegisub_undo_redo",
            "Undo or redo the last edit in Aegisub.",
            json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["undo", "redo"] }
                }
            }),
        ),
        make_tool_def(
            "aegisub_video_seek",
            "Seek Aegisub's video preview to a specific frame number or timestamp in milliseconds.",
            json!({
                "type": "object",
                "properties": {
                    "frame": { "type": "integer" },
                    "time_ms": { "type": "integer" }
                }
            }),
        ),
        make_tool_def(
            "aegisub_video_capture",
            "Render and save the current (or specified) video frame with libass subtitles as a PNG for visual inspection.",
            json!({
                "type": "object",
                "properties": {
                    "output_path": { "type": "string" },
                    "frame": { "type": "integer" },
                    "time_ms": { "type": "integer" },
                    "raw": { "type": "boolean" },
                    "subs_only": { "type": "boolean" }
                }
            }),
        ),
        make_tool_def(
            "aegisub_qa_check",
            "Run subtitle quality checks (overlaps, too short/long durations, high CPS, empty text, unbalanced ASS tags).",
            json!({
                "type": "object",
                "properties": {
                    "max_cps": { "type": "number" },
                    "min_dur_ms": { "type": "integer" },
                    "max_dur_ms": { "type": "integer" },
                    "check_overlaps": { "type": "boolean" }
                }
            }),
        ),
        make_tool_def(
            "aegisub_ai_translate",
            "Run Aegisub's built-in multi-model AI subtitle translator on open subtitles (supports replace, bilingual, dual-track, and dry_run).",
            json!({
                "type": "object",
                "required": ["target_language"],
                "properties": {
                    "target_language": { "type": "string" },
                    "source_language": { "type": "string" },
                    "output_mode": {
                        "type": "string",
                        "enum": ["replace", "bilingual_trans_top", "bilingual_orig_top", "dual_track"]
                    },
                    "dual_style": { "type": "string" },
                    "preserve_tags": { "type": "boolean" },
                    "selected_only": { "type": "boolean" },
                    "glossary": { "type": "string" },
                    "base_url": { "type": "string" },
                    "model": { "type": "string" },
                    "api_key": { "type": "string" },
                    "batch_size": { "type": "integer" },
                    "dry_run": { "type": "boolean" }
                }
            }),
        ),
        make_tool_def(
            "aegisub_convert_file",
            "Headless offline conversion between .ass, .ssa, .srt, .lrc, .ttml, .dfxp, .mkv, .stl, .sub, .ttxt, .txt, .encore.txt, and .transtation.txt without requiring Aegisub GUI to be open.",
            json!({
                "type": "object",
                "required": ["input_path", "output_path"],
                "properties": {
                    "input_path": { "type": "string" },
                    "output_path": { "type": "string" },
                    "encoding": { "type": "string" }
                }
            }),
        ),
    ]
}

fn route_tool_endpoint(tool_name: &str, args: &Value) -> Option<&'static str> {
    match tool_name {
        "aegisub_status" => Some("/api/status"),
        "aegisub_list_lines" => Some("/api/lines/list"),
        "aegisub_batch_edit" => Some("/api/lines/batch_edit"),
        "aegisub_select_lines" => Some("/api/lines/select"),
        "aegisub_list_styles" => Some("/api/styles/list"),
        "aegisub_upsert_style" => Some("/api/styles/upsert"),
        "aegisub_set_script_info" => Some("/api/script_info/set"),
        "aegisub_open_file" => Some("/api/file/open"),
        "aegisub_save_file" => Some("/api/file/save"),
        "aegisub_undo_redo" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("undo");
            if action == "redo" {
                Some("/api/redo")
            } else {
                Some("/api/undo")
            }
        }
        "aegisub_video_seek" => Some("/api/video/seek"),
        "aegisub_video_capture" => Some("/api/video/capture"),
        "aegisub_qa_check" => Some("/api/qa/check"),
        "aegisub_ai_translate" => Some("/api/ai/translate"),
        _ => None,
    }
}

async fn execute_tool_call(
    tool_name: &str,
    args: &Value,
    conn: Option<&BridgeConnection>,
    overrides: &DiscoveryOverrides,
) -> (String, bool) {
    if tool_name == "aegisub_convert_file" {
        let in_path = args
            .get("input_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let out_path = args
            .get("output_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let encoding = args
            .get("encoding")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if in_path.is_empty() || out_path.is_empty() {
            return (
                "Both 'input_path' and 'output_path' are required.".to_string(),
                true,
            );
        }

        return match convert_file(Path::new(in_path), Path::new(out_path), encoding) {
            Ok(result) => match serde_json::to_string(&result) {
                Ok(text) => (text, false),
                Err(e) => (e.to_string(), true),
            },
            Err(e) => (e.to_string(), true),
        };
    }

    let Some(endpoint) = route_tool_endpoint(tool_name, args) else {
        return (format!("Unknown tool: {tool_name}"), true);
    };

    let resolved = match conn {
        Some(c) => c.clone(),
        None => match discover_bridge(overrides) {
            Ok(c) => c,
            Err(e) => return (e.to_string(), true),
        },
    };

    let client = match BridgeClient::new(resolved) {
        Ok(c) => c,
        Err(e) => return (e.to_string(), true),
    };

    let payload = if args.is_object() {
        args.clone()
    } else {
        json!({})
    };

    match client.post_api(endpoint, &payload).await {
        Ok(resp) => {
            let is_err = !resp.is_success();
            (resp.body, is_err)
        }
        Err(e) => (format!("Bridge connection failed: {e}"), true),
    }
}

/// Process a single newline-delimited JSON-RPC 2.0 MCP message.
///
/// Returns `None` for empty/unparseable lines and JSON-RPC notifications (messages without `"id"`
/// or `notifications/initialized`). Returns `Some(Value)` containing the JSON-RPC 2.0 response
/// for all requests.
///
/// If `conn` is `Some`, live GUI tools route directly to that [`BridgeConnection`]; if `None`,
/// the bridge is discovered lazily using [`DiscoveryOverrides::default()`].
pub async fn handle_jsonrpc_line(line: &str, conn: Option<&BridgeConnection>) -> Option<Value> {
    handle_jsonrpc_line_with_overrides(line, conn, &DiscoveryOverrides::default()).await
}

/// Same as [`handle_jsonrpc_line`], with explicit [`DiscoveryOverrides`] for lazy bridge discovery.
pub async fn handle_jsonrpc_line_with_overrides(
    line: &str,
    conn: Option<&BridgeConnection>,
    overrides: &DiscoveryOverrides,
) -> Option<Value> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    let parsed: Value = serde_json::from_str(trimmed).ok()?;
    let req = parsed.as_object()?;

    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("");

    // Notifications (such as `notifications/initialized`) have no `id` and require no response.
    if method == "notifications/initialized" {
        return None;
    }
    let id = req.get("id")?.clone();

    let resp = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": MCP_SERVER_NAME,
                    "version": MCP_SERVER_VERSION
                }
            }
        }),
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": build_mcp_tools_list()
            }
        }),
        "tools/call" => {
            let params = req
                .get("params")
                .and_then(Value::as_object);
            let tool_name = params
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = params
                .and_then(|p| p.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));

            let (tool_output, is_error) =
                execute_tool_call(tool_name, &args, conn, overrides).await;

            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [
                        {
                            "type": "text",
                            "text": tool_output
                        }
                    ],
                    "isError": is_error
                }
            })
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {method}")
            }
        }),
    };

    Some(resp)
}

/// Run the MCP NDJSON loop over arbitrary `BufRead` / `Write` streams (great for testing).
pub async fn run_mcp_io<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    conn: Option<&BridgeConnection>,
    overrides: &DiscoveryOverrides,
) -> Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line)?;
        if bytes_read == 0 {
            break;
        }
        if let Some(resp) = handle_jsonrpc_line_with_overrides(&line, conn, overrides).await {
            let compact = serde_json::to_string(&resp)?;
            writer.write_all(compact.as_bytes())?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}

/// Run the MCP NDJSON server on process `stdin`/`stdout` (never holding stdio locks across `.await`).
pub async fn run_mcp_stdio(overrides: &DiscoveryOverrides) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut line = String::new();

    loop {
        line.clear();
        let bytes_read = {
            let mut locked_in = stdin.lock();
            locked_in.read_line(&mut line)?
        };
        if bytes_read == 0 {
            break;
        }

        if let Some(resp) = handle_jsonrpc_line_with_overrides(&line, None, overrides).await {
            let compact = serde_json::to_string(&resp)?;
            let mut locked_out = stdout.lock();
            locked_out.write_all(compact.as_bytes())?;
            locked_out.write_all(b"\n")?;
            locked_out.flush()?;
        }
    }

    Ok(())
}
