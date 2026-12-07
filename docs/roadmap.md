# Roadmap

0.4.0 implements stable M4B Editor naming, portable projects, preserved custom
chapters, bounded/cancellable media jobs, selected audio streams, metadata,
AAC/MP3/FLAC exports, encoded previews, isolated recovery and FR/EN UI.
Regression suites exercise the actual core and CLI paths, both UI languages,
stale-save protection, read-only project loading and large MP4 metadata.

Automated acceptance covers Linux, Windows tests under Wine and native Mac ARM64,
bundled media tools and native archive import, MSI structure and mounted DMG installed CLI operation.
The exact hosted MSI is also exercised through 0.3-to-0.4 upgrade, exports and
uninstall while preserving external data. Physical Windows/Mac GUI, audible
playback and live in-app replacement remain separate manual acceptance work.

Publication requires signed manifests with the original trust key. The old-slug
compatibility channel retains historical release assets/source tags and supports
old clients without weakening origin or signature checks.

## Local UI development pass (approved)

The user approved implementation of the UI requirements below for a local-only
Windows MSI. The no-project title is `M4B Editor <version>`. UI code is now
implemented, 71 workspace tests pass, and Windows desktop/CLI release builds
succeed. Packaging and installed acceptance are tracked in the local delivery
report; native Windows appearance remains a user validation gate. No commit,
push or GitHub publication is authorized. The single-EXE portable version is
explicitly deferred. RAR fixes, security audit, end-to-end updater acceptance
and the installer's launch checkbox are excluded from this UI-only pass.

The following requirement descriptions retain their original planning context;
UI implementation status is given above. Further UI redesign beyond this
approved list still requires a recap and explicit approval. Preserve existing
application capabilities and user projects.

User requirement — title bar: display exactly
`M4B Editor <version> - <Projet chargé>` when a project is loaded, substituting
the application version and loaded project name. The no-project title remains
to be specified. Recorded for the UI redesign; not yet implemented.

User requirement — remove the secondary/submenu row containing the text
"M4B Editor", which duplicates the application identity in the title bar.
This targets that row, not the main menu bar. Any other controls currently
hosted there must be inventoried before implementation so no functionality is
silently removed. Recorded for the UI redesign; not yet implemented.

User requirement — add an "Aide" / "Help" menu, localized to the UI language,
with an update entry inside it. Proposed entry labels: "Rechercher des mises à
jour…" / "Check for updates…". Reuse the existing integrated updater without
changing the mandatory startup check or installation-consent policy. Recorded
for the UI redesign; not yet implemented.

User requirement — replace the inline "Récupération disponible" row with a
recovery popup shown when a recoverable autosave is detected. Explain that an
unsaved project can be recovered, show its name and autosave date when available,
and offer localized Restore / Dismiss actions. Preserve recovery safety: no
automatic overwrite of the original project, and dismissing must not delete the
recovery file. Recorded for the next UI development pass; not yet implemented.

User requirement — move "Fermer projet" / "Close project" into the "Projet" /
"Project" menu, removing the separate top-level button. Preserve unsaved-change
confirmation and busy-operation guards.

User requirement — clicking "Réglage" opens a popup containing all
application-wide settings, not project settings. Inventory existing settings
and distinguish global preferences from project-specific settings; retain the
latter in the project UI without silently changing their scope or persistence.
These requirements are recorded for the next UI pass; not yet implemented.

Assistant recommendations, not yet approved: clarify the import/edit/export
workflow, group related controls, improve visual hierarchy, and review mockups
before implementation. Specific pain points and preferred layout remain open.

Previously deferred user scope: security audit and real integrated-update tests.
These remain for the next development pass, subject to its approval recap; they
are not implied complete by installer work.

## Next UI version — approved requirements

The local UI pass implements the requirements below. Private archive import and
Windows installer acceptance are tracked separately from the synthetic tests.

1. Recent projects: show a thumbnail on the left using the cover image in the
   project's metadata when available. Gracefully handle absent, missing or invalid
   covers without preventing project access; bound image decoding and avoid
   probing media repeatedly during UI redraws.
2. Recent projects: move the remove-from-recents button to the right of its row.
   Show a confirmation popup before removing the entry. This only removes the
   recent-list entry, never the project, its media or its cover on disk.
