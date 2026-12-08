#!/usr/bin/env python3
"""Run actual Windows Rust tests with the bundled media tools and staged fixtures."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def ffmpeg_timeout_seconds(value):
    try:
        seconds = int(value)
    except ValueError:
        raise argparse.ArgumentTypeError('expected an integer from 1 to 3600') from None
    if not 1 <= seconds <= 3600:
        raise argparse.ArgumentTypeError('expected an integer from 1 to 3600')
    return seconds


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('cargo_json', type=Path)
parser.add_argument('--media', type=Path)
parser.add_argument('--fixtures', type=Path)
parser.add_argument('--test-filter', help='Optional Rust test-name filter for focused verification')
parser.add_argument(
    '--ffmpeg-timeout-seconds', type=ffmpeg_timeout_seconds, default=600,
    help='Timeout for each FFmpeg test executable in seconds (1–3600, default: %(default)s)',
)
args = parser.parse_args()
root = Path(__file__).resolve().parents[1]
media = (args.media or root/'vendor/windows-media').resolve()
fixtures = (args.fixtures or root/'tests/fixtures').resolve()
scratch = Path(os.environ.get('TMPDIR', str(Path.home()/'.hermes/cache/scratch')))
scratch.mkdir(parents=True, exist_ok=True)
executables = []
for line in args.cargo_json.read_text().splitlines():
    message = json.loads(line)
    if message.get('reason') == 'compiler-artifact' and message.get('profile', {}).get('test') and message.get('executable'):
        executable = Path(message['executable']).resolve()
        if executable not in executables: executables.append(executable)
assert executables, 'No test artifacts found'
wine = shutil.which('wine64') or '/usr/lib/wine/wine64'
server = shutil.which('wineserver') or '/usr/lib/wine/wineserver64'
with tempfile.TemporaryDirectory(prefix='m4b-editor-windows-tests-', dir=scratch) as temporary:
    temp = Path(temporary)
    (temp/'bin').mkdir()
    for name in ['ffmpeg.exe','ffprobe.exe']:
        shutil.copy2(media/name,temp/'bin'/name)
    staged_fixtures = temp/'source/tests/fixtures'
    shutil.copytree(fixtures, staged_fixtures)
    # The frozen corpus also references the pre-existing MP3 regression outside
    # tests/fixtures. Preserve manifest-relative layout rather than omitting it.
    for entry in json.loads((fixtures/'manifest.json').read_text())['files']:
        source = (fixtures/entry['path']).resolve()
        source.relative_to(fixtures.parents[1])
        target = (staged_fixtures/entry['path']).resolve()
        target.relative_to(temp/'source')
        if not target.exists():
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, target)
    def windows(path): return 'Z:'+str(path).replace('/','\\')
    runtime = temp/'runtime'; runtime.mkdir(mode=0o700)
    env = dict(os.environ,WINEDEBUG='-all',WINEPREFIX=str(temp/'prefix'),
               XDG_RUNTIME_DIR=str(runtime),WINEPATH=windows(temp/'bin'),
               M4B_EDITOR_TEST_FIXTURES=windows(staged_fixtures), M4B_EDITOR_TEST_WINE="1")
    try:
        for executable in executables:
            copied = temp/executable.name
            shutil.copy2(executable,copied)
            print('RUN Windows:',executable.name,flush=True)
            command = [wine,str(copied),'--nocapture','--test-threads=1']
            if args.test_filter: command.append(args.test_filter)
            # The FFmpeg integration suite decodes a 17-hour synthetic AAC stream.
            timeout = args.ffmpeg_timeout_seconds if executable.name.startswith('ffmpeg-') else 180
            subprocess.run(command, cwd=temp,env=env,timeout=timeout,check=True)
        print(f'PASS {len(executables)} Windows Rust test executables with bundled FFmpeg/ffprobe and staged fixtures',flush=True)
    finally:
        subprocess.run([server,'-k'],env=env,timeout=20,check=False)
