# M4B Editor 0.5.2 local validation

The workspace, its three local package lock entries, the CLI version and
the release scripts resolve to 0.5.2. Validation used synthetic projects and
media on Linux x86_64. The audio tests used the repository's pinned FFmpeg
8.0.1 and ffprobe from `vendor/linux-media`, verified by the release media
cache checker. Builds ran serially with one build job and incremental
compilation disabled.

## Observed behavior

- Headless egui input exercised the metadata page in English and French,
  edited both fields, verified the dirty flag and saved the edits. Reopening
  yielded `Saga du soir` and `1.5` with the original title. The initial test
  gesture triggered egui's double-click selection while moving between fields.
  The passing test explicitly moves the caret to the end before typing.
- A version-1 project without the new keys loads with empty series and
  volume. The save and reopen regression checks fractional and special
  values, rejects invalid metadata on save and load, and checks that a
  failed save preserves the existing file. The stdio MCP regression reads
  both fields through `inspect_project` and still finds two read-only tools.
- Online fixtures cover matched edition identity, bare and conflicting
  entries, combined MARC statements, wrong work and edition IDs, and
  preservation of manual metadata. The parent observed
  `series: ["Dungeon Crawler Carl #1"]` on edition `OL61416418M`. A
  regression checks that this yields `Dungeon Crawler Carl` and `1`.
  Only an explicit trailing ` #N` or ` #N.N` in the dedicated series
  field supplies Volume.
- Real audio tests export and re-import M4B, MP3 and FLAC with Unicode
  series text, fractional or special volume, cover art and an independent
  title. They also check clearing tags by AAC remux, conflicting batch
  volumes, preservation of manual fields and suppression of the volume
  paired with an invalid series tag.
- The updater contention regression holds a real SQLite writer lock.
  A blocked write keeps preferences, recents and listening positions
  queued and displays a localized retry message. After the lock is
  released, the mocked installer checks that all three were persisted
  before handoff.
- The malformed preferences regression checks that startup reports the read
  failure, the updater blocks while migration cannot finish, and the original
  JSON bytes and schema version zero survive failed attempts. After the JSON
  is repaired in the same session, the updater starts only after migration
  and persistence of queued preferences, recents and listening positions.
- The macOS packaging regression exercises the published 0.4.2 updater's
  bundle name, root executable and ARM64 header requirements with synthetic
  bundles. Native CI applies those checks to both mounted DMGs and checks
  strict signatures and relative links after staging with `ditto`.
- A separate CLI smoke check placed the 0.5.2 CLI and pinned media tools
  in an isolated `bin/` layout with an empty tool PATH. It exported and
  re-imported all three formats. Bundled ffprobe read back
  `Série du soir` and `1.5` for each output. Raw file checks found MP4
  freeform atoms, MP3 ID3 `TXXX` frames and FLAC Vorbis comments. The first
  smoke check missed the four reserved bytes in an MP4 atom marker. The
  corrected check passed on fresh outputs without a source change.

See [metadata compatibility](series-volume.md) for wire mappings and
reader and provider limitations.

## Native workspace checks

| Command | Observed result |
| --- | --- |
| `CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 cargo test --workspace --locked` | Exit 0. 124 passed, zero failed, three opt-in tests ignored. The 62,000-second AAC remux and full decode passed. |
| `CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 cargo clippy --workspace --all-targets --locked -- -D warnings` | Exit 0. |
| `cargo fmt --all -- --check` and `git diff --check` | Both exited 0. |

## Packaging and runtime checks

