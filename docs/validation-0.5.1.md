# M4B Editor 0.5.1 local validation

The approved change covers Open Library metadata lookup. Workspace and local
package lock entries are at 0.5.1. Tests use synthetic catalog records and
the user-supplied public query `[redacted title]` by `[redacted author]`.
The private archive was left untouched and was not used by the tests.

## Initial lookup fix before the approved UX expansion

The parser dropped bare work identifiers such as `OL123W`, although the
provider documents both bare identifiers and `/works/OL123W` paths. The
pre-fix parser accepted one of two valid fixture records. It now accepts
both forms and normalizes each safe ID to a canonical source path while
preserving the record's title, author and cover ID. The supervising-agent
live checks below passed; the exact original user failure remains unproven.
[Open Library Search API](https://openlibrary.org/dev/docs/api/search)

The submitted title and author remain separate encoded parameters. The
selected search record already supplies the title and first author for the
preview and the explicit fill-empty-fields action. Existing title, author,
narrator and cover are preserved. Cover preview and reuse consent remain
separate actions. A failed or empty search can be retried with the same
query. Search errors show localized connection, timeout or rate-limit text
when the HTTP client identifies those conditions, with a generic fallback
for other errors and a disconnected worker.

Cargo's resolved features show reqwest 0.12.28 using rustls with WebPKI roots
and the ring provider. Both the existing Rust request and curl failed during
DNS resolution in this sandbox, before TLS or an HTTP response. Existing
HTTPS enforcement, redirect rules, throttling, 4-second connect and
12-second total request timeouts, and 256 KiB JSON and 4 MiB cover limits still
apply. Search requires user submission.

## Initial lookup fix checks

Commands below ran on Linux x86_64 from the repository root. Cargo build,
test and lint commands used one build job.

| Command | Observed result |
| --- | --- |
| `curl -fsS --max-time 12 -G https://openlibrary.org/search.json --data-urlencode 'title=[redacted title]' --data-urlencode 'author=[redacted author]' --data-urlencode 'fields=key,title,author_name,cover_i' --data-urlencode 'limit=2'` | Exit 6, `Could not resolve host: openlibrary.org`. |
| `CARGO_BUILD_JOBS=1 cargo tree -p m4b-editor-desktop --locked --offline -e features -i reqwest` | Exit 0. Confirmed the TLS feature selection above. |
| `CARGO_BUILD_JOBS=1 cargo test -p m4b-editor-desktop --release --locked --offline --target x86_64-unknown-linux-gnu online::tests::search_accepts_both_work_key_formats` against the original parser | Exit 101. Expected two valid work records and received one. |
| `CARGO_BUILD_JOBS=1 cargo test -p m4b-editor-desktop --release --locked --offline --target x86_64-unknown-linux-gnu online::tests::historical live search -- --ignored --nocapture` against the original request path | Exit 101. Reqwest reported Connect → DNS → `Temporary failure in name resolution`. The test opts into a real request despite Cargo's dependency-resolution `--offline` flag. |
| `target/x86_64-unknown-linux-gnu/release/build/m4b-editor-desktop/381b560e1096f8ef/out/m4b_editor-381b560e1096f8ef online:: --test-threads=1` | Exit 0, 8 passed, 1 live test ignored. Headless egui pointer input selected the second synthetic result and applied its author only on the explicit action. The test checked the existing title, narrator and cover. |
| `target/x86_64-unknown-linux-gnu/release/build/m4b-editor-desktop/381b560e1096f8ef/out/m4b_editor-381b560e1096f8ef online::tests::historical live search --ignored --nocapture` | Exit 101. The fixed Rust client also stopped at DNS resolution with `Temporary failure in name resolution`. |
| `CARGO_BUILD_JOBS=1 cargo test --workspace --release --locked --offline --target x86_64-unknown-linux-gnu -- --test-threads=1` | Exit 0. 116 passed, zero failed and two ignored (the opt-in live lookup and long-form export). The 62,000-second synthetic remux case passed. |
| `CARGO_BUILD_JOBS=1 cargo clippy --workspace --all-targets --release --locked --offline --target x86_64-unknown-linux-gnu -- -D warnings` | Exit 0. |
| `CARGO_BUILD_JOBS=1 cargo build --workspace --release --locked --offline --target x86_64-unknown-linux-gnu` | Exit 0. Built the Linux desktop and CLI binaries. |
| `target/x86_64-unknown-linux-gnu/release/m4b-editor-cli --version` | Exit 0, `m4b-editor-cli 0.5.1`. |
| `CARGO_BUILD_JOBS=1 cargo fmt --all -- --check && git diff --check` | Exit 0. |
| `xvfb-run -a -e /tmp/m4b-051-xvfb.log xdpyinfo` | Exit 1. Xvfb failed to bind its listener and reported `Cannot establish any listening sockets`. |

## Initial lookup fix live verification outside the coding sandbox

- Reran the compiled `online::` tests: eight passed, one live test ignored.
  Explicitly ran `online::tests::historical live search --ignored
  --exact --nocapture`: passed through the real Rust HTTPS client.
- A real Open Library query with the application user agent returned HTTP
  success and six matching records, including `/works/[redacted work ID]`, title
  `[redacted title]`, author `[redacted author]`, cover ID `[redacted cover ID]`.
  The live response used prefixed work paths, so the bare-ID regression is a
  demonstrated compatibility defect, not proof of the original user's exact
  failure mechanism. No original user error log was supplied.
- Retrieved cover `[redacted cover ID]-M.jpg?default=false`: HTTP 200, JPEG, 24,977 bytes,
  180 by 271 pixels. The real desktop also decoded and displayed its preview.
- Ran `xvfb-run -a -s '-screen 0 1100x850x24' python3
  /root/.hermes/cache/scratch/m4b-051-gui-check.py` against the freshly built
  Linux desktop: PASS. Used isolated application state and a synthetic empty
  project, entered the supplied author, searched, displayed real results,
  previewed the selected cover, explicitly filled the blank author field,
  then saved via Project > Save. Read the saved project back: author
  `[redacted author]`, original title and manual narrator preserved, cover still
  null. The cover permission checkbox was not selected and the cover was not
  applied. This is real Linux GUI execution under Xvfb, not native Windows
  or macOS acceptance and not an import of the private archive.
- Initial GUI automation attempts failed on low-contrast OCR, missing X11
  keyboard focus, use of an unsupported save shortcut, and reuse of recovery
  state. The final passing run used thresholded/upscaled OCR, explicit focus
  on its isolated X display, the actual Save menu and fresh state.
- Reviewed the full workspace output: 116 passed, zero failed, two ignored;
  retained logs under `/root/.hermes/cache/scratch/m4b-051-*-evidence.log`.
  Independently reran formatting, whitespace checks and strict Clippy: passed.
  GUI screenshots, OCR and the synthetic saved project are under
  `/root/.hermes/cache/scratch/m4b-051-gui-evidence/` (temporary evidence).
- Confirmed `tests-local/Mattarl.rar` is ignored by Git and no files under
  `tests-local/` are tracked. The private original was only listed, not changed.

## Approved selection UX expansion

The user approved automatic cover display and direct metadata import on
explicit selection. A search response leaves all results unselected. Selecting
a row immediately applies its nonempty title and author names. Matching work
and edition replies supply the description, subjects as genre, publication
date, publisher and language where present. Explicit narrator and copyright
fields are used when supplied. Missing or blank values preserve the project
fields. The details loader prefers the search-matched edition, falls back to
the first listed edition when the search provides none, and uses the work's
first-publication date or search year when the edition has no date.

The dialog discloses the automatic requests to Open Library. It starts the
cover request on selection when the search has a cover ID and can discover a
fallback cover in the details. It reuses successfully decoded images in the
dialog. Only **Apply this cover** saves a cover asset and updates the project.
The dialog stays open on cover application so pending details can complete.
Selection changes, a new search and dialog dismissal discard superseded
receivers. A request already in progress may finish within its timeout.
Queued superseded requests are skipped. Search, detail and cover requests
share the existing HTTPS restrictions, response limits, timeouts and
one-second minimum start interval. Details and covers have independent retry
controls.

[Open Library work and edition API](https://openlibrary.org/dev/docs/api/books)

### Expansion checks on Linux x86_64

The first pointer-event regression ran against the original UI before the
selection implementation. The expanded fixture drives the actual dialog
with egui pointer input and uses controlled task replies. It checks initial
non-selection, replacement and absent field preservation, automatic cover
availability including a detail-only cover ID, stale successes and failures
in both task types, cache reuse, retry controls, dismissal with both tasks
pending, removed controls and explicit-only cover asset creation.

| Command | Observed result |
| --- | --- |
| `CARGO_BUILD_JOBS=1 cargo test -p m4b-editor-desktop --release --locked --offline --target x86_64-unknown-linux-gnu online::tests::explicit_selection_replaces_available_metadata_without_applying_cover` before implementation | Exit 101. The clicked result left the author empty instead of setting it to `[redacted author]`. |
| `CARGO_BUILD_JOBS=1 cargo test -p m4b-editor-desktop --release --locked --offline --target x86_64-unknown-linux-gnu online:: -- --test-threads=1` | Exit 0. Seven passed, zero failed, one opt-in live test ignored. |
| `CARGO_BUILD_JOBS=1 cargo clippy --workspace --all-targets --release --locked --offline --target x86_64-unknown-linux-gnu -- -D warnings` | Exit 0. Workspace and all targets passed with warnings denied. |
| `CARGO_BUILD_JOBS=1 cargo fmt --all -- --check && git diff --check` | Exit 0. |

Expansion logs are under `/root/.hermes/cache/scratch/m4b-051-expansion-*.log`.

### Supervising-agent expansion verification before packaging

- Full serial release workspace suite with the pinned Linux media tools:
  **115 passed, zero failed, two opt-in tests ignored**. This supersedes the
  earlier pre-expansion count; the selection regression consolidates the old
  apply/stale-cover cases. The synthetic 62,000-second remux test passed.
- Independently reran the compiled online suite: seven passed, one live test
  ignored. Explicitly ran the live [redacted title] Rust lookup: passed.
- Built the updated Linux GUI and exercised the real public lookup in an
  isolated Xvfb session. Explicit A/B/A selection switched cover previews
  automatically, without preview/fill/permission controls. Read the saved
  project back: title `[redacted title]`, author `[redacted author]`, publisher
  `Ace`, language `eng`, date `2020`, source subjects and description imported;
  manual narrator and copyright preserved. A first save had no cover. A
  separate explicit **Apply this cover** followed by Save persisted a valid
  PNG. No permission checkbox was used or required.
- The first automation run clicked the query author field on reopening
  instead of a result because both contained `[redacted author]`. After matching
  complete result lines rather than isolated words, the fresh-state rerun
  passed. The application source did not change between these attempts.
- Packaging regressions with scratch-extracted WiX/MSI tools: 22 passed.
  MSI-specific final-package checks follow after the setup is built.
- The complete Windows media cache was reconstructed from the checksum-verified
  local 0.5.0 ZIP; embedded runtime hashes and exact pinned FFmpeg/zlib/LAME
  source hashes were checked by `verify_media`. The incomplete legacy vendor
  cache was not used. No host packages were installed.

## Final package acceptance and remaining limits

The Windows setup generation and exact installed-package acceptance report
lives beside the deliverables at `dist/local-0.5.1/VALIDATION-LOCALE.md`, with
command logs under its `validation/` subdirectory. Consult that report for
actual package generation, Wine upgrade/install/GUI/audio/uninstall outcomes
and final file hashes; this source note alone does not assert those future
steps passed. No source changes are allowed between final packaging and
acceptance without rebuilding the affected package.

- Native Windows and macOS acceptance, physical audio and live in-app updater
  replacement remain outside this local verification.
- No commit, push, deployment or GitHub publication is authorized.
- The source link destination was checked in the provider response and parser
  tests, but no external browser was opened from the GUI source link.
