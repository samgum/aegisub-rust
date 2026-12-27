//! `aegisub-cli`: Native CLI and MCP (Model Context Protocol stdio JSON-RPC 2.0) server
//! for `aegisub-rust` (SGMY Fork v3.5.1).
//!
//! Faithful Rust port of upstream `src/cli_main.cpp`, enhanced with full 12+ subtitle format
//! support via `aegisub-formats`:
//! - [`discovery`]: Exact upstream Control Bridge discovery (`--url`/`--token` ->
//!   `AEGISUB_CONTROL_URL`/`AEGISUB_CONTROL_TOKEN` -> `--control-file` ->
//!   `AEGISUB_CONTROL_FILE` -> platform user config dirs) and async `reqwest` [`BridgeClient`].
//! - [`offline`]: Headless offline [`convert_file`] and [`inspect_file`] across `.ass`, `.ssa`,
//!   `.srt`, `.lrc`, `.ttml`, `.dfxp`, `.mkv`, `.stl`, `.sub`, `.ttxt`, `.txt`, `.encore.txt`,
//!   and `.transtation.txt`.
//! - [`mcp`]: Complete NDJSON JSON-RPC 2.0 stdio MCP server exposing all 15 upstream tools.
//! - [`cli`]: `clap` 4.5 CLI definition and command dispatcher for the `aegisub-cli` binary.

pub mod cli;
pub mod discovery;
pub mod mcp;
pub mod offline;

use thiserror::Error;