| Command or check | Observed result |
| --- | --- |
| `python3 scripts/test-release.py --scratch DIR` | 23 passed, zero skipped, including the compiled MSI wizard fixture. The supervising run used scratch-extracted `wixl` and `msitools`, without installing host packages. Signing regressions used synthetic temporary keys. |
| `python3 scripts/test-source-fetch.py` | Four passed using transport fixtures. |
| `python3 scripts/test-windows-test-runner.py` | One passed using a runner fixture. |
| `python3 scripts/generate-fixtures.py --check` | 21 fixture hashes verified. |
| `PATH=vendor/linux-media:$PATH python3 scripts/verify-media.py` | Passed mixed-rate AAC, escaped tags, chapters, cover, full decode and no-overwrite checks. |
| `python3 -m compileall -q scripts` and `bash -n` on all `scripts/*.sh` | Passed. |
| CLI `--version` and release script version | Both reported 0.5.2. |

## Follow-up checks for the two review findings

The follow-up Rust commands used `CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0`.

| Command | Observed result |
| --- | --- |
| `cargo test --locked -p m4b-editor-desktop -- --test-threads=1` | 79 passed, two opt-in live tests ignored. |
| `cargo test --locked -p m4b-editor-core --test bundled -- --test-threads=1` | Two passed. |
| `cargo clippy --locked -p m4b-editor-desktop -p m4b-editor-core --all-targets -- -D warnings` | Passed. |
| `python3 scripts/test-release.py --scratch /tmp` | 22 passed, one MSI fixture skipped because `wixl` and `msitools` were unavailable. |
| `cargo fmt --all -- --check` and `git diff --check` | Passed. |

The final supervising pass repeated the full serial workspace, strict workspace Clippy, formatting, all 23 release-tool tests, four source-fetch tests, the Windows runner fixture, 21 fixture hashes, Python compilation and shell syntax checks: all passed. Evidence is retained in `dist/local-0.5.2/continuation-validation/`. Hosted packaging is the next gate; no tag or release has been created.

The follow-up ran on Linux. Mounted DMG and strict macOS signature checks
require the native CI job. The historical check targets the 0.4.2 bundle
validator and staging layout. The 0.3.0-alpha.1 validator separately requires
`m4b-cli` in the legacy app, which the legacy packager already lacked.

Hosted run [47054374468](https://github.com/aruel-perso/m4b-editor/actions/runs/47054374468)
passed Linux package installation and portable checks. Its downloaded DEB and ZIP
also passed checksum verification and the extracted-prefix/portable CLI smoke
locally, including archive import and AAC/MP3 VBR export. The native macOS
workspace checks passed, but packaging failed because `codesign` interpreted
`Contents/MacOS/bin/SHA256SUMS` as unsigned code. The corrective packaging pass
moves the signed-tool digest manifest into `Contents/Resources/SHA256SUMS`,
keeps Windows/Linux manifests unchanged, and rejects extra non-code files in
macOS executable directories. All 23 release-tool regressions pass after the
correction; a new native packaging run is required.

The second hosted run, [47058248449](https://github.com/aruel-perso/m4b-editor/actions/runs/47058248449),
passed Windows and Linux completely and passed canonical macOS DMG signing,
mounting, installed CLI exports and re-import. Its legacy app failed strict
verification because the cloned canonical executable retained a signature bound
to the old Info.plist. The next correction finalizes each bundle's plist and
layout before re-signing every real Mach-O child, writes media hashes after
child signing, then seals and strictly verifies the bundle. A signing-order
regression and all 24 release-tool tests passed locally; native verification
of the corrected legacy app remains required.

Windows Wine logs explicitly skip SQLite-specific tests when `winsqlite3.dll`
is unavailable. Passing Wine media/installer checks do not certify native
Windows SQLite persistence.

## Validation limits

Earlier live search and direct edition requests failed at DNS resolution
in the coding sandbox. The supervising environment subsequently executed both
live Rust tests successfully: `online::tests::live_dungeon_crawler_carl_search`
and `online::tests::live_dungeon_crawler_carl_numbered_edition` (exact edition
`OL61416418M`): two passed, zero failed. End-to-end live lookup in the app and
native Windows and macOS updater replacement remain unverified. The parent
ran a Linux GUI save/reopen check under Xvfb.
