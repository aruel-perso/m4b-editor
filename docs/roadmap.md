# Roadmap

## 0.6.2 — Long classic M4B exports

Adaptive memory budgets, early resource admission and decoded-coverage checks
are implemented for classic M4B exports. The application-level 100-hour
synthetic acceptance passed. The corrected >4 GiB fixture and exact packaged
platform artifacts remain release gates. Private batch inputs and logs are
not part of public source distributions; their reprocessing is separate from
synthetic and packaged acceptance. RAR and language-tag changes are excluded.

See the [technical analysis](conversion-batch-0.6.2.md) and
[release validation](validation-0.6.2.md).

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

The supervisor retains the live reproduction case. The query and private
archive stay outside fixtures and artifacts. See [0.5.1 validation](validation-0.5.1.md) for historical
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

## 0.6.0 — approved local development

The user approved implementation and local Windows MSI delivery. Development
started on 2026-12-03 on `dev/0.6.0-local`. The items below retain their planning
wording. The approved decisions, implemented behavior and executed local checks
are recorded in [0.6.0 validation](validation-0.6.0.md). Native acceptance and
the deferred security audit remain separate gates.

1. **Track-order buttons.** Fix the square/missing-glyph rendering on the
   controls whose French tooltips are `Monter la piste` and `Descendre la piste`.
   Use reliably rendered icons or controls while retaining tooltips,
   accessibility labels and the existing track/chapter reorder behavior.
2. **Audiobook language metadata.** Expose editable book language on the
   Metadata page and retrieve a reliable language from the selected online
   edition. Distinguish book language from interface language. Inventory the
   existing model, serialization and audio-tag mappings before adding fields;
   preserve old projects and do not guess missing or ambiguous source values.
3. **Tabular online results and explicit field selection.** Display metadata
   search results in a table and let the user choose which supplied information
   to retain/apply and which to reject. This changes the current automatic
   metadata replacement behavior: browsing/selecting a result must not silently
   apply rejected fields. Preserve current project values for excluded or absent
   source fields. Keep series/volume association coherent, cover choice
   explicit, and delayed replies scoped to the current selection. The precise
   table layout and initial checkbox states remain to be confirmed in the
   development recap.
4. **Language-aware search.** Let the user choose a language to refine online
   metadata results and resolve the matching edition rather than importing a
   different-language edition's details. Missing language, multilingual results,
   the no-filter choice and default selection need explicit rules. Do not mix
   this filter with interface language or silently change book metadata.
5. **VBR by default.** Select VBR by default for exports whose encoders support
   it (AAC/M4B and MP3), keeping bitrate-targeted export selectable. Preserve
   explicitly saved choices; define migration/default behavior for old projects
   and the default quality preset before implementation. FLAC/lossless copy
   must not acquire irrelevant VBR controls.
6. **Metadata-only M4B export.** Provide an explicit action to write updated
   metadata to an existing M4B without re-encoding its audio. Keep it separate
   from the default VBR/re-encoding path. Specify the editable tag/chapter/cover
   scope and output/overwrite UX before implementation. Preserve the source by
   default, use safe staged publication and verify identical compressed audio
   packets, audio stream properties and chapter/media preservation; metadata
   editing may rewrite/remux the container without recoding the audio.
7. **Updater version transition display.** The user reports that the arrow in
   `0.4.2 → 0.5.2` renders as a square in the application. Include this surface
   in the 0.6.0 missing-glyph fixes alongside the track-order buttons. Ensure
   the current and target versions remain clearly readable in the actual
   update-available dialog in both FR and EN, using reliably supported text or
   a drawn icon rather than assuming a Unicode arrow is present in the font.
   Recheck the current implementation before changing it: this is a reported
   display defect, not yet a reproduced cause. Preserve startup check policy,
   update consent and signature/handoff guards.
8. **Volume-number search filter.** Add an optional audiobook volume-number
   filter to online metadata search, combinable with the language filter.
   Match reliable series-position metadata, not an edition number or a number
   guessed from a title. Do not silently write the search criterion into the
   project metadata. Define provider support and handling of missing or
   ambiguous volume data, fractional volumes and special labels in the
   development recap; do not promise an upstream filter the provider lacks.
   Plan regressions for matching/nonmatching volumes, absent or conflicting
   numbering, and combined language/volume filtering.