3. Project > Import: accept only an M4B file. Enforce this beyond the picker filter
   and preserve unsaved-change confirmation. This requirement targets the menu
   action; keep the separate audio/archive track import workflow available.
4. Project > Export: open an export popup instead of starting export immediately.
   Let the user choose output audio encoding and bitrate, then explicitly confirm
   or cancel. Offer only encoder/container combinations supported by the bundled
   tools; handle codecs without a bitrate setting appropriately. Preserve output
   path selection and overwrite consent, job cancellation and FR/EN localization.

5. Main project navigation: remove Export from the sequence currently labelled
   Tracks / Metadata / Chapters / Export. Export remains accessible through
   Project > Export and its planned confirmation/settings popup; preserve its
   encoder/bitrate controls there rather than losing them with the page.
6. Rename the Tracks page to Project (FR: Pistes -> Projet; EN: Tracks -> Project).
   This is a page label change, distinct from the existing Project menu. Keep
   audio/archive imports on this page and include the reproduced private RAR
   defect below in this next-version scope. Validate with the private archive in
   `tests-local/` while preserving path and link protections and keeping the
   audiobook private. Project > Import remains M4B-only.

Verification to plan: covers present/absent/broken; recent-removal confirm/cancel
and persistence with disk files unchanged; M4B acceptance and non-M4B rejection;
export popup confirm/cancel, codec/bitrate validation and real output probing;
renamed navigation without an Export page, and actual audio/archive imports
including the private RAR with synthetic security regressions.

## Reproduced private RAR import defect

Initial diagnosis: local CLI import of the private test archive failed with
`Archive links forbidden` before creating a project. It contains 55 MP3 tracks
and one directory in a single-volume, unencrypted RAR5 archive. Known empty
link fields were mistaken for actual links. Further Windows readback revealed
that the shipped 7-Zip lists nested paths with backslashes, requiring safe
platform-aware normalization while preserving exact extraction selectors.

The Windows-local build used the corrected 7-Zip listing and extraction path. Synthetic regressions preserve rejection of real links, reparse fields,
traversal, reserved paths, normalized duplicate aliases and path conflicts. The
archive's integrity passes with official 7-Zip 26.06; the host distro 7-Zip can
list it but cannot decode its newer compression method. Real importer/MSI
acceptance belongs in the local delivery report, not inferred from unit tests.
Never commit or publish the user audiobook.

## Following version — approved Windows development pass

1. **Track ordering.** The Project page uses directional buttons with localized
   tooltips and accessibility labels. Existing chapter-anchor logic still
   controls reorder behavior.
2. **Imported metadata.** For the first batch, fill blank book fields from
   agreeing nonempty tags. Track-based formats prefer album and album artist.
   A single embedded cover, or matching bounded fingerprints across the
   covers present, supplies the cover when the project has none. Conflicting
   values remain blank. Subsequent batches preserve metadata, cover and
   existing chapters. Synthetic tagged ZIP tests exercise these rules.
3. **Import feedback.** Listing shows an indeterminate indicator. Extraction,
   probing and cover comparison show completed file counts. Cancellation
   rolls back the staged import.
4. **Export feedback.** The running export has a separate modal with phase,
   progress, cancellation and a persistent terminal result. The export
   settings dialog retains its nested dropdown behavior.
5. **Windows GUI instance.** The per-user, per-Windows-session OS file lock
   releases with the process. Later launches request activation and can offer
   a project through the existing unsaved-change confirmation. The CLI has
   no GUI lock. Native focus, crash relaunch and file association behavior
   require installed acceptance.
6. **Archive scope.** ZIP and RAR import use pinned Rust decoders in the app.
   Preflight bounds the archives' catalogs before opening them, and staged writes
   enforce declared sizes, batch quotas and integrity checks. Password entry is
   available for ZipCrypto, AES ZIP and supported RAR encryption. Packages
   include the decoders' notices and license texts. Linux tests cover legacy
   RAR import and RAR5 password, corruption, cancellation, path conflicts and
   catalog limits. RAR5 preflight accepts the standard skippable main-header
   flag. Legacy solid RARs have a 64 MiB expanded member limit because the
   decoder buffers whole members. The complete import passes through the real
   Linux CLI and the exact MSI-installed Windows CLI under Wine: 55 tracks and
   a saved project. Keep the archive private. Invalid imported language tags
   are left unset rather than making the project unsaveable; existing user
   metadata is preserved.
