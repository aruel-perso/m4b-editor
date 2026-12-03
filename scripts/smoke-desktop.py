#!/usr/bin/env python3
"""Linux startup smoke. Run: xvfb-run -a python3 scripts/smoke-desktop.py
Requires xdotool; no user state or media is modified. Not an interactive UI test.
"""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time

binary = Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/m4b-editor').resolve()
with tempfile.TemporaryDirectory(prefix='m4b-ui-smoke-') as state:
    env = os.environ.copy()
    env.update(XDG_STATE_HOME=state, XDG_CONFIG_HOME=state,
               XDG_CACHE_HOME=state, XDG_RUNTIME_DIR=state, LIBGL_ALWAYS_SOFTWARE='1')
    app_state = Path(state)/'m4b-editor'
    app_state.mkdir()
    legacy = app_state/'preferences.json'
    original = b'{"language":"fr","sidebar":240,"prerelease":false}'
    legacy.write_bytes(original)
    with tempfile.TemporaryFile() as log:
        app = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=log)
        try:
            window = None
            for _ in range(100):
                if app.poll() is not None:
                    log.seek(0)
                    raise AssertionError(f'Desktop exited {app.returncode}: {log.read().decode(errors="replace")}')
                result = subprocess.run(['xdotool', 'search', '--onlyvisible', '--name', '^M4B Editor [0-9]'],
                                        env=env, capture_output=True, text=True, timeout=2)
                if result.returncode == 0:
                    window = result.stdout.strip()
                    break
                time.sleep(.1)
            assert window, 'No visible M4B Editor window within 10 seconds'
            time.sleep(2)
            log_file = app_state/'log/diagnostic-0.log'
            assert 'application_start version=' in log_file.read_text()
            assert app.poll() is None, 'Desktop exited after window creation'
            database = app_state/'state.sqlite3'
            with sqlite3.connect(database.as_uri()+'?mode=ro', uri=True) as db:
                assert db.execute('PRAGMA user_version').fetchone() == (1,)
                assert {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")} == {
                    'preferences', 'recent', 'listening'
                }
                preferences = json.loads(db.execute('SELECT payload FROM preferences WHERE id=1').fetchone()[0])
                assert preferences['language'] == 'fr' and preferences['sidebar'] == 240
            assert legacy.read_bytes() == original
            print('PASS Linux desktop startup, visible window, log and SQLite migration under Xvfb/software OpenGL')
            print('This smoke intentionally terminates the app; it does not test editor interaction or normal close.')
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait(timeout=5)
