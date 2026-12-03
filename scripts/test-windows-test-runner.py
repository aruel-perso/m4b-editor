#!/usr/bin/env python3
"""Exercise the Windows Rust test runner's staged tool search path."""
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest.mock import patch


class WindowsTestRunner(unittest.TestCase):
    def test_bare_media_commands_search_the_staged_bin_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            media = root / 'media'
            media.mkdir()
            for name in ('ffmpeg.exe', 'ffprobe.exe'):
                (media / name).write_text(name)
            fixtures = root / 'source/tests/fixtures'
            fixtures.mkdir(parents=True)
            (fixtures / 'manifest.json').write_text('{"files":[]}')
            test_exe = root / 'ffmpeg-test.exe'
            test_exe.touch()
            messages = root / 'cargo.json'
            messages.write_text(json.dumps({
                'reason': 'compiler-artifact', 'profile': {'test': True},
                'executable': str(test_exe),
            }))
            runner = Path(__file__).with_name('verify-windows-tests.py')
            invocations = []

            def run(command, **kwargs):
                if '-k' in command:
                    return
                invocations.append(command)
                env = kwargs['env']
                self.assertEqual(env['WINEPATH'], 'Z:' + str(kwargs['cwd'] / 'bin').replace('/', '\\'))
                for name in ('ffmpeg.exe', 'ffprobe.exe'):
                    self.assertEqual((kwargs['cwd'] / 'bin' / name).read_text(), name)

            argv = [str(runner), str(messages), '--media', str(media), '--fixtures', str(fixtures)]
            with patch.dict(os.environ, TMPDIR=directory), patch.object(sys, 'argv', argv):
                with patch('subprocess.run', side_effect=run):
                    runpy.run_path(str(runner), run_name='__main__')
            self.assertEqual(len(invocations), 1)


if __name__ == '__main__':
    unittest.main()