7. **Windows upgrade naming.** The MSI installs the app under
   `Programs\M4B Editor`, with the canonical Start menu entry and a per-user
   `.m4bproj` Open With registration. The existing UpgradeCode and
   old-slug signed release channel are retained. The old directory contains
   only two MSI-owned compatibility launchers for older updater helpers.
   Windows Installer removes existing owned components during a major upgrade.
   The candidate moves to 0.4.1 because MSI needs a new three-field version
   to upgrade the previous 0.4.0 candidate and stable product. The upgrade from
   the installed 0.4.0 UI candidate, real installed export/import and uninstall
   preserving external data pass under Wine. Other baselines and native
   Windows remain separate acceptance gates. See [local validation](validation-0.4.1.md).
8. **Export incident.** FFmpeg pipes now drain independently of progress
   delivery. Core tests exercise a stderr flood, a bounded tail, a nonzero
   exit, deadline and cancellation. The 15-minute synthetic export test
   verifies the full output and rollback during cancellation. The reported
   63% Windows incident has no confirmed cause.
9. **Diagnostics.** The persistent log is per-user, rotated and limited to
   typed fields. See [Diagnostic logs](diagnostics.md) for locations, export,
   sharing and interpretation.

## Windows installer launch checkbox

The successful full-UI completion dialog offers a default-off
“Lancer M4B Editor” checkbox. Its launch action is attached to Finish only and
guarded by the full interactive-install condition plus the checkbox property.
The compiled MSI tables are covered locally. Actual clicks, cancellation,
failure, passive/silent setup and uninstall still need installed acceptance.

The updater's existing signature, origin, consent and saved-project checks
remain in use. The GUI rechecks cancellation, playback and dirty state at
download completion. The Windows helper rechecks the staged installer hash
after the running app exits. Signed live replacement and relaunch require
native Windows acceptance with the exact release asset and matching channel.
Portable single-EXE remains deferred.

## 0.4.2 — approved development and GitHub CI

The user approved this scope, implementation, push and GitHub CI. The changes
below are implemented locally; hosted packaging and target-platform acceptance
remain to be verified. No release tag or public release is authorized.
The reported export failure is also in scope: the private 0.4.1 Windows log
records FFmpeg exit -12 during encoding at 63.89%. Synthetic tests reproduce
MOV packet-index allocation failure and exercise bounded mux/demux budgets;
the redacted original stderr does not independently prove the incident's cause.

- Provide a `log/` directory containing persistent execution logs for debugging
  on Windows, macOS and Linux. Extend/consolidate the existing diagnostic logger
  rather than introducing an independent duplicate. Record startup, operations,
  warnings and errors with timestamps, application version and useful execution
  context, while excluding credentials and private project/media content.
  Keep logs bounded with rotation and available after restart or a crash where
  possible. Retain the Help actions to open the folder and export diagnostics.
  Define writable installed and portable locations before implementation; do
  not assume the installation directory is writable. Document the actual paths
  and verify log creation, rotation and access on each target platform.
- During M4B export, display elapsed wall-clock time against estimated total
  execution time in the export progress dialog, e.g. `02:15 / ~08:30`.
  This measures export execution, not the audiobook's playback duration.
  Update the estimate from observed progress using a monotonic clock; show
  an estimating state until enough progress exists rather than inventing a
  duration. Include export phases in the estimate where measurable and retain
  the actual elapsed time on completion, cancellation or failure. Localize FR/EN
  labels and test unknown estimates, phase transitions and terminal states.
- Center the welcome message both vertically and horizontally in its available
  content area. Verify resizing and both FR/EN labels.
- Fix the unsolicited project-recovery prompt. Identify why a normal session
  produces a recovery candidate; offer recovery only for a genuinely recoverable
  unsaved state. Preserve crash recovery and never delete or overwrite user
  projects merely to suppress the prompt. Cover clean save/close/relaunch,
  interrupted sessions and restore/dismiss behavior with regression tests.