9. **Merge Project into Book navigation.** Remove the separate `Projet` /
   `Project` screen, not the top-level Project menu or its save/import/export
   capabilities. Move the current `Écouter` / `Listen` navigation entry to the
   first row and rename it `Livre` (English label to confirm in the recap).
   This screen must retain listening/cover/position behavior and receive all
   controls and details from the former Project screen, except the persistent
   archive-password field. The initial inventory includes audio-stream
   inspection/selection/application, audio/archive import, the track list with
   technical details, reorder/remove/play actions and pre-listening controls.
   Reconcile duplicate playback controls rather than losing functionality.
   Review the full current screen before implementation; preserve chapters,
   unsaved-change and busy guards, saved cursors and project-specific settings.
10. **Password prompt on encrypted archive import.** Remove the always-visible
    `Mot de passe archive` field. When an imported archive needs a password,
    show a dedicated localized prompt, request the password for that archive,
    and continue import only after confirmation. Plan wrong-password feedback,
    retry and cancellation without partially imported tracks/assets or loss of
    existing project state. Do not prompt for ordinary unencrypted archives or
    misreport corruption/unsupported formats as a password error. Passwords
    must remain masked, transient, absent from saved projects/preferences,
    filename templates, diagnostics and published test material. Multi-archive
    password scope and encrypted-header discovery require explicit handling.
11. **Output filename composer on Book.** Add a filename field to `Livre` in
    which the user can type literal text and drag metadata labels into the
    desired positions. Display the available metadata as a horizontal row of
    labels, each with a distinct color and readable field name. Support mixed
    text, separators and metadata tokens, with arrangements such as
    `[Author] - [Series] [Volume]` and
    `[Author] - [Series] [Volume] - [Title]`. Preserve the exact user examples
    only in ignored local planning material, not public fixtures or GitHub.
    Specify available metadata, insertion/reorder/removal/editing interactions,
    token-versus-current-value behavior, preview, empty fields, separators and
    persistence scope in the development recap. Do not silently modify book
    metadata to achieve a filename or automatically strip title text.
    Keep filename construction separate from the destination directory and
    format extension, validate cross-platform filenames and path traversal,
    preserve meaningful Unicode, and retain collision/overwrite consent and
    source-file protection. Apply naming consistently to normal and
    metadata-only export without changing their encoding semantics. A live
    resolved-name preview is a recommendation to validate, not an already
    approved UI detail.
12. **Graphical update mini-window.** Replace the user-visible BAT/PowerShell
    console flow with a small graphical updater window displaying the software
    icon. The image must progressively fill according to real download bytes,
    not a timed/fabricated animation. Show download, verification, installation,
    completion and actionable failure as distinct states; do not imply that
    download completion means installation succeeded. Define indeterminate
    behavior when the download size is unknown, cancellation boundaries and
    relaunch behavior in the development recap. The final implementation must
    not expose a script/console window; helper technology remains a design
    decision, not a requirement to remove safe native installer internals.
13. **Silent integrated update with existing-data preservation.** An update
    initiated through the integrated updater must install without displaying
    the installer wizard or its passive progress UI. Retain the graphical
    updater as the user-facing progress/error surface. Preserve existing
    projects, media, preferences, recents and listening positions; use safe
    versioned migrations instead of resetting user state. After successful
    installation, reopen the updated app with the preserved data; avoid a
    second launch from the MSI finish checkbox. Failed/cancelled updates must
    report a recoverable error and preserve the previous usable installation
    where technically feasible. Automatic execution of an already authorized
    update does not by itself authorize unattended installation on detection:
    keep the existing explicit Update action/consent unless the user changes
    that policy. Retain original-key signature/hash/origin verification, saved
    project/idle-worker guards and pending SQLite flush before handoff. Silent
    installation must not bypass mandatory OS security/elevation prompts.
    Specify platform scope and installed versus portable behavior before
    implementation; do not silently promise an automatic Linux updater where
    the current release supports only manual package installation.
