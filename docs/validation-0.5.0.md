# M4B Editor 0.5.0 local validation

## Implementation

- Windows MSI and ZIP, macOS DMG and ZIP, and Linux DEB and ZIP put
  FFmpeg/ffprobe under `bin/` relative to the application executables. Package
  scripts verify the cache manifest and pinned FFmpeg 8.0.1, zlib 1.3.1 and
  LAME 3.100 sources. They include the corresponding recipes, configuration and
  licenses. Each payload has a binary `bin/SHA256SUMS`, written after signing
  the individual tools on macOS. Runtime discovery prefers a complete `bin/`
  pair, accepts the historical adjacent pair, and supports development PATH.
- SQLite schema 1 stores settings, ordered recents and listening cursors.
  It lives at `%LOCALAPPDATA%/m4b-editor/state.sqlite3` on Windows and under
  `${XDG_STATE_HOME:-$HOME/.local/state}/m4b-editor/` on Linux and macOS.
  Installed and portable builds use the same per-user location.
  Migration prefers canonical `preferences.json`, then the historical
  `m4b-Craft/preferences.json`. Migration commits the schema and data in one
  transaction, preserving the source files as rollback backups. A bad legacy
  file or unknown schema is preserved and reported. Recents have their own
  table and 20-entry cap. A temporary SQLite lock at startup triggers bounded
  reconnect attempts. Retained legacy preferences, when readable, supply the
  temporary UI settings. Once the database is available, the app restores its
  stored values and merges pending edits. Settings writes merge only fields
  changed in the current process into the latest committed row. Recents and
  cursor updates use their own tables. The existing version 1 project JSON and
  recovery lifecycle still manage project data and unsaved changes.