/// Unified error type for `aegisub-cli`.
#[derive(Debug, Error)]
pub enum CliError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Core error: {0}")]
    Core(#[from] aegisub_core::Error),

    #[error("ASS error: {0}")]
    Ass(#[from] aegisub_ass::Error),

    #[error("Subtitle format error: {0}")]
    Format(#[from] aegisub_formats::Error),

    #[error("HTTP request error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Control bridge error: {0}")]
    Bridge(String),

    #[error("Invalid argument: {0}")]
    InvalidArgument(String),
}

/// Convenience `Result` alias using [`CliError`].
pub type Result<T> = std::result::Result<T, CliError>;

// Top-level re-exports
pub use cli::{execute_cli, Cli, Command, CommandOutput, LinesCommand, StylesCommand};
pub use discovery::{
    candidate_discovery_paths, discover_bridge, discover_bridge_with_env,
    load_connection_from_file, normalize_bridge_url, platform_discovery_paths, BridgeClient,
    BridgeConnection, BridgeResponse, DiscoveryOverrides,
};
pub use mcp::{
    build_mcp_tools_list, handle_jsonrpc_line, handle_jsonrpc_line_with_overrides, run_mcp_io,
    run_mcp_stdio, MCP_PROTOCOL_VERSION, MCP_SERVER_NAME, MCP_SERVER_VERSION,
};
pub use offline::{convert_file, inspect_file, inspect_file_with_encoding};

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use aegisub_tools::{ControlBridgeConfig, ControlBridgeServer, DefaultBridgeState};
    use clap::Parser;
    use serde_json::{json, Value};

    use super::*;

    // ========================================================================
    // 1. Discovery & URL normalization tests
    // ========================================================================

    #[test]
    fn normalize_url_handles_schemes_ports_ipv6_and_errors() {
        assert_eq!(
            normalize_bridge_url("http://127.0.0.1:12345").unwrap(),
            "http://127.0.0.1:12345"
        );
        assert_eq!(
            normalize_bridge_url("http://127.0.0.1:12345/").unwrap(),
            "http://127.0.0.1:12345"
        );
        assert_eq!(
            normalize_bridge_url("127.0.0.1:8765").unwrap(),
            "http://127.0.0.1:8765"
        );
        assert_eq!(
            normalize_bridge_url("https://localhost:8443/api").unwrap(),
            "https://localhost:8443"
        );
        assert_eq!(
            normalize_bridge_url("http://[::1]:9000").unwrap(),
            "http://[::1]:9000"
        );
        assert_eq!(
            normalize_bridge_url("localhost").unwrap(),
            "http://localhost:80"
        );

        assert!(normalize_bridge_url("").is_err());
        assert!(normalize_bridge_url("http://127.0.0.1:0").is_err());
        assert!(normalize_bridge_url("http://127.0.0.1:99999").is_err());
        assert!(normalize_bridge_url(":8080").is_err());
    }

    #[test]
    fn discovery_precedence_matches_upstream_order() {
        let dir = tempfile::tempdir().unwrap();
        let env_file = dir.path().join("env_bridge.json");
        let cli_file = dir.path().join("cli_bridge.json");
        let plat_file = dir.path().join("plat_bridge.json");
        let bad_file = dir.path().join("bad_bridge.json");

        std::fs::write(
            &env_file,
            r#"{"host":"127.0.0.1","port":10001,"token":"env_file_tok"}"#,
        )
        .unwrap();
        std::fs::write(
            &cli_file,
            r#"{"host":"127.0.0.1","port":10002,"token":"cli_file_tok"}"#,
        )
        .unwrap();
        std::fs::write(
            &plat_file,
            r#"{"host":"127.0.0.1","port":10003,"token":"plat_file_tok"}"#,
        )
        .unwrap();
        std::fs::write(&bad_file, "not-json").unwrap();

        // 1. CLI --url beats everything else; token falls back to AEGISUB_CONTROL_TOKEN
        let c1 = discover_bridge_with_env(
            &DiscoveryOverrides {
                url: Some("http://127.0.0.1:9999".to_string()),
                token: None,
                control_file: Some(cli_file.clone()),
            },
            Some("http://127.0.0.1:8888"),
            Some("env_tok"),
            Some(env_file.to_str().unwrap()),
            &[plat_file.clone()],
        )
        .unwrap();
        assert_eq!(c1.url, "http://127.0.0.1:9999");
        assert_eq!(c1.token, "env_tok");

        // 2. AEGISUB_CONTROL_URL beats control files; CLI --token beats AEGISUB_CONTROL_TOKEN
        let c2 = discover_bridge_with_env(
            &DiscoveryOverrides {
                url: None,
                token: Some("cli_tok".to_string()),
                control_file: Some(cli_file.clone()),
            },
            Some("http://127.0.0.1:8888"),
            Some("env_tok"),
            Some(env_file.to_str().unwrap()),
            &[plat_file.clone()],
        )
        .unwrap();
        assert_eq!(c2.url, "http://127.0.0.1:8888");
        assert_eq!(c2.token, "cli_tok");

        // 3. CLI --control-file beats AEGISUB_CONTROL_FILE & platform paths
        let c3 = discover_bridge_with_env(
            &DiscoveryOverrides {
                url: None,
                token: None,
                control_file: Some(cli_file.clone()),
            },
            None,
            None,
            Some(env_file.to_str().unwrap()),
            &[plat_file.clone()],
        )
        .unwrap();
        assert_eq!(c3.url, "http://127.0.0.1:10002");
        assert_eq!(c3.token, "cli_file_tok");

        // 4. AEGISUB_CONTROL_FILE beats platform paths
        let c4 = discover_bridge_with_env(
            &DiscoveryOverrides::default(),
            None,
            None,
            Some(env_file.to_str().unwrap()),
            &[plat_file.clone()],
        )
        .unwrap();
        assert_eq!(c4.url, "http://127.0.0.1:10001");
        assert_eq!(c4.token, "env_file_tok");

        // 5. Platform paths skip missing/malformed files and pick first valid file
        let c5 = discover_bridge_with_env(
            &DiscoveryOverrides::default(),
            None,
            None,
            None,
            &[dir.path().join("missing.json"), bad_file, plat_file],
        )
        .unwrap();
        assert_eq!(c5.url, "http://127.0.0.1:10003");
        assert_eq!(c5.token, "plat_file_tok");

        // 6. None found returns a clear error
        assert!(discover_bridge_with_env(
            &DiscoveryOverrides::default(),
            None,
            None,
            None,
            &[dir.path().join("nope.json")],
        )
        .is_err());
    }

    // ========================================================================
    // 2. Offline convert_file & inspect_file tests (all formats)
    // ========================================================================

    #[test]
    fn offline_convert_lrc_ass_srt_ttml_and_other_formats_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let lrc_path = dir.path().join("song.lrc");
        let ass_path = dir.path().join("song.ass");
        let srt_path = dir.path().join("song.srt");
        let ttml_path = dir.path().join("song.ttml");
        let ass2_path = dir.path().join("song_from_ttml.ass");
        let ssa_path = dir.path().join("song.ssa");
        let sub_path = dir.path().join("song.sub");
        let txt_path = dir.path().join("song.txt");
        let encore_path = dir.path().join("song.encore.txt");
        let transtation_path = dir.path().join("song.transtation.txt");
        let stl_path = dir.path().join("song.stl");
        let ttxt_path = dir.path().join("song.ttxt");

        let sample_lrc = "\
[ti:Starlight]
[ar:Demo Singer]
[00:01.00]First lyric line
[00:04.50]Second lyric line
[00:08.00]Third lyric line
[00:11.00]
";
        std::fs::write(&lrc_path, sample_lrc).unwrap();

        // LRC -> ASS
        let r1 = convert_file(&lrc_path, &ass_path, None).unwrap();
        assert_eq!(r1["ok"], true);
        assert_eq!(r1["line_count"], 3);
        assert_eq!(r1["input_format"], "LRC Lyrics");
        assert_eq!(r1["output_format"], "Advanced SubStation Alpha");

        // ASS -> SRT
        let r2 = convert_file(&ass_path, &srt_path, None).unwrap();
        assert_eq!(r2["ok"], true);
        assert_eq!(r2["line_count"], 3);
        assert_eq!(r2["output_format"], "SubRip");
        let srt_text = std::fs::read_to_string(&srt_path).unwrap();
        assert!(srt_text.contains("00:00:01,000 --> 00:00:04,500"));
        assert!(srt_text.contains("First lyric line"));

        // SRT -> TTML
        let r3 = convert_file(&srt_path, &ttml_path, None).unwrap();
        assert_eq!(r3["ok"], true);
        assert_eq!(r3["line_count"], 3);
        assert_eq!(r3["output_format"], "TTML Timed Text");
        let ttml_text = std::fs::read_to_string(&ttml_path).unwrap();
        assert!(ttml_text.contains("First lyric line"));
        assert!(ttml_text.contains("Third lyric line"));

        // TTML -> ASS
        let r4 = convert_file(&ttml_path, &ass2_path, None).unwrap();
        assert_eq!(r4["ok"], true);
        assert_eq!(r4["line_count"], 3);

        // Additional FormatRegistry writers: SSA, MicroDVD, Plain-Text, Encore, TranStation, EBU STL, TTXT
        assert_eq!(convert_file(&ass_path, &ssa_path, None).unwrap()["ok"], true);
        assert_eq!(convert_file(&ass_path, &sub_path, None).unwrap()["ok"], true);
        assert_eq!(convert_file(&ass_path, &txt_path, None).unwrap()["ok"], true);
        assert_eq!(
            convert_file(&ass_path, &encore_path, None).unwrap()["output_format"],
            "Adobe Encore"
        );
        assert_eq!(
            convert_file(&ass_path, &transtation_path, None).unwrap()["output_format"],
            "TranStation"
        );
        assert_eq!(
            convert_file(&ass_path, &stl_path, None).unwrap()["ok"],
            true
        );
        assert!(std::fs::metadata(&stl_path).unwrap().len() >= 1024);
        assert_eq!(
            convert_file(&ass_path, &ttxt_path, None).unwrap()["output_format"],
            "MPEG-4 Streaming Text"
        );

        // Missing input returns error
        assert!(convert_file(&dir.path().join("missing.ass"), &srt_path, None).is_err());
    }

    #[test]
    fn offline_inspect_returns_script_info_styles_and_sliced_rows() {
        let dir = tempfile::tempdir().unwrap();
        let ass_path = dir.path().join("inspect.ass");
        let ass_content = "\
[Script Info]
Title: Episode 01
ScriptType: v4.00+
PlayResX: 1920
PlayResY: 1080

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1
Style: Sign,Impact,60,&H0000FFFF,&H000000FF,&H00000000,&H00000000,-1,0,0,0,100,100,0,0,1,3,0,8,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:03.00,Default,Alice,0,0,0,,{\\i1}Row 1{\\i0}
Dialogue: 0,0:00:03.50,0:00:06.00,Sign,Bob,0,0,0,,Row 2
Dialogue: 0,0:00:07.00,0:00:09.00,Default,Carol,0,0,0,,Row 3
";
        std::fs::write(&ass_path, ass_content).unwrap();

        let full = inspect_file(&ass_path, None, None).unwrap();
        assert_eq!(full["ok"], true);
        assert_eq!(full["title"], "Episode 01");
        assert_eq!(full["script_width"], 1920);
        assert_eq!(full["script_height"], 1080);
        assert_eq!(full["line_count"], 3);
        assert_eq!(full["script_info"]["PlayResX"], "1920");
        assert_eq!(full["styles"].as_array().unwrap().len(), 2);
        assert_eq!(full["styles"][1]["name"], "Sign");
        assert_eq!(full["lines"].as_array().unwrap().len(), 3);
        assert_eq!(full["lines"][0]["stripped_text"], "Row 1");

        // Sliced inspection: rows 2..=2
        let sliced = inspect_file(&ass_path, Some(2), Some(2)).unwrap();
        assert_eq!(sliced["line_count"], 3);
        let rows = sliced["lines"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["row"], 2);
        assert_eq!(rows[0]["actor"], "Bob");
        assert_eq!(rows[0]["style"], "Sign");
        assert_eq!(rows[0]["text"], "Row 2");
    }

    // ========================================================================
    // 3. MCP JSON-RPC 2.0 protocol & offline tool tests
    // ========================================================================

    #[tokio::test]
    async fn mcp_protocol_initialize_ping_notifications_tools_list_and_offline_convert() {
        // Empty / invalid JSON / notifications yield None
        assert!(handle_jsonrpc_line("", None).await.is_none());
        assert!(handle_jsonrpc_line("   \r\n", None).await.is_none());
        assert!(handle_jsonrpc_line("{not valid json", None).await.is_none());
        assert!(
            handle_jsonrpc_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, None)
                .await
                .is_none()
        );
        assert!(handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":99,"method":"notifications/initialized"}"#,
            None
        )
        .await
        .is_none());

        // initialize
        let init = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            None,
        )
        .await
        .unwrap();
        assert_eq!(init["jsonrpc"], "2.0");
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(init["result"]["serverInfo"]["name"], "aegisub-mcp");
        assert_eq!(init["result"]["serverInfo"]["version"], "1.0.0");
        assert_eq!(init["result"]["capabilities"]["tools"]["listChanged"], false);

        // ping
        let ping = handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":"p1","method":"ping"}"#, None)
            .await
            .unwrap();
        assert_eq!(ping["id"], "p1");
        assert_eq!(ping["result"], json!({}));

        // unknown method -> -32601
        let err = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"nonexistent/method"}"#,
            None,
        )
        .await
        .unwrap();
        assert_eq!(err["error"]["code"], -32601);

        // tools/list -> verify ALL 15 upstream tools
        let list = handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#, None)
            .await
            .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 15);
        let tool_names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            tool_names,
            vec![
                "aegisub_status",
                "aegisub_list_lines",
                "aegisub_batch_edit",
                "aegisub_select_lines",
                "aegisub_list_styles",
                "aegisub_upsert_style",
                "aegisub_set_script_info",
                "aegisub_open_file",
                "aegisub_save_file",
                "aegisub_undo_redo",
                "aegisub_video_seek",
                "aegisub_video_capture",
                "aegisub_qa_check",
                "aegisub_ai_translate",
                "aegisub_convert_file",
            ]
        );
        for t in tools {
            assert!(t["description"].as_str().is_some_and(|s| !s.is_empty()));
            assert_eq!(t["inputSchema"]["type"], "object");
        }

        // tools/call offline aegisub_convert_file (works without any running GUI bridge!)
        let dir = tempfile::tempdir().unwrap();
        let in_lrc = dir.path().join("in.lrc");
        let out_srt = dir.path().join("out.srt");
        std::fs::write(&in_lrc, "[00:02.00]Offline MCP Line\n[00:05.00]\n").unwrap();

        let call_req = json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "aegisub_convert_file",
                "arguments": {
                    "input_path": in_lrc.to_string_lossy(),
                    "output_path": out_srt.to_string_lossy(),
                }
            }
        });
        let call_resp = handle_jsonrpc_line(&call_req.to_string(), None)
            .await
            .unwrap();
        assert_eq!(call_resp["result"]["isError"], false);
        let text = call_resp["result"]["content"][0]["text"].as_str().unwrap();
        let parsed_out: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed_out["ok"], true);
        assert_eq!(parsed_out["line_count"], 1);
        assert!(std::fs::read_to_string(&out_srt)
            .unwrap()
            .contains("Offline MCP Line"));

        // Streaming NDJSON loop via run_mcp_io
        let input_stream = concat!(
            r#"{"jsonrpc":"2.0","id":10,"method":"initialize"}"#, "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, "\n",
            r#"{"jsonrpc":"2.0","id":11,"method":"ping"}"#, "\n",
        );
        let mut out_buf = Vec::new();
        run_mcp_io(
            Cursor::new(input_stream.as_bytes()),
            &mut out_buf,
            None,
            &DiscoveryOverrides::default(),
        )
        .await
        .unwrap();
        let out_str = String::from_utf8(out_buf).unwrap();
        let out_lines: Vec<&str> = out_str.lines().collect();
        assert_eq!(out_lines.len(), 2);
        assert_eq!(
            serde_json::from_str::<Value>(out_lines[0]).unwrap()["id"],
            10
        );
        assert_eq!(
            serde_json::from_str::<Value>(out_lines[1]).unwrap()["id"],
            11
        );
    }

    // ========================================================================
    // 4. Live end-to-end MCP & CLI tests against in-process ControlBridgeServer
    // ========================================================================

    #[tokio::test]
    async fn live_end_to_end_mcp_and_cli_with_control_bridge_server() {
        let dir = tempfile::tempdir().unwrap();
        let bridge_file = dir.path().join("control_bridge.json");

        let state = Arc::new(DefaultBridgeState::default());
        let mut server = ControlBridgeServer::start(
            ControlBridgeConfig {
                preferred_port: 0,
                info_file_path: Some(bridge_file.clone()),
            },
            state,
        )
        .expect("start in-process ControlBridgeServer");

        // Verify discovery via --control-file reads the real discovery JSON written by server
        let conn = discover_bridge(&DiscoveryOverrides {
            control_file: Some(bridge_file.clone()),
            ..Default::default()
        })
        .expect("discover bridge from control_bridge.json");
        assert_eq!(conn.url, server.base_url());
        assert_eq!(conn.token, server.token());

        // Health check succeeds unauthenticated
        let client = BridgeClient::new(conn.clone()).unwrap();
        let health = client.get_health().await.unwrap();
        assert!(health.is_success());
        assert_eq!(health.json().unwrap()["ok"], true);

        // Wrong token gets HTTP 401
        let bad_client = BridgeClient::new(BridgeConnection {
            url: conn.url.clone(),
            token: "wrong-token".to_string(),
        })
        .unwrap();
        let unauth = bad_client.post_api("/api/status", &json!({})).await.unwrap();
        assert_eq!(unauth.status, 401);

        // Helper to invoke MCP tool and parse inner JSON text
        let call_mcp = |id: i64, name: &str, args: Value| {
            let conn_ref = conn.clone();
            let req = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": args }
            })
            .to_string();
            async move {
                let resp = handle_jsonrpc_line(&req, Some(&conn_ref)).await.unwrap();
                let is_err = resp["result"]["isError"].as_bool().unwrap();
                let txt = resp["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_string();
                let payload: Value = serde_json::from_str(&txt).unwrap();
                (is_err, payload)
            }
        };

        // 1. aegisub_status
        let (is_err, status) = call_mcp(1, "aegisub_status", json!({})).await;
        assert!(!is_err);
        assert_eq!(status["ok"], true);
        assert_eq!(status["app"], "Aegisub");
        assert_eq!(status["line_count"], 1);

        // 2. aegisub_batch_edit: update row 1 + insert overlapping row 2 + insert unbalanced row 3
        let (is_err, edit_res) = call_mcp(
            2,
            "aegisub_batch_edit",
            json!({
                "commit_message": "MCP test edit",
                "ops": [
                    { "op": "update", "row": 1, "start_ms": 1000, "end_ms": 4000, "text": "Hello bridge" },
                    { "op": "insert", "start_ms": 2500, "end_ms": 5000, "text": "Overlapping line" },
                    { "op": "insert", "start_ms": 6000, "end_ms": 6100, "text": "{\\i1 Unbalanced" }
                ]
            }),
        )
        .await;
        assert!(!is_err);
        assert_eq!(edit_res["ok"], true);
        assert_eq!(edit_res["updated"], 1);
        assert_eq!(edit_res["inserted"], 2);
        assert_eq!(edit_res["line_count"], 3);

        // 3. aegisub_qa_check detects overlap, too_short, and unbalanced_tags
        let (is_err, qa) = call_mcp(
            3,
            "aegisub_qa_check",
            json!({ "min_dur_ms": 500, "check_overlaps": true }),
        )
        .await;
        assert!(!is_err);
        assert_eq!(qa["ok"], true);
        let issues = qa["issues"].as_array().unwrap();
        let kinds: Vec<&str> = issues.iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert!(kinds.contains(&"overlap"));
        assert!(kinds.contains(&"too_short"));
        assert!(kinds.contains(&"unbalanced_tags"));

        // 4. aegisub_upsert_style + aegisub_list_styles
        let (is_err, upsert) = call_mcp(
            4,
            "aegisub_upsert_style",
            json!({ "name": "Karaoke", "font": "Noto Sans", "fontsize": 54.0, "bold": true }),
        )
        .await;
        assert!(!is_err);
        assert_eq!(upsert["created"], true);

        let (is_err, styles) = call_mcp(5, "aegisub_list_styles", json!({})).await;
        assert!(!is_err);
        assert_eq!(styles["styles"].as_array().unwrap().len(), 2);

        // 5. aegisub_set_script_info + aegisub_select_lines + aegisub_list_lines
        let (is_err, info_res) = call_mcp(
            6,
            "aegisub_set_script_info",
            json!({ "Title": "MCP Live Test", "PlayResX": "1920", "PlayResY": "1080" }),
        )
        .await;
        assert!(!is_err);
        assert_eq!(info_res["updated"], 3);

        let (is_err, sel_res) = call_mcp(
            7,
            "aegisub_select_lines",
            json!({ "rows": [1, 2], "active_row": 2 }),
        )
        .await;
        assert!(!is_err);
        assert_eq!(sel_res["selected_count"], 2);

        let (is_err, listed) = call_mcp(
            8,
            "aegisub_list_lines",
            json!({ "selected_only": true }),
        )
        .await;
        assert!(!is_err);
        assert_eq!(listed["matched"], 2);

        // 6. aegisub_save_file + aegisub_open_file + aegisub_undo_redo
        let saved_ass = dir.path().join("saved_from_mcp.ass");
        let (is_err, save_res) = call_mcp(
            9,
            "aegisub_save_file",
            json!({ "path": saved_ass.to_string_lossy() }),
        )
        .await;
        assert!(!is_err);
        assert_eq!(save_res["ok"], true);
        assert!(saved_ass.exists());

        let (is_err, undo_res) = call_mcp(10, "aegisub_undo_redo", json!({ "action": "undo" })).await;
        assert!(!is_err);
        assert_eq!(undo_res["undone"], true);

        let (is_err, redo_res) = call_mcp(11, "aegisub_undo_redo", json!({ "action": "redo" })).await;
        assert!(!is_err);
        assert_eq!(redo_res["redone"], true);

        // 7. Execute live CLI commands via clap Cli::try_parse_from + execute_cli
        let cli_status = Cli::try_parse_from([
            "aegisub-cli",
            "--control-file",
            bridge_file.to_str().unwrap(),
            "status",
        ])
        .unwrap();
        let out = execute_cli(cli_status).await.unwrap();
        assert_eq!(out.exit_code, 0);
        let parsed_status: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(parsed_status["script_info"]["Title"], "MCP Live Test");

        let cli_shift = Cli::try_parse_from([
            "aegisub-cli",
            "--url",
            server.base_url(),
            "--token",
            server.token(),
            "lines",
            "shift",
            "--ms",
            "-200",
            "--row",
            "1",
        ])
        .unwrap();
        let out_shift = execute_cli(cli_shift).await.unwrap();
        assert_eq!(out_shift.exit_code, 0);
        assert_eq!(
            serde_json::from_str::<Value>(&out_shift.stdout).unwrap()["shifted"],
            1
        );

        server.stop();
    }

    // ========================================================================
    // 5. CLI clap parsing coverage for all subcommands
    // ========================================================================

    #[test]
    fn clap_parses_all_subcommands_and_global_flags() {
        assert!(Cli::try_parse_from(["aegisub-cli", "mcp"]).is_ok());
        assert!(Cli::try_parse_from([
            "aegisub-cli",
            "convert",
            "in.lrc",
            "out.ass",
            "--encoding",
            "UTF-8"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "aegisub-cli",
            "inspect",
            "ep01.ass",
            "--from",
            "1",
            "--to",
            "20"
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "--url", "http://127.0.0.1:1234", "health"]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "status", "--token", "abc"]).is_ok());
        assert!(Cli::try_parse_from([
            "aegisub-cli",
            "lines",
            "list",
            "--from",
            "1",
            "--to",
            "10",
            "--style",
            "Default",
            "--search",
            "hello",
            "--selected"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "aegisub-cli",
            "lines",
            "shift",
            "--ms",
            "-500",
            "--selected"
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "lines", "edit", "--json", r#"{"ops":[]}"#]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "lines", "edit", r#"{"ops":[]}"#]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "styles", "list"]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "open", "ep01.ass"]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "save"]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "save", "out.srt"]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "undo"]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "redo"]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "seek", "--frame", "120"]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "seek", "--time-ms", "5000"]).is_ok());
        assert!(Cli::try_parse_from([
            "aegisub-cli",
            "capture",
            "--output",
            "frame.png",
            "--frame",
            "10",
            "--subs-only"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "aegisub-cli",
            "qa",
            "--max-cps",
            "20.5",
            "--min-dur",
            "400",
            "--max-dur",
            "6000"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "aegisub-cli",
            "translate",
            "--target",
            "Japanese",
            "--mode",
            "bilingual_orig_top",
            "--dry-run"
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "raw", "/api/status"]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "raw", "/api/lines/list", r#"{"limit":5}"#]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "raw", "/api/lines/list", "--json", r#"{"limit":5}"#]).is_ok());
        assert!(Cli::try_parse_from(["aegisub-cli", "raw", "/health", "--get"]).is_ok());
    }
}
