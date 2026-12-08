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

## Release gates still pending

- Final Windows, native ARM64 macOS and Linux hosted builds and package checks.
- Installed Windows MSI upgrade/export/uninstall against the exact hosted and
  published artifacts; Wine evidence is not native Windows certification.
- Exact public asset hashes and signed update manifests.

Private audiobook reprocessing is separate operational acceptance and has not
been completed by this release preparation. No physical Windows/Mac GUI or
universal player compatibility is claimed. Classic MP4 indexing is resource
bounded, not unlimited; see [testing](testing.md) for limits and fallbacks.
