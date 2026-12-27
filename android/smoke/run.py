"""Run on the throwaway Android emulator in android-smoke.yml only."""
import re
import subprocess
import time
import xml.etree.ElementTree as ET
from pathlib import Path

PACKAGE = 'org.sgmy.aegisub.test'
IME = PACKAGE + '/org.sgmy.aegisub.SmokeIme'
OUT = Path('android-smoke-output')
OUT.mkdir(exist_ok=True)


def run(*args):
    return subprocess.check_output(args, timeout=45)


def adb(*args):
    return run('adb', *args).decode('utf-8', 'replace').strip()


def shell(*args):
    return adb('shell', *args)


def screen(name):
    data = run('adb', 'exec-out', 'screencap', '-p')
    assert data.startswith(b'\x89PNG') and len(data) > 5000
    (OUT / (name + '.png')).write_bytes(data)


def markers():
    return adb('logcat', '-d', '-v', 'raw', '-s', 'AegisubSmoke:I')


def visible_controls():
    # Keep the UI dump out of Downloads and DocumentsUI's recent files.
    try:
        shell('uiautomator', 'dump', '/data/local/tmp/aegisub-picker.xml')
        return ET.fromstring(shell('cat', '/data/local/tmp/aegisub-picker.xml'))
    except (ET.ParseError, subprocess.CalledProcessError):
        return ET.Element('hierarchy')