- Build distributables in GitHub Actions for Windows, macOS and Linux (all three
  explicitly confirmed by the user), separately for each target environment,
  publishing only setup packages and portable ZIPs as downloadable deliverables.
  Confirm CPU architectures and installer formats before implementation.
  A portable ZIP does not imply a single-file executable. Preserve updater
  signatures and required license/source availability; determine how to include
  compliance material and updater metadata without extra user-facing packages.

## 0.5.0 — approved local implementation

- Review the project architecture and introduce a `bin/` directory for external
  runtime tools/libraries, including FFmpeg and related tools. Define discovery
  consistently for development, installed and portable execution on each target;
  preserve pinned versions, integrity checks and licensing.
- Introduce SQLite persistence. Decide which data belongs in the database
  (projects, preferences, recent projects, recovery and/or metadata cache), its
  location, schema versioning and migration/backup strategy before coding.
  Preserve existing projects and the portability guarantees; do not silently
  replace the existing project format without an approved migration design.
- Add online metadata search. Decide providers and searchable fields, then offer
  an explicit result-selection/preview step before applying metadata. Preserve
  user edits, handle offline/network failures, respect provider terms and avoid
  transmitting local audio files without explicit consent.

- Fix the missing-glyph square shown instead of the arrow in the update
  message. Use a reliably rendered icon or supported glyph and verify the
  actual packaged UI on Windows, macOS and Linux.
- Fix the missing-glyph squares in the Project screen's playback buttons.
  Preserve clear playback actions, accessible labels and FR/EN tooltips;
  verify icon rendering in the actual packaged UI on each target platform.
- Add online audiobook cover-image search with result previews and explicit
  selection before applying a cover. Decide image providers and search fields,
  respect their usage terms, handle offline/network failures and preserve the
  current cover until the user confirms a replacement. Do not upload local
  audio files without explicit consent.
- Add a dedicated full audiobook listening screen displaying the cover image
  and playback controls, including resume playback. Persist and restore the
  listening position for the correct audiobook across application restarts;
  coordinate this persistence with the SQLite design. Specify navigation,
  supported audiobook sources/formats and the remaining playback controls
  before implementation. Verify playback, pause/resume, position restoration,
  end-of-book behavior and missing-cover fallback.

- Add an optional variable-bitrate (VBR) audio export mode where supported by
  the selected encoder, alongside the existing bitrate-targeted mode. Expose
  encoder-appropriate quality presets rather than promising an exact VBR
  bitrate or output size. Validate the bundled AAC encoder for M4B and MP3
  encoder on each target platform before defining the supported settings.
  Hide or disable irrelevant controls for FLAC and lossless stream copying;
  requesting VBR for existing AAC must explicitly require re-encoding rather
  than silently keeping the stream-copy path. Preserve existing project
  settings/defaults and test serialization, generated FFmpeg arguments and
  actual encoded output.
- Improve export-time estimation: the user reports an estimate increasing
  from approximately two minutes to more than twenty minutes. Investigate
  progress/phase accounting and observed throughput before attributing a
  cause. Use sufficient warm-up data, smoothing and phase-aware accounting
  (including finalization/verification where measurable), and distinguish
  elapsed, estimated total and remaining time clearly. Display an estimating
  or uncertain state when evidence is insufficient; adapt to genuine speed
  changes rather than freezing or cosmetically clamping the estimate. Cover
  short/long exports, remux/re-encoding, variable processing rates, startup,
  phase changes and terminal states with deterministic tests and real export
  measurements. Read-only analysis of the supplied private Windows 0.4.2 log
  identifies the mechanism: preparation consumes 54.164 seconds but advances
  the fixed global progress range to 45%; encoding then takes 1127.020 seconds
  for the next 50%. The estimator provisionally extrapolates preparation's
  overall rate into later phases, then replaces it with the much slower actual
  encoding rate. Applying the current formula to logged samples reproduces
  approximately 1.99 minutes near preparation completion and 20.38 minutes
  early in encoding; these are reconstructed estimates, not logged UI values.
  The export completes successfully in 1238.603 seconds, including 56.740
  seconds of audio verification. Do not infer an abrupt machine slowdown from
  this phase transition. Avoid predicting encoding cost from preparation's
  fixed percentage weight; retain an explicit unknown estimate until an
  appropriate encoding sample or validated independent cost model exists.
  Keep the private log outside version control and distributable artifacts.
  The user proposes a multi-line timing display separating preparation from
  the rest of the export. Show a Preparation row with its own elapsed time
  and estimated remaining time, and an Encoding/finalization/verification row
  with its own elapsed time and estimated remaining time. Mark pending phases
  as not started, with the estimate unavailable until valid measurements or a
  validated independent model exist; never extrapolate preparation throughput
  into encoding. Retain actual durations for completed rows and a separate
  overall elapsed time. Clearly label all estimates as remaining time, avoid
  presenting a partial sum as a complete overall estimate, localize FR/EN and
  verify phase transitions, remux, cancellation, failures and completion.

