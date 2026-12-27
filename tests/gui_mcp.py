"""Release GUI -> authenticated bridge -> CLI MCP integration, in a disposable CI profile."""
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time


class LocalTranslation(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == "/v1/chat/completions"
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        batch = json.loads(body['messages'][-1]['content'].splitlines()[-1])
        output = {"items": [{"id": item["id"], "text": "字幕 · " + item["text"]} for item in batch]}
        content = json.dumps({"choices": [{"message": {"role": "assistant", "content": json.dumps(output)}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(content)))
        self.end_headers()
        self.wfile.write(content)


def verify(client, root, video):
    request_id = 0
    called = set()

    def rpc(method, **params):
        nonlocal request_id
        request_id += 1
        data = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}
        client.stdin.write(json.dumps(data) + "\n")
        client.stdin.flush()
        response = json.loads(client.stdout.readline())
        assert response["id"] == request_id and "result" in response, method
        return response["result"]

    def call(tool, **args):
        name = "aegisub_" + tool
        result = rpc("tools/call", name=name, arguments=args)
        if result.get("isError"):
            raise AssertionError(f"{name} failed")
        data = json.loads(result["content"][0]["text"])
        assert data.get("ok", True), name
        called.add(name)
        print("PASS", name, flush=True)
        return data

    rpc("initialize", protocolVersion="2024-11-05", capabilities={}, clientInfo={"name":"gui-test","version":"1"})
    advertised = {t["name"] for t in rpc("tools/list")["tools"]}
    assert len(advertised) == 15
    sample = Path("assets/samples/harbour.ass").resolve()
    call("open_file", path=str(sample))
    assert call("status")["line_count"] == 15
    call("select_lines", rows=[1], active_row=1)
    before = call("list_lines", limit=1)["lines"][0]["text"]
    assert "渡船" in before
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), LocalTranslation) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        result = call("ai_translate", selected_only=True, dry_run=True, target_language="Chinese",
                      model="ci", base_url=f"http://127.0.0.1:{server.server_port}/v1")
        assert result["translated_count"] == 1
        assert r"\pos" in result["results"][0]["translation"]
        server.shutdown()
    assert call("list_lines", limit=1)["lines"][0]["text"] == before
    call("batch_edit", ops=[{"op": "update", "row": 1, "text": "测试 · 変更"}])
    assert call("undo_redo", action="undo")["undone"]
    assert call("undo_redo", action="redo")["redone"]
    assert call("list_lines", limit=1)["lines"][0]["text"] == "测试 · 変更"
    call("upsert_style", name="CI", font="Noto Sans CJK SC", fontsize=44)
    assert any(st["name"] == "CI" for st in call("list_styles")["styles"])
    call("set_script_info", Title="Local integration")
    assert "issues" in call("qa_check")
    output = root / "字幕.ass"
    call("save_file", path=str(output))
    assert "测试 · 変更" in output.read_text(encoding="utf-8-sig")
    srt = root / "字幕.srt"
    call("convert_file", input_path=str(output), output_path=str(srt))
    assert "测试 · 変更" in srt.read_text(encoding="utf-8-sig")
    call("open_file", path=str(video))
    assert call("video_seek", frame=24)["frame"] == 24
    image = root / "frame.png"
    assert call("video_capture", output_path=str(image))["width"] == 1920
    assert image.read_bytes()[:8] == b"\x89PNG\r\n\x1a\n"
    assert called == advertised


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    info = root / "control_bridge.json"
    env = dict(os.environ, AEGISUB_CONTROL_FILE=str(info), XDG_CONFIG_HOME=tmp,
               XDG_DATA_HOME=tmp, XDG_STATE_HOME=tmp, XDG_CACHE_HOME=tmp)
    gui = subprocess.Popen(["target/release/aegisub-rust"], env=env)
    try:
        for _ in range(200):
            if info.exists() and info.stat().st_size:
                break
            assert gui.poll() is None, "GUI terminated before bridge discovery"
            time.sleep(0.1)
        assert info.exists(), "bridge discovery timed out"
        with subprocess.Popen(["target/release/aegisub-cli", "--control-file", str(info), "mcp"],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, text=True) as client:
            try:
                verify(client, root, Path(sys.argv[1]).resolve())
            finally:
                client.stdin.close()
    finally:
        gui.terminate()
        gui.wait(timeout=10)
