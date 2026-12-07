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

## Release gates still pending

- Final Windows, native ARM64 macOS and Linux hosted builds and package checks.
- Installed Windows MSI upgrade/export/uninstall against the exact hosted and
  published artifacts; Wine evidence is not native Windows certification.
- Exact public asset hashes and signed update manifests.

Private audiobook reprocessing is separate operational acceptance and has not
been completed by this release preparation. No physical Windows/Mac GUI or
universal player compatibility is claimed. Classic MP4 indexing is resource
bounded, not unlimited; see [testing](testing.md) for limits and fallbacks.
