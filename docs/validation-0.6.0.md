# M4B Editor 0.6.0 local validation

The approved work is in `dev/0.6.0-local`. The workspace, desktop and CLI
report version 0.6.0. Validation used bundled media tools and unrelated
synthetic fixtures. The existing project format and SQLite schema remain
compatible with earlier versions, and the original updater key and network
origins remain in use.

## Behavior and regression coverage

| Roadmap item | Implemented behavior and regression |
| --- | --- |
| 1. Track ordering | The Book screen uses Up and Down or Haut and Bas, with the original accessible labels and tooltips. The desktop regression presses the rendered control in each language and checks the reordered chapter anchors. |
| 2. Book language | Metadata retains the independent ISO 639-2 book field. Online lookup accepts a single language from the matched edition and handles equivalent bibliographic codes. Media tests read the language back from exported M4B and verify clearing the selected stream language. |
| 3. Online results and fields | The lookup table previews supplied values, with checked fields and a separate Apply action. The rendered test rejects the supplied author, preserves unsupplied fields, switches A/B/A while replies are pending, and applies the cover independently. |
| 4. Language filter | The default is Any language. Filtered results require a confirmed language from the same edition used for details. Fixtures exercise missing, multilingual and mismatched records. |
| 5. VBR default | New AAC and MP3 settings use Standard, mapped to AAC quality 1 and MP3 quality 4. In old projects, absent or null VBR retains the existing target-bitrate setting and the saved remux preference. The omitted VBR field did not distinguish an explicit target setting from the old default. The exporter still offers target bitrate and eligible AAC copying. FLAC retains lossless compression. Tests cover serialization, encoder arguments and actual AAC and MP3 output. |
| 6. Metadata-only M4B export | The Project menu exports the loaded single-file M4B project to a new file. The staged mux retains a chapterless source layout during tag edits and accepts an explicit empty chapter list. It keeps unmodeled source tags such as comment, track, disc and custom tags while honoring modeled clears. The selected stream is first. Verification checks stream tags, dispositions, properties, compressed packet hashes and timestamps, AAC skip/discard side data, chapter starts, titles and ends, and cover copy, removal or replacement. The backend rejects a remux that fails preservation checks before publishing. Real-media regressions probe and reopen the output. |
| 7. Update version display | The dialog uses “to version” or “vers la version”. A regression checks both labels against concrete version pairs. |
| 8. Volume filter | Both filters start off. Integer and decimal volume filters compare normalized values against an explicit position in a dedicated edition series field. Unconfirmed records, special labels, conflicting data and edition or title numbers are excluded when a volume filter is active. Tests combine the language and volume filters and check that changing any query field invalidates results, pending replies, and both Apply actions. |
| 9. Book navigation | Book or Livre is first. It combines saved-cursor listening, cover, import, technical track information, stream selection, track editing and pre-listening. Project remains the main menu. Headless UI, stream selection and SQLite listening-position tests exercise these paths. |
| 10. Archive password | Validated supported encryption triggers a masked prompt for the specific archive. Retry re-stages the batch with per-archive transient passwords. The UI test exercises wrong password, cancellation and successful retry. Archive tests verify staging rollback, encrypted RAR5 headers, multi-archive password separation, and checksum failure in an unencrypted ZIP member before a password prompt. |
| 11. Filename composer | Distinct-color fields can be dragged into text at the pointer or inserted at the cursor. Tokens persist as part of the project and resolve against its current metadata. Missing tokens remove adjacent template separators while retaining punctuation from metadata values, a blank filename falls back to the project name and then `audiobook`, and the selected format supplies the extension. Tests exercise drag placement in Unicode, persistence, Windows device names and both real export modes using resolved filenames. A Linux graphical pointer drag saved `QA060 - [Title]` in the project JSON. The full graphical report is pending. |
| 12. Graphical updater | The download window fills the icon from written bytes divided by the signed expected size, including responses without HTTP Content-Length. Verification, handoff, install, completion and failures have separate states. The Windows helper is the GUI executable in helper mode. Tests cover byte progress, truncated and oversized reads, cancellation and painted icon clipping. |
| 13. Silent installed update | After explicit consent and saved/idle/SQLite checks, the helper holds a parent process handle, waits for exit, rechecks the signed manifest and locked installer, and runs Windows Installer with `/qn /norestart`. It launches the registered editor once on success and offers the saved project to that instance. Windows Installer continues to enforce OS policy. Tests exercise order and error paths, busy and dirty project guards, tampering and SQLite contention. |
| 14. Source bitrate display | Book reports selected-stream bitrate in kb/s and a duration-weighted book mean. FFprobe's reported stream rate represents a mean for VBR. No container bitrate is substituted. The mean requires a reported duration for every selected audio stream. Container duration can still drive playback and contributes no weight when the stream duration is unknown. A matching source probe can backfill legacy project fields. Tests cover unequal durations, track removal, missing values and guarded backfill. |

