#!/usr/bin/env python3
"""Exercise the installed and portable Linux payloads after CI installs the DEB."""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path
from release_common import ROOT, VERSION, verify_runtime_media, verify_source_archives


def exercise(payload, cli, work):
    for name in ('m4b-editor', 'm4b-editor-cli', 'bin/ffmpeg', 'bin/ffprobe'):
        assert os.access(payload/name, os.X_OK), name
    verify_runtime_media(payload, 'linux-x86_64')
    assert (payload/'THIRD-PARTY-NOTICES.txt').is_file()
    assert (payload/'source/Cargo.lock').is_file()
    verify_source_archives(payload/'source/third-party/ffmpeg')
    env = dict(os.environ, PATH=str(work/'no-path-tools'))

    def run(*args, **kwargs):
        return subprocess.check_output([str(cli), *map(str, args)], env=env, **kwargs)

    assert VERSION in run('--version', text=True)
    project = work/'fixture.m4bproj'
    book = work/'fixture.m4b'
    run('new', '--project', project, ROOT/'tests/fixtures/audio.zip')
    run('check', project)
    run('export', project, book)
    run('probe', book)
    run('export', project, work/'vbr.m4b', '--vbr', 'high')
    run('export', project, work/'vbr.mp3', '--format', 'mp3', '--vbr', 'standard')
    assert book.stat().st_size > 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--deb', required=True, type=Path)
    parser.add_argument('--scratch', required=True, type=Path)
    parser.add_argument('--root', type=Path, default=Path('/'), help='Installed root or extracted DEB prefix')
    args = parser.parse_args()
    info = subprocess.check_output(['dpkg-deb', '-f', args.deb, 'Architecture'], text=True)
    assert info.strip() == 'amd64'
    assert 'libsqlite3-0' in subprocess.check_output(['dpkg-deb', '-f', args.deb, 'Depends'], text=True)
    assert (args.root/'usr/share/applications/m4b-editor.desktop').is_file()
    assert (args.root/'usr/share/pixmaps/m4b-editor.png').is_file()
    with tempfile.TemporaryDirectory(prefix='m4b-linux-test-', dir=args.scratch) as temporary:
        work = Path(temporary)
        installed = work/'installed'
        installed.mkdir()
        exercise(args.root/'usr/lib/m4b-editor', args.root/'usr/bin/m4b-editor-cli', installed)
        portable = work/'portable'
        subprocess.run(['unzip', '-q', args.deb.with_suffix('.zip'), '-d', portable], check=True)
        exercise(portable, portable/'m4b-editor-cli', portable)
    layout = 'installed' if args.root == Path('/') else 'extracted DEB'
    print(f'PASS Linux {layout} and portable ZIP: bundled media tools, archive import and AAC/MP3 export')


if __name__ == '__main__':
    main()
