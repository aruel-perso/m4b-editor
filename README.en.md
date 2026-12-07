# M4B Editor

[Français](README.md) · English

Desktop audiobook editor with French/English UI and a CLI sharing the Rust core.
Current development candidate: **0.6.1**.

[Official downloads](https://github.com/aruel-perso/m4b-editor/releases)

Choose the MSI for Windows x86_64, DMG for macOS ARM64 or DEB for Linux
x86_64 (Ubuntu 24.04 or compatible). Each platform also has a portable ZIP.
Extract the whole ZIP and keep the app’s `bin/` folder with its media tools. On macOS,
you can copy `M4B Editor.app` into Applications. Each package contains the
corresponding sources and license notices. SHA-256 hashes are in the release
notes.

Create or open a `.m4bproj`, add tracks, edit ordering, chapters, metadata and
cover, then export the book. Legacy `.json` projects remain compatibility formats;
keep their referenced media. A project and an exported audiobook are different
files. The CLI is `m4b-editor-cli`; see `m4b-editor-cli --help`.

AAC/M4B, MP3 and FLAC exports use the bundled encoders. ZIP and RAR imports
work offline. See [Diagnostic logs](docs/diagnostics.md) for troubleshooting.

Updates require Ed25519 signatures and content verification. Migration from 0.3
uses a compatibility repository and deliberate old technical names, explained in
the [release procedure](docs/release.md).

[Development](docs/development.md) · [Testing](docs/testing.md) ·
[Roadmap](docs/roadmap.md) · [GPL-3.0 license](LICENSE)

Distributions must retain dependency licenses and corresponding sources.
No DRM circumvention or advanced waveform editing is included.

The Book screen combines listening and track editing. It shows the bitrate of
each track and the duration-weighted book mean when the source reports them.
Import accepts ZIP and RAR and prompts for a password when a supported archive
requires one. The Book filename composer combines literal text and draggable
metadata fields and previews the resolved export name.

New AAC and MP3 projects use Standard variable bitrate. Existing projects keep
their selected rate mode. Use **Project → Export M4B metadata only…** to write
edited tags, chapters and cover to a new M4B while preserving the original
audio packets. Online lookup lists editions from Open Library and the
Bibliothèque nationale de France (BnF). Each source is enabled by default
and can be disabled independently in Settings. Previewing a result leaves
the project unchanged. Apply selected metadata fields and the cover separately.

Edit Series and Volume in the Metadata tab. See
[metadata tag compatibility](docs/series-volume.md).