- Metadata offers an explicit online lookup dialog. Editable title and author
  fields go to Open Library only when Search is pressed. A selected work
  previews the title and first author. Applying fills empty fields only.
  The selected cover ID can be previewed independently, and cover replacement
  requires confirmation of reuse permission. The downloaded still image is
  decoded off the UI thread with a fixed image demuxer, then a bounded PNG is
  saved to the project asset directory or per-user storage for an unsaved book.
  The project's normal portable copy gathers the asset. HTTPS GETs use fixed
  Open Library hosts. Catalog requests stop at redirects. Cover requests can
  follow up to three HTTPS redirects to the provider's Internet Archive storage
  domains. The connection timeout is 4 seconds, the request timeout is 12
  seconds and the response caps are 256 KiB for JSON and 4 MiB for images.
  The client spaces lookup starts by at least one second. Results and previews are cached for the
  current lookup. A failed cover request is shown only for a result with the
  requested cover ID. Media, existing artwork, paths and logs stay local.
  Reviewed the [API usage and limits](https://openlibrary.org/developers/api),
  [Search API](https://openlibrary.org/dev/docs/api/search),
  [catalog data terms](https://openlibrary.org/help/faq/using) and
  [Covers API usage guidelines](https://openlibrary.org/dev/docs/api/covers),
  and [cover storage redirect implementation](https://github.com/internetarchive/openlibrary/blob/master/openlibrary/coverstore/code.py).
  Open Library results are work-level catalog records and may represent a
  different edition. Cover access does not grant rights to reuse artwork.
- The Listen screen works with imported standalone M4B and a project's
  supported audio tracks and selected streams. It displays cover or fallback,
  play/pause/resume, book-wide seek, and chapter jumps. Playback continues across
  tracks and stops at the book end. The saved cursor reflects audio track
  order, source identity and stream selection, independently of metadata edits.
  A saved project and a standalone M4B can have separate positions. Resume is
  checked every five seconds during playback and saved on navigation, seek,
  pause and exit when a persistent book key is available. Unsaved multi-track
  projects keep the cursor in memory during navigation within the current
  project. Save As transfers a known cursor, including zero. Seeks during
  playback startup follow the latest play/pause request. Playback transport
  and updater transitions use localized text labels.
- AAC and MP3 support optional VBR Standard and High presets. AAC passes
  `-q:a 1` or `-q:a 2`. libmp3lame uses `-q:a 4` or `-q:a 2`.
  Selecting AAC VBR explicitly re-encodes an AAC source. Existing settings
  still default to 160 kb/s and allow lossless AAC remux. FLAC is lossless.
  `m4b-editor-cli export ... --vbr standard|high` selects a preset for one
  export. Old projects omit the optional quality field.
- Export shows overall elapsed time and phase rows for preparation, encoding,
  finalization and verification. Encoding and verification estimates use
  smoothed progress after warm-up. Preparation measures elapsed time and
  shows remaining time as unknown because decode progress excludes probes and
  timeline rebuild work. Future phases show pending remaining times. The terminal dialog preserves measured durations for
  success, cancellation and failure. Finalization includes output checks and
  publishing on either side of verification.

## Original verification

Ran from the workspace root with `TMPDIR=/root/.hermes/cache/scratch` and
`CARGO_BUILD_JOBS=1`. In the commands below, `run="$TMPDIR/m4b-050"` and
the pinned Linux tools are first on `PATH` for the Rust media tests.

| Command | Result | Evidence in `$run` |
| --- | --- | --- |
| `TAR_OPTIONS=--no-same-owner bash scripts/build-ffmpeg-unix.sh linux "$run/sources/ffmpeg-8.0.1.tar.xz" "$run/sources/zlib-1.3.1.tar.gz" "$run/sources/lame-3.100.tar.gz"` | Built FFmpeg and ffprobe 8.0.1 with static pinned zlib and LAME, one make job | `media-linux.log` |
| `python3 scripts/release_common.py --media vendor/linux-media --platform linux-x86_64` | Exact Linux media cache and pinned source checks passed | `media-linux-verify.log` |
| `python3 scripts/release_common.py --media "$run/windows-media" --platform windows-x86_64` | Exact Windows cache from the checksum-verified historical ZIP and its matching source archive passed | `windows-media-verify.log` |
| `cargo fmt --all -- --check` and `git diff --check` | Passed | Workspace |
| `cargo clippy --workspace --all-targets --locked --offline -- -D warnings` | Passed | `clippy-final.log` |
| `cargo test --workspace --locked --offline -- --test-threads=1` | 101 passed, one opt-in test ignored. Included the full 62,000-second remux verification, offline lookup/cover decode, database reopen, recovery and headless FR/EN rendering | `workspace-tests-final.log` |
| `cargo test --locked --offline -p m4b-editor-core --test ffmpeg vbr_export_probes_aac_reencode_and_mp3 -- --exact --nocapture` | Passed. Output probing verified AAC and MP3, duration and chapters | `vbr-real.log` |
| `cargo test --locked --offline -p m4b-editor-core --test ffmpeg long_form_export_lifecycle -- --ignored --nocapture` | Passed in 67.12 seconds. It exported 15 minutes of synthetic audio, verified the output and tested cancellation rollback | `long-form.log` |
| `python3 scripts/generate-fixtures.py --check` | Verified 21 fixture hashes | `fixtures.log` |
| `python3 scripts/test-source-fetch.py` | 4 passed | `test-source-fetch.log` |
| `python3 scripts/test-release.py --scratch "$run"` | 21 passed, compiled MSI table test skipped because WiX/MSI tools are unavailable | `test-release.log` |
| `python3 -m compileall -q scripts` and `for script in scripts/*.sh; do bash -n "$script"; done` | Passed | Workspace |

The first parallel workspace run used the host media tools. The diagnostic
rotation test hit a transient nonblocking file-lock error on that run. The
serial run with the pinned media tools passed that test and the rest of the
workspace. The first Linux media build extracted the pinned archive as root
and hit a sandbox ownership error. Setting `TAR_OPTIONS=--no-same-owner`
resolved it with the same source archives and hashes.

The scratch phase probe uses the production `Timing` type and core export
events. It generated two public synthetic FLAC tones totaling four minutes.
Every export passed the core full decode and an independent ffprobe readback.
The raw probe source, binary, logs and synthetic output files are under
`$run`. Run `PATH="$PWD/vendor/linux-media:$PATH" "$run/phase-probe"
"$run/phase-audio"` in a directory containing the two input tones and no
existing output files.

| Output | Audio duration | Bytes | Preparation | Encoding | Finalization | Verification | Overall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| AAC VBR High | 240,000 ms | 5,773,368 | 2.797 s | 14.403 s | 0.070 s | 2.100 s | 19.370 s |
| AAC remux | 240,000 ms | 5,773,368 | 0.023 s | 0.340 s | 0.044 s | 1.575 s | 1.982 s |
| MP3 VBR Standard | 240,000 ms | 1,066,134 | 1.603 s | 14.329 s | 0.042 s | 0.946 s | 16.920 s |

The AAC remux finished before an encoding estimate was available. AAC VBR
first estimated encoding after it had measured encoding progress. See
`phase-probe.log` for the individual estimate samples.

## Original cross-build and package checks

| Command | Result | Evidence in `$run` |
| --- | --- | --- |
| `cargo build --workspace --release --locked --offline --target x86_64-unknown-linux-gnu` | Passed. The desktop ELF links `libsqlite3.so.0` | `build-linux.log` |
| `cargo build --workspace --release --locked --offline --target x86_64-pc-windows-gnu` | Passed | `build-windows-final.log` |
| `CARGO_NET_OFFLINE=true python3 scripts/package-linux.py --out "$run/linux" --scratch "$run"` | Built the DEB and portable ZIP. Version 0.5.0, amd64, with a `libsqlite3-0` dependency | `package-linux.log`, `package-hashes.log` |
| `dpkg-deb -x "$run/linux/M4B-Editor-0.5.0-linux-x86_64.deb" "$run/linux-deb-root"` | Extracted a test prefix for the DEB | `linux-deb-root/` |
| `python3 scripts/test-linux-release.py --deb "$run/linux/M4B-Editor-0.5.0-linux-x86_64.deb" --root "$run/linux-deb-root" --scratch "$run"` | Passed both layouts with an empty tool PATH. Verified bin hashes, source pins, synthetic archive import, AAC export, AAC VBR and MP3 VBR | `linux-packages.log` |
| `xvfb-run -a -e "$run/xvfb.log" python3 scripts/smoke-desktop.py "$run/linux-deb-root/usr/lib/m4b-editor/m4b-editor"` | Blocked at X display creation, before the GUI and SQLite migration smoke assertions | `xvfb.log`, `linux-xvfb.log` |
| `python3 "$run/check-windows-payload.py"` | Passed. Used the production payload staging and WiX functions, verified PE architecture, the Windows ZIP and pinned-source and binary checksums, and checked WiX `bin/` entries | `windows-payload.log`, `windows/M4B-Editor.wxs`, `windows/M4B-Editor-0.5.0-windows-x86_64.zip.sha256` |
| `python3 scripts/package-release.py --media "$run/windows-media" --out "$run/windows" --scratch "$run"` | Blocked by missing `wixl` | `package-msi.log` |
| `timeout 120 python3 scripts/verify-windows-bundle.py "$run/windows/M4B-Editor-0.5.0-windows-x86_64.zip"` | Blocked by Wine's read-only runtime directory at the first Windows command | `windows-portable-wine.log` |
| `python3 scripts/package-macos.py --out "$run/macos" --scratch "$run"` | Rejected Linux host at the native ARM64 preflight | `package-macos.log` |
| `xvfb-run -a -e "$run/xvfb-preflight-server.log" python3 scripts/smoke-desktop.py target/x86_64-unknown-linux-gnu/release/m4b-editor` | Xvfb could not create its listener. GUI startup was unverified | `xvfb-preflight-server.log`, `xvfb-preflight.log` |

The DEB and both portable ZIP SHA-256 sidecars passed verification.
Package builds and probe outputs are retained locally under `$run`.

## Supervising-host verification

The coding sandbox's missing tools, DNS and runtime restrictions were retried
from the supervising host. They are not unresolved host blockers.

- The 59 compiled desktop tests passed independently with the pinned Linux
  tools, both serially and with the default parallel runner. This does not
  establish the cause of the earlier intermittent diagnostics lock failure.
- The real AAC/MP3 VBR integration test passed again independently using pinned
  FFmpeg 8.0.1, including AAC re-encoding, output duration and chapters.
- `scripts/test-release.py --scratch /root/.hermes/cache/scratch --msi
  dist/local-0.5.0/M4B-Editor-0.5.0-windows-x86_64.msi` passed all 22 tests,
  including the compiled MSI wizard, exact MSI extraction, ZIP CRC, source
  hashes, licenses and private-key/input exclusion. WiX/MSI tools were
  downloaded from Ubuntu and extracted into scratch, not installed system-wide.
- The production packager built the Windows MSI and ZIP under
  `dist/local-0.5.0/` from the complete checksum-verified historical media cache.
- `scripts/verify-windows-bundle.py` passed on the exact ZIP and MSI with
  `XDG_RUNTIME_DIR=/root/.hermes/cache/scratch`: synthetic audio/archive imports,
  AAC/MP3/FLAC operations, VBR, non-silent preview PCM, unrelated Unicode CWD
  with poisoned tool names, silent MSI installation, installed CLI export/probe,
  uninstallation and preservation of external data. This is Wine evidence,
  not native Windows certification.
- A separate isolated Wine prefix passed the exact local 0.4.1 MSI -> 0.5.0
  MSI upgrade. Installed version and AAC encoder discovery were checked; the
  new `bin/` media tools were present and obsolete adjacent FFmpeg was removed.
  Uninstallation preserved a hashed external sentinel. Logs and the executable
  check are in `/root/.hermes/cache/scratch/m4b-050-upgrade-evidence/` and
  `/root/.hermes/cache/scratch/m4b-050-upgrade-check.py`.
- `scripts/smoke-desktop.py` passed against the Linux release executable under
  Xvfb: visible application window, startup log and real SQLite schema/migration
  assertions. Missing XKB runtime libraries were downloaded/extracted into
  scratch and supplied through scoped `LD_LIBRARY_PATH`, without installing
  packages or changing the host. This smoke terminates the app deliberately
  and is not full GUI interaction or audible playback testing.
- Public Open Library Search/Covers documentation and real API requests worked
  from the host. A `The Hobbit` title search returned work `/works/OL27482W`
  and cover ID `14627509`; the selected cover returned HTTP 200 and 16,302 JPEG
  bytes. Pinned FFprobe read it as MJPEG, 180 x 298 pixels. This proves live
  provider access, not the full search/selection/apply UI round trip.

## Independent source review

The independent review listed eight source findings. It did not run Cargo,
exercise the app, or modify files. Its findings covered stale settings on exit,
startup SQLite contention, Save As at zero, seeks during decoder startup,
unsaved multi-track navigation, cover failure routing, preparation estimates
during unmeasured work, and Wine tool discovery. The review did not claim
native playback, System32 SQLite, ARM64 macOS packaging, or live lookup and
update acceptance.

## Follow-up regressions and builds

Seven desktop regressions failed against the pre-fix behavior. The Windows
runner regression independently failed against the staged layout. No finding
was rejected. The following tests ran with the public/synthetic fixtures.

| Finding | Regression and observed pre-fix result | Follow-up behavior |
| --- | --- | --- |
| Stale settings | `app_state::tests::review_idle_exit_and_concurrent_preferences` lost the first instance's theme on exit | Two connections retain disjoint theme, update channel, and language changes after a third, idle instance exits. |
| Startup contention | `app_state::tests::review_startup_recovers_after_exclusive_sqlite_lock` never regained its state handle after COMMIT | Startup uses the legacy fallback during a real exclusive lock. After release, the database theme, language, recents and cursor return. The queued sidebar edit and subsequent seek persist across reopen. The legacy backup and unrelated cursor are preserved. |
| Save As at zero | `listening::tests::review_zero_cursor_rekeys_over_existing_destination` read 4,000 ms after entering Listen at 0 and rekeying to the destination | The existing destination cursor is replaced with 0 ms. |
| Rapid seeks | `listening::tests::review_rapid_seeks_keep_playing_before_acknowledgement` ended with a Stop instead of the latest Play command | Withheld acknowledgements, an older generation's terminal event, and a current-generation snapshot from before Pause preserve the requested transport state. A terminal event for the active generation stops it. |
| Unsaved navigation | `listening::tests::review_unsaved_multitrack_cursor_survives_navigation` restored 0 instead of 5,500 ms | Navigation retains 5,500 ms in memory. Replacing the project resets the cursor even with the same tracks. |
| Cover failure | `online::review_cover_failure_does_not_follow_selection` surfaced A's error while B was selected | B's cached preview stays available without A's notice. Selecting A shows the error. The test uses channel replies and no provider requests. |
| Preparation | `export_timing::review_preparation_probe_delay_has_unknown_remaining` displayed 177 ms remaining during simulated unmeasured probe work | The row retains elapsed time and displays unknown remaining. Encoding and verification still use their measured rates. |
| Wine tool discovery | `python3 scripts/test-windows-test-runner.py` found the parent directory in `WINEPATH` | The runner exposes the actual staged `bin/` directory with both pinned media executables. |

Additional guards include
`app_state::tests::sqlite_write_contention_keeps_changes_and_cursor_across_navigation`,
`app_state::tests::unknown_schema_is_reported_without_retry_or_mutation`,
and `updater::tests::verified_update_waits_for_explicit_user_action`. These
exercise queued writes after a real lock, byte preservation of a version-42
database, and a signed fixture reaching the confirmation UI without starting
a download or installer. The full workspace suite also covers legacy
migration and project/recovery data, FR/EN rendering, archive and cover
security, updater signatures and channel checks, and local diagnostics.
No upload was performed or added by the follow-up.

The follow-up used `TMPDIR=/root/.hermes/cache/scratch`,
`CARGO_BUILD_JOBS=1`, and `PATH="$PWD/vendor/linux-media:$PATH"`. Evidence is
under `$TMPDIR/m4b-050-followup`. The pre-fix failures are in `repro-rust.log`
and `repro-wine-path.log`.

| Command | Result | Evidence |
| --- | --- | --- |
| `cargo fmt --all -- --check` and `git diff --check` | Passed | `fmt.log`, `diff-check.log` |
| `cargo clippy --workspace --all-targets --locked --offline -- -D warnings` | Passed after correcting the new cover fixture for the pinned egui API | `clippy.log`, `clippy-first.log` |
| `cargo test --workspace --locked --offline -- --test-threads=1` | 111 passed, 0 failed, 1 opt-in test ignored. Includes the 62,000-second remux and real AAC/MP3 VBR checks. | `workspace-tests.log` |
| `python3 scripts/test-windows-test-runner.py` | Passed | `fixed-wine-path.log` |
| `cargo test --locked --offline -p m4b-editor-core --test ffmpeg --target x86_64-pc-windows-gnu --no-run --message-format=json` | Built the Windows FFmpeg integration test | `windows-test-artifacts.json`, `windows-test-build.log` |
| `timeout 90 python3 scripts/verify-windows-tests.py "$TMPDIR/m4b-050-followup/windows-test-artifacts.json" --media "$TMPDIR/m4b-050/windows-media" --test-filter mp3_padding` | Both attempts stopped before the test ran. Wineserver tried to write under read-only `/run/user/0/wine`. | `repro-wine-real.log`, `fixed-wine-real.log` |
| `cargo build --workspace --release --locked --offline --target x86_64-unknown-linux-gnu` | Passed after the full test run | `build-linux.log` |
| `cargo build --workspace --release --locked --offline --target x86_64-pc-windows-gnu` | Passed after the Linux release build | `build-windows.log` |

`bash "$TMPDIR/m4b-050-followup/run-delayed-probe.sh"` corroborated the
preparation timing regression against a real staged WAV from a four-second
tone. The wrapper supplied controlled near-end decode progress and delayed
the staged WAV probe by three seconds before calling pinned ffprobe. At probe
entry the previous estimator showed 201 ms remaining. The current one showed
unknown. Both exports completed and passed duration checks. The first probe
attempt reported progress too close to completion for the old estimate to
survive event delivery and showed unknown in both runs. Evidence is in
`delayed-probe.log` and `delayed-probe-first.log`.

The Linux and Windows builds produced desktop and CLI x86-64 release
executables. File types and SHA-256 hashes are in `release-file.log` and
`release-sha256.log`. `readelf -d` confirmed the Linux desktop dependency
on `libsqlite3.so.0` in `release-linux-elf.log`.

The core media implementation did not change in this follow-up. The existing
opt-in 15-minute lifecycle result remains applicable, and the full serial
suite includes the 62,000-second remux regression. The desktop layout is
unchanged. The follow-up changes which estimate and cover notice the existing
rows display and which transport state the existing buttons reflect.

## Supervising live-UI continuation

An isolated native Linux release GUI was exercised under Xvfb using only a
four-minute synthetic book and a private scratch SQLite database. Real input
and screenshot/OCR readbacks established:

- Live Open Library search for `The Hobbit`, selecting the Tolkien work and
  requesting its actual cover preview succeeded through the application's own
  HTTP client and worker. The fetched cover was displayed in the lookup dialog.
- Filling the empty author and saving through the actual Project menu wrote
  `J.R.R. Tolkien` to the project. Explicit file readback confirmed that
  `Keep this manual title` and `Keep this narrator` were unchanged.
- A real held seek-slider drag wrote 135,000 ms to SQLite. After terminating
  and restarting the GUI, reopening the project and entering Listen displayed
  `0:02:15 / 0:04:00` and the Resume button.
- The real provider cover was not applied: its reuse-permission checkbox was
  deliberately left unchecked rather than asserting rights the tester did not
  establish. Synthetic cover decoding/persistence and selection-scoped failures
  are covered separately by the offline regression tests.
- The cover fallback consumed the available height and hid transport controls
  until scrolling. `missing_cover_keeps_transport_in_viewport` reproduced it at
  800 x 600, failed before the fix and passed afterward at both 800 x 600 and
  1000 x 800. The fallback now has a bounded 150 x 100 allocation. Query inputs
  use an enforced 240-pixel minimum width instead of displaying only a few
  clipped characters. A desired-width hint alone did not work in this Grid:
  `query_input_has_readable_clip_width` reproduced a 34-pixel clip rectangle,
  failed before `.min_size(...)` and passed after that correction.
- The supervising host ran the actual Windows FFmpeg integration executable
  through the corrected test runner with filter
  `vbr_export_probes_aac_reencode_and_mp3`: one real test passed, checking AAC
  and MP3 using the staged pinned Windows tools under Wine. The Wine prefix
  emitted a missing 32-bit rundll32 warning during initialization, but the
  selected x64 test executed and passed. `XDG_RUNTIME_DIR` was scoped to scratch.

Screenshots, the readback summary, synthetic project and isolated database are
under `/root/.hermes/cache/scratch/m4b-050-gui-live/`; `evidence.json` names the
individual captures and records the unsuccessful automation probes as well.
Most of these GUI checks precede the final source rebuild; both layout
regressions are also checked headlessly against the corrected source. A second
live run of the corrected reader showed the preserved 2:15 cursor and Resume
at y=232 with no scrolling. No physical speaker or native Windows/macOS
interaction is claimed.

## Remaining acceptance

- Linux system-package installation and full desktop interaction remain open;
  CLI package smoke used an extracted DEB prefix, and Xvfb verified startup.
- Native Windows GUI, installation/upgrade/uninstallation and physical audio
  remain open despite the successful Wine checks. The production SQLite path
  needs native Windows validation with System32 `winsqlite3.dll`; Wine tests
  explicitly skip SQLite if that system library is unavailable.
- Native ARM64 Mac builds, DMG mounting, nested executable signatures and
  SQLite, VBR and playback on macOS still require an ARM64 Mac. The local
  package command stopped at its native-host preflight.
- Applying an actual online cover with established reuse permission,
  physical-device playback and live in-app update replacement remain open.
  Live search, result selection, cover preview and metadata save were exercised
  as described above; offline tests do not certify physical device audio.

No commit, push, publication, deployment, remote diagnostic reporting or
Grafana occurred. Media tests used synthetic fixtures. The source payload
allowlist excludes `tests-local/`. The supervising final rebuild/packaging
writes local Windows MSI/ZIP and Linux DEB/ZIP into `dist/local-0.5.0/`.
Consult `VALIDATION-LOCALE.md` beside those final artifacts for exact final
package checks, hashes and the remaining native acceptance gates.
