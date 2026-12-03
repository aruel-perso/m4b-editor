#!/usr/bin/env python3
"""Native DMG mount/install/CLI media test. Does not launch or test the GUI."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import struct
import subprocess
import tempfile
import time
import wave
from release_common import ROOT, VERSION, verify_runtime_media, verify_source_archives

spec = importlib.util.spec_from_file_location('verify',Path(__file__).with_name('verify-macos.py'))
verify = importlib.util.module_from_spec(spec); spec.loader.exec_module(verify)
def run(*args, **kwargs):
    return subprocess.run([str(a) for a in args],check=True,**kwargs)
def attach_readonly(mount, dmg):
    for attempt in range(3):
        result = subprocess.run(['hdiutil', 'attach', '-readonly', '-nobrowse',
                                 '-mountpoint', str(mount), str(dmg)],
                                capture_output=True, text=True, timeout=120)
        if result.returncode == 0:
            print(result.stdout, end='')
            return
        if 'Resource temporarily unavailable' not in result.stderr or attempt == 2:
            raise subprocess.CalledProcessError(result.returncode, result.args,
                                                output=result.stdout, stderr=result.stderr)
        print(f'Transient disk-image resource contention; retry {attempt + 1}/2', flush=True)
        time.sleep(2 ** (attempt + 1))

def arm64_binary_042(path):
    # Mirror v0.4.2:crates/desktop/src/updater.rs, including its fat header bounds.
    with path.open('rb') as binary:
        header = binary.read(4096)
    if len(header) < 8:
        return False
    if header[:4] == bytes.fromhex('cf fa ed fe'):
        return int.from_bytes(header[4:8], 'little') == 0x0100000c
    stride = {bytes.fromhex('ca fe ba be'): 20, bytes.fromhex('ca fe ba bf'): 32}.get(header[:4])
    if stride is None:
        return False
    count = int.from_bytes(header[4:8], 'big')
    if count > 64 or len(header) < 8 + count * stride:
        raise ValueError('Invalid universal binary header')
    return any(header[8 + i * stride:12 + i * stride] == bytes.fromhex('01 00 00 0c')
               for i in range(count))

def verify_042_layout(mount):
    app = mount/'M4B Editor.app'
    binaries = app/'Contents/MacOS'
    if not (binaries/'m4b-editor').is_file():
        raise ValueError('DMG missing application')
    for name in ('m4b-editor', 'm4b-editor-cli', 'ffmpeg', 'ffprobe'):
        binary = binaries/name
        if not binary.is_file():
            raise ValueError(f'Bundle missing {name}')
        if not arm64_binary_042(binary):
            raise ValueError(f'Bundle binary is not ARM64: {name}')
    return app

def verify_code_layout(app):
    binaries = app/'Contents/MacOS'
    tools = binaries/'bin'
    for directory in (binaries.parent, binaries, tools):
        assert directory.is_dir() and not directory.is_symlink(), directory
    for name in ('ffmpeg', 'ffprobe'):
        assert os.readlink(binaries/name) == f'bin/{name}'
        assert (tools/name).is_file() and not (tools/name).is_symlink()
    executables = {'m4b-editor', 'm4b-editor-cli', 'bin/ffmpeg', 'bin/ffprobe'}
    if app.name == 'm4b-Craft.app':
        executables.add('m4b-Craft')
    expected = executables | {'bin', 'ffmpeg', 'ffprobe'}
    actual = {path.relative_to(binaries).as_posix() for path in binaries.rglob('*')}
    assert actual == expected, f'Unexpected MacOS layout: extra {actual - expected}, missing {expected - actual}'
    for name in executables:
        assert arm64_binary_042(binaries/name), name

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--legacy',action='store_true')
    p.add_argument('--dmg',required=True,type=Path); p.add_argument('--scratch',required=True,type=Path)
    a = p.parse_args()
    assert os.uname().machine == 'arm64' and os.uname().sysname == 'Darwin'
    dmg = a.dmg.resolve()
    with tempfile.TemporaryDirectory(prefix='m4b-dmg-test-',dir=a.scratch) as temporary:
        work = Path(temporary); mount = work/'mounted'; mount.mkdir()
        attach_readonly(mount, dmg)
        try:
            assert (mount/'Applications').is_symlink()
            assert os.readlink(mount/'Applications') == '/Applications'
            source = mount/('m4b-Craft.app' if a.legacy else 'M4B Editor.app')
            info = plistlib.loads((source/'Contents/Info.plist').read_bytes())
            assert info['CFBundleExecutable'] == ('m4b-Craft' if a.legacy else 'm4b-editor')
            assert info['CFBundleShortVersionString'] == VERSION.split('-')[0]
            assert info['UTExportedTypeDeclarations'][0]['UTTypeTagSpecification']['public.filename-extension'] == ['m4bproj']
            resources = source/'Contents/Resources'
            verify_source_archives(resources/'source/third-party/ffmpeg')
            assert info['CFBundleIconFile'] == 'app.icns'
            assert (resources/info['CFBundleIconFile']).read_bytes() == (ROOT/'packaging/icons/app.icns').read_bytes()
            for required in ['LICENSE','THIRD-PARTY-NOTICES.txt','MEDIA-SOURCES.txt',
                             'source/Cargo.toml','source/Cargo.lock','source/scripts/build-ffmpeg-macos.sh',
                             'source/third-party/ffmpeg/COPYING.LGPLv2.1',
                             'source/third-party/ffmpeg/LICENSE.zlib',
                             'source/third-party/ffmpeg/config.mak',
                             'source/third-party/ffmpeg/zlib-config.txt']:
                assert (resources/required).is_file(), required
            assert info['CFBundleDocumentTypes'][0]['LSItemContentTypes'] == ['org.m4bcraft.project']
            assert not any(f.suffix.lower() in ('.pem','.key') for f in source.rglob('*'))
            canonical = verify_042_layout(mount)
            assert not canonical.is_symlink() and not source.is_symlink()
            verify_code_layout(canonical)
            run('codesign','--verify','--deep','--strict',canonical)
            if a.legacy:
                verify_code_layout(source)
                run('codesign','--verify','--deep','--strict',source)
            run(canonical/'Contents/MacOS/m4b-editor', '--validate-update-bundle', canonical)
            install = work/'Writable Applications'; install.mkdir()
            staged = install/canonical.name
            run('ditto',canonical,staged)
            installed = install/source.name
            if a.legacy:
                run('ditto',source,installed)
        finally:
            run('hdiutil','detach',mount)
        assert verify_042_layout(install) == staged
        verify_code_layout(staged)
        run('codesign','--verify','--deep','--strict',staged)
        verify_runtime_media(staged, 'macos-aarch64')
        if a.legacy:
            run('codesign','--verify','--deep','--strict',installed)
            verify_code_layout(installed)
        binaries = installed/'Contents/MacOS'
        for name in ['m4b-editor','m4b-editor-cli','bin/ffmpeg','bin/ffprobe']: verify.verify(binaries/name)
        if a.legacy:
            verify_runtime_media(installed, 'macos-aarch64')
        assert 'libsqlite3' in subprocess.check_output(['/usr/bin/otool', '-L', binaries/'m4b-editor'], text=True)
        assert not (binaries/'7zz').exists()
        # A system-only PATH proves installed CLI finds its bundled media tools.
        env = dict(os.environ,PATH='/usr/bin:/bin:/usr/sbin:/sbin')
        cli = binaries/'m4b-editor-cli'
        version = subprocess.check_output([str(cli),'--version'],text=True,env=env)
        assert VERSION in version
        if not a.legacy:
            portable = work/'portable'; portable.mkdir()
            run('ditto', '-x', '-k', dmg.with_suffix('.zip'), portable)
            assert not (portable/'Applications').exists()
            app = portable/'M4B Editor.app'
            run('codesign', '--verify', '--deep', '--strict', app)
            verify_source_archives(app/'Contents/Resources/source/third-party/ffmpeg')
            verify_runtime_media(app, 'macos-aarch64')
            verify_code_layout(app)
            run(app/'Contents/MacOS/m4b-editor-cli', '--version', env=env)
        for fixture in ['audio.zip', 'audio.rar']:
            archived_project = work/(fixture + '.m4bproj')
            run(cli,'new','--project',archived_project,ROOT/'tests/fixtures'/fixture,env=env)
            assert len(json.loads(archived_project.read_text())['tracks']) == 1

        track = work/'PCM é sample.wav'
        with wave.open(str(track),'wb') as output:
            output.setparams((1,2,44100,0,'NONE','not compressed'))
            output.writeframes(b''.join(struct.pack('<h', 8000 if (i//50)%2 else -8000) for i in range(44100)))
        project = work/'book.m4bproj'; book = work/'book.m4b'
        run(cli,'new','--project',project,'--title','Installed CLI smoke',track,env=env)
        for codec, extension in [('libmp3lame','mp3'),('flac','flac')]:
            encoded = work/f'codec-smoke.{extension}'
            run(binaries/'bin/ffmpeg','-v','error','-nostdin','-i',track,'-c:a',codec,encoded,env=env)
            run(binaries/'bin/ffmpeg','-v','error','-nostdin','-i',encoded,'-f','null','-',env=env)
            data = json.loads(subprocess.check_output([str(binaries/'bin/ffprobe'),'-v','error','-show_streams','-of','json',str(encoded)],env=env))
            assert data['streams'][0]['codec_name'] == extension
        run(cli,'check',project,env=env)
        run(cli,'export',project,book,env=env)
        run(cli,'probe',book,env=env)
        run(cli,'export',project,work/'vbr.m4b','--vbr','high',env=env)
        run(cli,'export',project,work/'vbr.mp3','--format','mp3','--vbr','standard',env=env)
        probe = json.loads(subprocess.check_output([str(binaries/'bin/ffprobe'),'-v','error','-show_streams','-show_chapters','-of','json',str(book)],env=env))
        assert probe['streams'][0]['codec_name'] == 'aac'
        assert probe['chapters']
        run(binaries/'bin/ffmpeg','-v','error','-i',book,'-f','null','-',env=env)
        imported = work/'imported.m4bproj'
        run(cli,'open',book,'--project',imported,env=env)
        run(cli,'export',imported,work/'reexport.m4b',env=env)
        print('PASS mounted DMG, writable app copy, installed CLI PCM/AAC export/import/re-export; GUI untested')
if __name__ == '__main__': main()