The user approved the 0.5.0 implementation with “Partition étendu, go dev.”
The implementation uses a per-user SQLite database for preferences, recents and
listening positions, Open Library for explicit book and cover lookup, sealed
`bin/` media payloads, localized playback labels, optional AAC/MP3 quality
presets, and separate preparation, encoding, finalization and verification
timing rows. See [0.5.0 local validation](validation-0.5.0.md) for the design,
verification results and remaining target-platform gates.

## 0.5.1 — approved Open Library lookup and selection UX

The user approved expanding the local lookup fix. The parser accepts both
Open Library work-key formats, links to the canonical record and allows
retrying an empty or failed search. Search results start unselected. Choosing
a result replaces the title and author when supplied, then imports available
work and edition metadata as the matching details finish. Existing fields stay
in place when the catalog provides no usable value. The dialog discloses the
automatic requests for details and covers.

A selection automatically displays its cached cover or requests one. The
project cover changes only through **Apply this cover**. The permission,
preview and fill-empty controls have been removed. Switching results or
closing the dialog invalidates pending replies. Failed details and covers can
be retried independently.

The public query `Dungeon Crawler Carl` by `matt dinniman` remains the live
reproduction case. The corresponding private archive stays outside fixtures
and artifacts. See [0.5.1 validation](validation-0.5.1.md) for historical
lookup-fix evidence, the expansion checks and remaining platform acceptance.

## 0.5.2 — approved series and volume metadata

The Metadata page has editable **Série / Tome** (FR) and **Series / Volume**
(EN) fields. Version-1 projects store both as separate strings alongside the
title. Older projects open with both fields empty. The read-only MCP
`inspect_project` tool returns the same metadata.

The Open Library selection flow can apply a single unambiguous series from the
matched edition. An explicit trailing ` #N` or ` #N.N` in the dedicated series
field supplies both series and volume; a bare series supplies no volume.
Ambiguous or conflicting numbering is skipped, and titles are never used to
infer a volume. Existing manual series/volume pairs retain their association.

See [metadata compatibility](series-volume.md) for the mappings and provider
coverage and [0.5.2 validation](validation-0.5.2.md) for executed checks.

## Future version — manual diagnostic reporting (version undecided)

Explicitly deferred by the user: the button and the entire remote log-reporting
concept below are excluded from 0.5.0. Grafana Cloud Free remains the selected
service for this future scope; no implementation or service setup is approved.

- Add a user-triggered log-reporting button to help improve the application.
  The user selected Grafana Cloud Free as the destination/service; confirm its
  current ingestion API, quotas, retention and account configuration during
  design rather than assuming plan limits. This is manual diagnostic reporting,
  not approval for automatic telemetry or background uploads. Show the sanitized
  report contents and destination before explicit send confirmation, allow an
  optional problem description and report only successful confirmed ingestion
  as sent. Keep existing local logs and diagnostic export available offline.
  Remove credentials, tokens, personal paths/usernames, project/media names and
  private metadata from outgoing diagnostics; never include audio, covers,
  project files or raw unreviewed FFmpeg stderr. Bound payload size and network
  timeouts, handle offline/quota/service failures without blocking the UI and
  prevent accidental duplicate submissions. Do not embed a shared Grafana
  ingestion credential in distributed desktop binaries: decide a protected
  relay architecture (authentication/abuse controls, rate limits, server-side
  validation and least-privilege upstream access) before implementation.
  Decide button placement, diagnostic fields, retention/deletion policy and
  user-facing privacy notice separately. Test redaction, consent/cancellation,
  secret absence in artifacts, network/error handling and actual test-report
  ingestion/readback without publishing private user logs.
