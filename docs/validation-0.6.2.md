# 0.6.2 release validation

## Scope

Adaptive bounded memory admission for classic M4B muxing, probing and complete
audio verification. Preserve originals, refuse overwrites and publish only
after verification. No automatic fragmentation; no RAR or language-tag change.

## Verified locally

- Linux workspace tests, formatting and Clippy passed before release preparation.
- The 100-hour application-level synthetic AAC M4B acceptance passed, including
  complete audio decode, chapters, duration and title/author/publisher checks.
- The corrected application-level M4B greater than 4 GiB acceptance passed,
  including complete decoded coverage, codec, duration, chapters and metadata.
  The preceding failing fixture and its diagnosis are retained in private logs.
- Source table, nonregular input, replacement-path, memory/cgroup, cover and
  zero-exit index-error regressions are included.
- A short AAC loop-fixture reproduction found missing decoded samples before
  application export. The fixture was corrected without weakening production
  coverage checks. A short regression covers the generator.
- The first hosted branch run passed Linux but failed the Linux-hosted test
  suite in the Windows packaging job: older FFprobe reported MP3 encoder delay
  and padding as playable duration for a 200 ms preview. Newly encoded MP3
  coverage now uses the prepared PCM timeline; AAC/remux checks and the sample
  tolerance remain unchanged. A synthetic regression failed before the fix and
  passed afterward, using real encoding/decoding and a padded probe report.
- After that correction, the complete workspace suite, formatting and Clippy
  passed with bundled FFmpeg 8.0.1: 41 core unit tests, 14 active FFmpeg tests
  and 102 desktop unit tests, alongside CLI/project/release suites. Three
  opt-in FFmpeg stress tests were not repeated in this pass; prior long M4B
  acceptance is recorded above. The CLI release regression and new MP3 test
  also passed with Ubuntu FFmpeg 6.1.1, matching the affected hosted test path.
- The first hosted macOS job was cancelled before executing any step; GitHub
  annotations report that no ARM64 runner acquired it due to capacity limits.
  This is not a native macOS pass, nor evidence of a source failure.
- The next branch run passed Linux and native ARM64 macOS, including the long
  AAC remux and canonical/legacy mounted-DMG installed-CLI media acceptance;
  graphical interaction remains untested. Its Windows packaging job found a
  test-fixture portability issue under system FFmpeg 6.1.1: overlapping AAC
  loop-boundary packets have one-sample MP4 durations but decode to full AAC
  frames. The fixture now starts on an AAC frame boundary and checks exact
  decoded counts derived from the validated packet layout, rather than a
  fixed one-extra-frame upper bound. Production audio checks are unchanged.
  All 14 active FFmpeg integration tests passed serially with both system
  6.1.1 and bundled 8.0.1 after this fixture-only correction; three opt-in
  stress tests remained ignored in each run. Targeted reruns, formatting and
  Clippy also passed.
- The cross-compiled Windows FFmpeg suite reproduced the old 600-second
  executable timeout under Wine while fixture generation and remuxing were
  making progress. With elapsed phase diagnostics and a bounded 1800-second
  diagnostic budget, all 12 active Windows FFmpeg tests passed (three opt-in
  stress tests ignored) in 1103.86 seconds. The long AAC test completed fixture
  muxing at 394.8 seconds and its verified export at 1057.7 seconds. CI now
  explicitly uses the measured 1800-second budget for this executable only;
  other Windows test executables retain 180 seconds, and all audio coverage,
  publication and source-protection checks remain unchanged. This is Wine
  evidence, not native Windows certification.
- Two production-review regressions reproduced on Linux before the fixes.
  The cross-platform macOS snapshot policy test failed at 1,856,250 AAC
  packets (11 hours at 48 kHz), where a 128 MiB source verification allowance
  still calls for a roughly 143 MiB copy mux allowance. A wrapper around
  system FFmpeg 6.1.1 wrote a 500 ms staging WAV from a one-second source,
  reported a decode error and exited zero. The unpatched export published it.
- The snapshot policy and staging regression passed after the fixes. The
  staging test confirms rejection before publication and byte-for-byte
  preservation of the source. The existing zero-exit index/final-decode and
  MP3 padding preview regressions also passed with system FFmpeg 6.1.1.
  With the bundled Linux FFmpeg and FFprobe 8.0.1, 42 core unit tests and 14
  active short FFmpeg integration tests passed. The separate 62,000-second
  AAC remux test passed in 132.28 seconds, publishing after full decoded
  coverage. Formatting and workspace Clippy with warnings denied passed.
  This pass did not exercise the macOS snapshot path on a native runner.
  The three opt-in integration stress tests were not repeated.
- An independent full workspace rerun with bundled Linux tools passed after
  these corrections: 42 core unit tests, 15 active FFmpeg integration tests,
  102 desktop unit tests and the CLI/project/release suites. The FFmpeg suite
  completed in 138.88 seconds; the three opt-in stress tests remained ignored.
  Workspace Clippy and formatting passed. Packaging regressions passed with
  the compiled MSI wizard test skipped locally because wixl/msitools were
  unavailable; the hosted workflow still requires that compiled check.
- A follow-up refined macOS snapshot admission. Widened reads still require
  early retention, and copy-only retention now uses the mapped packet counts
  after a narrow probe. A late snapshot is indexed and probed again before
  its metadata or mapping is used. On Linux, all 42 core unit tests passed,
  including the cross-platform policy regression with short and 11-hour
  tracks in the same index. The focused staging decode regression also
  passed with system FFmpeg 6.1.1. Formatting and workspace Clippy with
  warnings denied passed with one build job. Native macOS execution of this
  follow-up remains pending.
- Tag CI now creates a draft rather than publishing immediately. The exact
  rebuilt tag MSI must pass upgrade/export/full-decode/uninstall acceptance
  before draft promotion; public-byte checks remain a separate later gate.
  Five isolated control-flow tests exercised successful promotion and rejection
  on signature, source, upgrade and asset-identity failures. These synthetic
  control-flow tests are not real installer or signature acceptance.

## Release gates still pending

- Final Windows, native ARM64 macOS and Linux hosted builds and package checks.
- Installed Windows MSI upgrade/export/uninstall against the exact hosted and
  published artifacts; Wine evidence is not native Windows certification.
- Exact public asset hashes and signed update manifests.

Private audiobook reprocessing is separate operational acceptance and has not
been completed by this release preparation. No physical Windows/Mac GUI or
universal player compatibility is claimed. Classic MP4 indexing is resource
bounded, not unlimited; see [testing](testing.md) for limits and fallbacks.
