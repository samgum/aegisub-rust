"""Exercise real HEVC containers through a packaged GUI and its CLI in Xvfb."""
from pathlib import Path
from tempfile import TemporaryDirectory
import json
import os
import subprocess
import time


def command(*argv):
    return subprocess.check_output(argv, timeout=90)


def ffmpeg(*args):
    return command("ffmpeg", "-nostdin", "-loglevel", "error", *args)


def check(directory, env, name, size, matrix, transfer, primaries, container):
    path = directory / f"{name}.{container}"
    # Convert the source pattern before tagging it. Relabelling the SDR samples
    # as PQ without transforming them would send reference white to 10,000 nits.
    filters = []
    if transfer != "bt709":
        filters = ["-vf", "zscale=matrixin=709:transferin=709:primariesin=709:rangein=limited:"
                   f"matrix=2020_ncl:transfer={transfer}:primaries=2020:range=limited:npl=100,"
                   "format=yuv420p10le"]
    code = {"bt709": 1, "smpte2084": 16, "arib-std-b67": 18}[transfer]
    matrix_id = 1 if transfer == "bt709" else 9
    vui = (f"hevc_metadata=colour_primaries={matrix_id}:transfer_characteristics={code}"
           f":matrix_coefficients={matrix_id}")
    tag = ["-tag:v", "hvc1"] if container == "mp4" else []
    ffmpeg("-f", "lavfi", "-i", f"testsrc2=size={size}:rate=24", "-frames:v", "8",
           *filters, "-pix_fmt", "yuv420p10le", "-c:v", "libx265", "-preset", "ultrafast",
           "-x265-params", "pools=2:frame-threads=1:keyint=4:log-level=error",
           "-colorspace", matrix, "-color_primaries", primaries, "-color_trc", transfer,
           "-bsf:v", vui, *tag, path)
    info = json.loads(command("ffprobe", "-loglevel", "error", "-show_streams",
                              "-print_format", "json", path))["streams"][0]
    assert info["codec_name"] == "hevc" and info["pix_fmt"] == "yuv420p10le"
    assert info.get("color_transfer") == transfer, (name, info.get("color_transfer"))

    def cli(*args):
        output = subprocess.check_output(["aegisub-cli", *args], env=env, timeout=30)
        obj = json.loads(output)
        assert obj["ok"], args[0]
        return obj

    cli("open", path)
    status = cli("status")
    assert status["video_loaded"]
    w, h = status["video_width"], status["video_height"]
    assert (w, h) == ((1920, 1080) if size == "3840x2160" else (640, 360))
    samples = []
    for step, frame in enumerate([1, 6, 1]):
        assert cli("seek", "--frame", str(frame))["frame"] == frame
        dest = Path("frames", f"{name}-{step}-{frame}.png").resolve()
        shot = cli("capture", "--raw", "--output", dest)
        assert (shot["width"], shot["height"]) == (w, h)
        pixels = ffmpeg("-i", dest, "-vf", "scale=160:90", "-pix_fmt", "rgb24",
                        "-f", "rawvideo", "pipe:1")
        assert len(pixels) == 160 * 90 * 3 and max(pixels) - min(pixels) > 50
        # The test pattern contains large differently coloured bars. Require colour
        # separation across the frame rather than relying on a few edge pixels.
        vivid = sum(max(pixels[i:i+3])-min(pixels[i:i+3])>45 for i in range(0,len(pixels),3))
        assert vivid > 160 * 90 // 2, (name, "colour bars lost", vivid)
        if name == "sdr":
            # Compare independently decoded BGRA bytes, with no second YUV conversion.
            raw = ffmpeg("-i",path,"-vf",f"select=eq(n\\,{frame})","-frames:v","1","-pix_fmt","bgra","-f","rawvideo","pipe:1")
            actual = ffmpeg("-i",dest,"-pix_fmt","bgra","-f","rawvideo","pipe:1")
            assert actual == raw, f"wrong presentation timestamp at frame {frame}"
        samples.append(pixels)
    assert samples[0] == samples[2] and samples[0] != samples[1]
    print(name, transfer, size, "->", w, h, "verified distinct frames and exact reverse seek", flush=True)
    return {"fixture": name, "source": size, "transfer": transfer, "codec": info["codec_name"],
            "container": container, "preview": [w, h], "frames": [1, 6, 1]}


with TemporaryDirectory() as tmp:
    root = Path(tmp)
    discovery = root / "control_bridge.json"
    env = dict(os.environ, XDG_CONFIG_HOME=tmp, XDG_DATA_HOME=tmp, XDG_CACHE_HOME=tmp,
               XDG_STATE_HOME=tmp, AEGISUB_CONTROL_FILE=str(discovery))
    gui = subprocess.Popen(["aegisub-rust"], env=env)
    try:
        for _ in range(200):
            if discovery.is_file() and discovery.stat().st_size:
                break
            assert gui.poll() is None, "editor exited"
            time.sleep(0.1)
        assert discovery.exists(), "startup timeout"
        results = [
            check(root, env, "sdr", "640x360", "bt709", "bt709", "bt709", "mp4"),
            check(root, env, "hlg", "640x360", "bt2020nc", "arib-std-b67", "bt2020", "mkv"),
            check(root, env, "pq", "3840x2160", "bt2020nc", "smpte2084", "bt2020", "mp4"),
        ]
        Path("frames/results.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
    finally:
        gui.terminate()
        gui.wait(timeout=10)