def tap_control(node):
    x0, y0, x1, y1 = map(int, re.findall(r'\d+', node.get('bounds')))
    shell('input', 'tap', str((x0 + x1) // 2), str((y0 + y1) // 2))


def launcher_blocked(root):
    # The emulator launcher can stall during cold boot. Leave errors from
    # the app, DocumentsUI, the IME or any unrelated process untouched.
    labels = {node.get('text', '') for node in root.iter('node')}
    launchers = ('Pixel Launcher', 'Launcher3', 'Quickstep', 'Android Launcher')
    if not any(text.startswith(launchers) and 'responding' in text for text in labels):
        return False
    for node in root.iter('node'):
        if node.get('text') == 'Wait':
            print('Waiting for the emulator launcher to recover', flush=True)
            tap_control(node)
            time.sleep(1.0)
            return True
    raise RuntimeError('Launcher ANR is blocking the emulator')


def wait(marker, timeout=60, retry_tap=None):
    until = time.monotonic() + timeout
    check_after = time.monotonic() + 2
    while time.monotonic() < until:
        for line in markers().splitlines():
            if line.startswith(marker):
                print(line, flush=True)
                return line
        if time.monotonic() > check_after:
            if launcher_blocked(visible_controls()) and retry_tap is not None:
                shell('input', 'tap', *retry_tap)
            check_after = time.monotonic() + 2
        time.sleep(0.35)
    raise TimeoutError(f'Missing {marker}')


def choose(name):
    """Use real DocumentsUI controls, including its Downloads drawer."""
    time.sleep(1.5)
    stable_downloads = None
    for _ in range(18):
        root = visible_controls()
        if launcher_blocked(root):
            continue
        matches = {}
        # Recent and Downloads also contain filter chips labelled Images and
        # Audio. Identify the actual file list by its accessibility container.
        entries = {
            item for view in root.iter('node')
            if view.get('resource-id', '').endswith(':id/dir_list')
            for item in view.iter('node')
        }
        drawer_open = any(
            node not in entries and node.get('text') == 'Downloads'
            and node.get('resource-id', '').endswith(':id/title')
            for node in root.iter('node')
        )
        for node in root.iter('node'):
            label = node.get('text') or node.get('content-desc') or ''
            if not node.get('package', '').endswith('.documentsui'):
                continue
            if (not drawer_open and node in entries and node.get('text') == name
                    and node.get('resource-id') == 'android:id/title' and node.get('enabled') == 'true'):
                matches['file'] = node
            if (drawer_open and node not in entries and node.get('text') == 'Downloads'
                    and node.get('resource-id', '').endswith(':id/title')):
                matches['Downloads'] = node
            if not drawer_open and label in ('Show roots', 'Open navigation drawer', 'Show navigation drawer'):
                matches['drawer'] = node
        if 'Downloads' in matches and matches['Downloads'].get('bounds') != stable_downloads:
            # Providers may insert extra roots after the first layout, moving
            # Downloads away from an old coordinate just before the tap.
            stable_downloads = matches['Downloads'].get('bounds')
            time.sleep(0.6)
            continue
        for action in ['file', 'Downloads', 'drawer']:
            if action not in matches:
                continue
            print('DocumentsUI:', action, matches[action].get('text'), flush=True)
            tap_control(matches[action])
            if action == 'file':
                return
            stable_downloads = None
            break
        time.sleep(1.2)
    ET.ElementTree(root).write(OUT / 'picker.xml', encoding='utf-8')
    raise RuntimeError('Document picker did not expose ' + name)


def main():
    assert adb('get-state') == 'device'
    assert shell('getprop', 'ro.kernel.qemu') == '1', 'Use an emulator only'
    apk, = Path('dist').glob('*-android-x86_64.apk')
    print(adb('install', str(apk)))
    shell('settings', 'put', 'secure', 'show_ime_with_hard_keyboard', '1')
    shell('ime', 'enable', IME)
    fixture = OUT / 'AegisubSample.ass'
    fixture.write_text(
        '[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 360\n'
        '[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n'
        'Dialogue: 0,0:00:00.00,0:00:10.00,Default,,0,0,0,,字幕验证 繁體 かな Android\n',
        encoding='utf-8')
    movie = Path('AegisubClip.mp4')
    run('ffmpeg', '-loglevel', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=24',
        '-t', '2', '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-y', str(movie))
    for path in [fixture, movie]:
        dest = '/sdcard/Download/' + path.name
        adb('push', str(path), dest)
        shell('am', 'broadcast', '-a', 'android.intent.action.MEDIA_SCANNER_SCAN_FILE',
              '-d', 'file://' + dest)
    adb('logcat', '-c')
    print(shell('am', 'start', '-W', '-n', PACKAGE + '/org.sgmy.aegisub.MainActivity'))
    wait('START')
    choose(fixture.name)
    wait('SAF_OPEN')
    _, x, y = wait('EDITOR').split()
    time.sleep(1)
    launcher_blocked(visible_controls())
    screen('01-edit')
    shell('input', 'tap', x, y)
    wait('FOCUSED', retry_tap=(x, y))
    # GameActivity creates an input connection before egui has a text focus.
    # Switch to the test IME only once the real field has accepted the tap.
    shell('ime', 'set', IME)
    assert 'SmokeIme' in shell('settings', 'get', 'secure', 'default_input_method')
    wait('IME_COMMIT')
    wait('SAF_SAVE')
    saved = shell('cat', '/sdcard/Download/' + fixture.name)
    assert '输入成功' in saved and 'shuru' not in saved
    assert saved.count('输入成功') == 1
    assert '字幕验证 繁體 かな Android' in saved.replace('输入成功', '')
    (OUT / 'saved.ass').write_text(saved, encoding='utf-8')
    time.sleep(1)
    screen('02-grid')
    wait('AUDIO_HEAD')
    time.sleep(1)
    screen('03-audio')
    time.sleep(3.5)
    choose(movie.name)
    wait('KEYFRAME_INDEX')
    wait('VIDEO_FRAME')
    time.sleep(1)
    screen('04-video')
    assert shell('pidof', PACKAGE)
    print('Android emulator acceptance passed')


try:
    main()
except Exception:
    screen('failure')
    # Retain crash diagnostics only from this clean CI system.
    print(adb('logcat', '-b', 'crash', '-d', '-t', '80'))
    raise
finally:
    (OUT / 'markers.txt').write_text(markers(), encoding='utf-8')