## Boundaries and acceptance

- Open Library filtering checks the returned editions locally, within a batch
  of up to 12 works and 20 returned editions per work. An edition outside
  that window can be missed. Catalog records with absent or ambiguous
  language or position are intentionally excluded under the corresponding
  active filter. This pass uses synthetic selection and provider fixtures.
- Metadata-only export operates on a project backed by one M4B. It rejects
  auxiliary streams it cannot preserve and uses FFmpeg-supported M4B muxing.
  The destination filesystem must support hard-link publication. Export
  settings and the source remain intact. Newly opened or imported chapterless
  sources record which chapter the editor synthesized. Earlier project files
  without that provenance use their saved chapter list.
- Legacy RAR header encryption remains unsupported. In encrypted formats
  without an independent authentication check, a failed decryption can be
  caused by either a wrong password or damaged encrypted data.
- Integrated Windows installation is for the MSI-registered copy. Portable
  Windows copies and Linux packages use manual replacement. The existing
  macOS installation path remains in use.
- There is no public signed 0.6.0 release to exercise. Local tests do not
  establish a real signed network-to-MSI replacement. The exact local MSI,
  upgrade from the installed 0.5.2 baseline, data preservation, uninstall,
  native Windows rendering and audio, and OS elevation behavior are separate
  packaging and native acceptance gates. The deferred security audit remains
  outstanding.

## Review correction checks

Rust checks used `CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 RUST_TEST_THREADS=1`
and `TMPDIR=/root/.hermes/cache/scratch/m4b-060`. Linux tests put the
checkout's `vendor/linux-media` first on `PATH`.

| Command | Result |
| --- | --- |
| `cargo fmt --check` and `git diff --check` | Passed. |
| `cargo test --workspace --locked` | 141 passed, 0 failed, 3 ignored. The long synthetic AAC remux passed. The optional long-form encode and two live Open Library requests were ignored. |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Passed. |
| `cargo clippy --workspace --all-targets --locked --target x86_64-pc-windows-gnu -- -D warnings` | Passed. |
| `cargo test --locked -p m4b-editor-core -- --skip long_aac_remux_publishes_after_full_verification` | 48 passed, 0 failed, 1 ignored, 1 filtered out. |
| `cargo test --locked -p m4b-editor-desktop` | 90 passed, 0 failed, 2 ignored. |
| `python3 scripts/test-release.py --scratch "$TMPDIR/packaging-corrected"` | 24 passed, including the compiled MSI wizard fixture using the extracted WiX and MSI tools. |
| `python3 scripts/test-source-fetch.py` | 4 passed. |
| `python3 scripts/test-windows-test-runner.py` | 1 passed. |
| `python3 -m compileall -q scripts` and `find scripts -maxdepth 1 -name '*.sh' -print0 \| xargs -0 -r -n1 bash -n` | Passed. |

## Pre-correction checks

Rust commands used `CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 RUST_TEST_THREADS=1`
and `TMPDIR=/tmp/m4b-060`. Linux tests put the checkout's
`vendor/linux-media` first on `PATH`.

