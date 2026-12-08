#!/usr/bin/env python3
"""Exercise the Windows Rust test runner's staging and timeout options."""
from contextlib import redirect_stderr
import io
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest.mock import patch


class WindowsTestRunner(unittest.TestCase):
    def setUp(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        root = Path(directory)
        self.media = root / 'media'
        self.media.mkdir()
        for name in ('ffmpeg.exe', 'ffprobe.exe'):
            (self.media / name).write_text(name)
        fixtures = root / 'source/tests/fixtures'
        fixtures.mkdir(parents=True)
        (fixtures / 'manifest.json').write_text('{"files":[]}')
        messages = root / 'cargo.json'
        artifacts = []
        for name in ('ffmpeg-test.exe', 'core-test.exe'):
            test_exe = root / name
            test_exe.touch()
            artifacts.append(json.dumps({
                'reason': 'compiler-artifact', 'profile': {'test': True},
                'executable': str(test_exe),
            }))
        messages.write_text('\n'.join(artifacts))
        self.runner = Path(__file__).with_name('verify-windows-tests.py')
        self.argv = [
            str(self.runner), str(messages), '--media', str(self.media),
            '--fixtures', str(fixtures),
        ]
        self.enterContext(patch.dict(os.environ, TMPDIR=directory))

    def run_runner(self, *options):
        with patch.object(sys, 'argv', [*self.argv, *options]):
            runpy.run_path(str(self.runner), run_name='__main__')

    @patch('subprocess.run')
    def test_bare_media_commands_search_the_staged_bin_directory(self, run):
        def check_staged_bin(command, **kwargs):
            if '-k' in command:
                return
            staged_bin = kwargs['cwd'] / 'bin'
            self.assertEqual(kwargs['env']['WINEPATH'], 'Z:' + str(staged_bin).replace('/', '\\'))
            for name in ('ffmpeg.exe', 'ffprobe.exe'):
                self.assertEqual((staged_bin / name).read_text(), name)

        run.side_effect = check_staged_bin
        self.run_runner()
        self.assertEqual(run.call_count, 3)

    def test_ffmpeg_timeout_leaves_other_test_timeout_unchanged(self):
        for options, expected_timeout in (
            ((), 600),
            (('--ffmpeg-timeout-seconds', '900'), 900),
            (('--ffmpeg-timeout-seconds', '1'), 1),
            (('--ffmpeg-timeout-seconds', '3600'), 3600),
        ):
            with self.subTest(options=options), patch('subprocess.run') as run:
                self.run_runner(*options)
                timeouts = {
                    Path(call.args[0][1]).name: call.kwargs['timeout']
                    for call in run.call_args_list
                    if call.args[0][1] != '-k'
                }
                self.assertEqual(timeouts, {'ffmpeg-test.exe': expected_timeout, 'core-test.exe': 180})

    def test_rejects_invalid_ffmpeg_timeouts(self):
        for value in ('-1', '0', '3601', '1.5', 'invalid'):
            with self.subTest(value=value), patch('subprocess.run') as run:
                stderr = io.StringIO()
                with redirect_stderr(stderr), self.assertRaises(SystemExit) as error:
                    self.run_runner('--ffmpeg-timeout-seconds', value)
                self.assertEqual(error.exception.code, 2)
                self.assertIn('--ffmpeg-timeout-seconds: expected an integer from 1 to 3600',
                              stderr.getvalue())
                run.assert_not_called()


if __name__ == '__main__':
    unittest.main()