14. **Book and per-track bitrate display.** On the `Livre` screen, display
    the overall book audio bitrate and the audio bitrate for each track, with
    explicit units (kb/s). These describe the loaded audio, not the configured
    export target. Define the overall value as a meaningful average across
    the book rather than a sum or an unweighted mean of track rates; confirm
    the exact calculation and source of measurements in the development recap.
    Handle VBR as an average, mixed track rates, selected audio streams,
    unavailable bitrate/duration and empty projects without fabricated values
    or misleading zeroes. Distinguish measured, reported and estimated values
    where applicable; do not treat container/cover overhead as audio bitrate.
    Refresh the summary after track additions/removals or stream changes.
    Planned verification: visible overall/per-track values on the actual Book
    screen, single-track and unequal-duration multi-track cases, CBR/VBR and
    mixed rates, unavailable information, and consistency with media probing.

The user's concrete online reference is recorded only in the Git-ignored
`tests-local/` area. Do not copy its URL, edition identifier or downloaded
record into tracked documentation, source, fixtures, logs intended for GitHub,
CI artifacts or published corresponding-source payloads. Use unrelated synthetic
or redistributable fixtures for public regression tests.

Planned verification: visible/reliable reorder controls and actual reordering;
book-language editing, persistence and tag round trips independently of UI
language; tabular selection with per-field accept/reject, cancel and delayed
A/B/A replies; language filter matched-edition behavior and missing-language
cases; VBR defaults without overwriting explicit choices; metadata-only M4B
export with packet-level audio identity, metadata readback, failure rollback
and no-overwrite protections. Also verify the first-row Book screen retains
all former Project and Listen capabilities with no permanent password field;
passwordless/encrypted imports, wrong-password retry and cancel rollback;
filename text/token drag-and-drop, empty metadata, Unicode, collisions and
resolved names in actual exported files. For the new updater flow, verify
actual byte-driven icon fill, all phase/error states, absence of console and
installer UI, exactly one relaunch, and an actual old-to-new installed upgrade
with unchanged external data plus migrated preferences/recents/listening state.
Exercise network interruption, bad signature/hash, state contention and failed
installation without weakening rollback/data-preservation guarantees. Native
GUI/update acceptance and security audit remain outstanding separately. This scope authorizes local development and
MSI delivery only.

## 0.6.1 — metadata search, editions and additional source (local development approved)

The user approved the bounded development recap: local Windows development and
MSI delivery, no commit/push/publication. Preserve all existing 0.6.0 work.
Implement the requirements below, with one result row per edition, first-column
cover thumbnails, publisher/date/format descriptors when available, source
attribution and combined search without automatic cross-source record merging.
Both Open Library and BnF are enabled by default for new and existing settings;
persist their independent application-wide choices. Show progress beside Search,
filter-exclusion versus no-match feedback, and explicit retry without filters.
BnF cover reuse conditions remain a gate, not implied by download success.
Verify regression tests, provider access, UI, Windows builds, exact MSI install,
upgrade and real operation/uninstall under Wine, with native Windows acceptance
reported separately. Exclude Google Books integration, publication, unrelated
features and the general security audit.

Historical planning details follow; choices resolved by this approved recap
override the earlier open-choice wording below.

- Keep visible feedback next to Search throughout the request and edition
  checks; distinguish searching, checking filters, completion and network
  failure. Do not leave a disabled button and an unexplained empty table as
  the only apparent response. Use real activity/counts, not invented progress.
- When no results survive, distinguish no title/author matches from matches
  excluded because the requested language or volume is absent, unconfirmed or
  different. Explain that missing catalogue metadata does not prove that the
  requested edition does not exist.
- Make it easy to retry without the restrictive filters while retaining title
  and author. Never silently relax an active filter or infer a volume from
  the title, nor label an unknown-language edition as matching a language.
- Preserve matched-edition consistency, cancellation, stale-reply protection,
  explicit field application and existing network/resource protections.

Additional user requirements for 0.6.1 — edition-aware metadata lookup table:

- Include book editions in the search/results workflow, making it possible to
  identify and select the edition whose metadata will be previewed/applied,
  rather than showing only an undifferentiated work-level result. Keep the
  edition, language, volume and applied metadata consistent with that selection.