| Command | Result |
| --- | --- |
| `cargo fmt`, `cargo fmt --check`, `git diff --check` | Passed. |
| `cargo test --workspace --locked` | 137 passed, 0 failed, 3 ignored. The ignored tests are the optional long-form encode and two live Open Library requests. The regular suite included the long synthetic AAC remux. |
| `cargo test --locked -p m4b-editor-desktop` | 89 passed, 0 failed, 2 ignored. |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Passed. |
| `cargo clippy --workspace --all-targets --locked --target x86_64-pc-windows-gnu -- -D warnings` | Passed. |
| `cargo build --workspace --release --locked --target x86_64-pc-windows-gnu` | Passed. Produced `m4b-editor.exe` and `m4b-editor-cli.exe` under `target/x86_64-pc-windows-gnu/release/`. |
| `scripts/package-release.py` PE verifier and `x86_64-w64-mingw32-objdump -p` | Both application binaries import only approved Windows system DLLs. The editor, including helper mode, uses the GUI subsystem. The CLI uses the console subsystem. |
| `cargo test -p m4b-editor-desktop --locked --target x86_64-pc-windows-gnu --no-run --message-format=json` | Built the Windows test executable. |
| `python3 scripts/test-release.py --scratch /tmp/m4b-060/packaging-with-msi` | 24 passed with the existing extracted WiX and MSI tools, including the compiled MSI wizard fixture and corresponding-source inventory. |
| `python3 scripts/test-source-fetch.py` | 4 passed. |
| `python3 scripts/test-windows-test-runner.py` | 1 passed with the test runner fixture. |
| `python3 -m compileall -q scripts` and `find scripts -maxdepth 1 -name '*.sh' -print0 \| xargs -0 -r -n1 bash -n` | Passed. The SHA-256 readback of all 21 published synthetic fixtures also matched. |

The supervising host ran `windows_update::tests` on the compiled Windows
desktop test executable under Wine.
`native_wait_holds_a_live_process_handle_and_silent_arguments` and
`only_success_codes_allow_relaunch` passed. The harness ignored
`wait_fixture`, which was separately executed successfully. The Linux
orchestration tests cover parent-wait ordering, failure and a single
relaunch on success.

## Independent final Windows packaging and acceptance

The supervisor rebuilt and packaged the final corrected source locally. No
commit, push, tag, publication or remote CI was performed. Final workspace
readback confirms 141 passed, zero failed and three opt-in tests ignored.
Linux and Windows GNU Clippy with `-D warnings` and rustfmt passed.

The exact `M4B-Editor-0.6.0-windows-x86_64.msi` and supplemental ZIP are in
`dist/local-0.6.0/`. The MSI SHA-256 is
`716f6d6249f1f0627005c166b0967da668cf307d1b479ae0350dcc592458236e`.
The 24 packaging tests and exact MSI inspection passed. All 111 corresponding
source entries and packaged release executables match the final checkout and
build outputs; media pins, checksums and the 1,000-member ZIP CRC passed.

Under Wine, the exact MSI passed fresh silent installation, installed CLI
real-media export/probe, uninstall and external-data preservation. A separate
installed 0.5.2-to-0.6.0 upgrade passed, including unchanged synthetic SQLite
preferences/recents/listening data and legacy JSON, real export and uninstall.
Two focused Windows metadata-export integration tests passed with the bundled
Windows tools, exercising chapterless sources, unmodeled tags, secondary audio
and explicit language clearing. The GUI check on Linux Xvfb passed real
pointer drag into the filename field and project save/readback, alongside
French Book navigation, language-field visibility and bitrate displays.

The first review's six findings were corrected and regression-tested. The
follow-up Codex review hit its usage limit before returning a final report;
the supervisor directly inspected the corrected paths instead. Do not treat
that interrupted review as a completed independent approval.

Durable logs, screenshots, hashes, detailed limitations and the delivery
report are in `dist/local-0.6.0/ACCEPTANCE.md`. Wine evidence is not native
Windows certification. Actual signed public updater download/replacement,
native GUI/audio/UAC and the deferred security audit remain unverified.