- Display book-cover thumbnails in the first column of the metadata results
  table. Show a bounded placeholder for missing/unavailable covers; load images
  without blocking interaction and prevent late replies from attaching a cover
  to a different edition or a newer search. Thumbnail display must not implicitly
  apply or persist a cover to the project.
- Clarify in the development recap which edition descriptors to display
  (publisher, publication date, edition label or format) and how multiple
  editions are presented/selected. These details remain open, not approved
  defaults. Preserve existing metadata columns and per-field application.
- Planned verification: multiple editions of one work; missing edition details;
  first-column cover layout with present/missing/failed images; slow cover
  responses, selection changes and new searches; selected-edition metadata
  consistency and no project change from merely displaying a thumbnail.

Additional user requirement for 0.6.1 — alternatives to Open Library:

- User-selected additional source: the Bibliothèque nationale de France (BnF)
  alongside Open Library for 0.6.1. This records the provider choice; the
  development recap and explicit implementation approval remain required.
  No account creation, paid service or scraping is authorized.
- Use the official BnF Catalogue général SRU interface, accessible without
  authentication. Live read-only probes successfully retrieved French-edition
  metadata, a structured series position and a decodable cover image. These
  provider probes do not establish application integration or cover reuse rights.
  Prefer structured UNIMARC data for edition identity, language, publisher,
  publication date, series/volume and descriptions; normalize equivalent
  bibliographic language codes without confusing original and edition language.
- Clearly distinguish printed-book records from audiobook editions: never
  infer a narrator, audio publisher, duration or audio-specific edition from a
  printed record. Preserve selection/preview and explicit application, including
  independently applying the cover. Verify cover reuse conditions before
  shipping cover retrieval; do not represent successful download as permission.
- Google Books remains an unselected candidate, not required for this source
  addition. Live unauthenticated probes returned HTTP 429; access and result
  coverage still require validation with an appropriately configured API key.
  Investigate audiobook-specific catalogues separately only where permitted
  access and reuse are established. Keep private real-book probe data out of
  tracked fixtures, documentation and published source payloads.
- User requirement — source choice belongs in application Settings. Provide
  independent enable/disable choices for Open Library and BnF, allowing one or
  both sources. Persist the choice as an application-wide preference across
  restarts, not in individual book projects. Search only enabled sources and
  explain the no-source-selected state without silently enabling a provider.
  A disabled provider must not receive new query or cover/detail requests;
  specify cancellation/invalidation of in-flight replies when settings change.
  Default selections for new installs and migration of existing preferences
  remain to be approved in the development recap. Do not expose Google Books
  as an operational source before its integration is approved and validated.
- Identify the source of each result and keep its edition identity, cover and
  metadata together. Preserve explicit preview/application and handle missing
  fields without fabricating language or volume. Decide combined search versus
  explicit fallback and duplicate-edition presentation in the development
  recap; do not silently merge conflicting provider records.
- Planned Settings verification: Open Library only, BnF only, both enabled and
  neither enabled; persistence across restart, existing-preference migration,
  changes while searches/details/covers are pending, and no new requests to
  disabled providers. Check localized controls and unchanged project files.
- Disclose which services receive the submitted query. Keep credentials out of
  distributed binaries and diagnostics, retain bounded nonblocking requests and
  isolate a provider's timeout/quota/failure from other usable results.
- Planned verification: independent provider success/failure, unavailable keys,
  quota/timeouts, mixed and duplicate editions, source attribution, FR/EN UI,
  missing metadata/covers, filtering and stale replies. Keep routine regression
  tests synthetic/offline; report real provider checks separately.

Technical decisions for the development recap: exact FR/EN status wording,
placement and retry interaction; bounded request duration/cancellation and
whether the edition search window needs adjustment; selected additional
providers and their access constraints. No exhaustive catalogue coverage is
promised.

Verification to plan: synthetic title/author matches with all editions excluded
by language, volume or their combination; missing/ambiguous catalogue fields;
no base matches; slow replies, timeout, provider errors and cancellation;
visible in-progress and terminal feedback in the actual dialog; retry without
filters retaining the query; stale replies after editing or closing. Keep
private real-book references out of versioned tests and publication artifacts.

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
