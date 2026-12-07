# M4B Editor 0.6.1 local validation

## Online lookup

Open Library and Bibliothèque nationale de France (BnF) are enabled by default
for new and migrated application preferences. Settings can disable either
source or both. Changing a source cancels the lookup’s pending work and discards
its results and previews. Only the enabled services receive submitted title and
author text. The application adds no account or credential requirement.

Results represent individual catalogue editions. The table shows cover,
title, author, edition language, volume, publisher, date, format and source.
Each provider returns its own rows. Open Library checks up to 20 editions per
work across up to 12 works with a 30-second search deadline. BnF requests up to
40 SRU UNIMARC editions. Provider feedback distinguishes a bounded search
window from editions that could not be checked. A limited search with no
results reports no matches in the records checked. An explicit unfiltered
retry keeps the title and author. After partial success or failure, the same
search can be retried. Editing the title, author, language or volume removes
the previous rows, selection and pending cover work.

BnF edition language comes from UNIMARC 101$a, and original language comes
from 101$c. Structured 700/701/702 names can supply the author when 200$f is
absent. An explicit author role takes priority over an unambiguous role-free
702 name. Structured 461 and 225 fields supply the series and numeric volume.
Conflicting series or volumes are withheld. A printing statement does not
supply the edition’s publication data. The format uses 200$b or recognized
181/182 RDA content and media combinations from the selected edition.

Catalogue metadata and cover changes require independent explicit application.
Applying changed BnF metadata adds a project-owned source record containing
the provider, record URL and retrieval date, plus the distinct catalogue
update date when available. Existing projects open with an empty source list.
Save and Save As preserve the record alongside the cover reference. The
metadata credit stays in the project file.

The official BnF cover terms authorize reuse with source and retrieval date.
The viewer credits the thumbnail and preview. Applying a BnF cover writes its
credit into the PNG asset, and export retains it in the attached image.
The lookup also provides copyable source credits for catalogue and cover reuse.
See the [BnF cover API terms](https://api.bnf.fr/fr/api-service-couvertures-du-catalogue-general)
and [BnF data reuse terms](https://www.bnf.fr/fr/conditions-de-reutilisations-des-donnees-de-la-bnf).

## Validation scope

Offline tests use synthetic catalogue records and covers. Direct provider
probes in the coding sandbox failed with curl exit 6,
`Could not resolve host: openlibrary.org` and
`Could not resolve host: catalogue.bnf.fr`. Live end-to-end provider validation
is separate from offline integration and installer checks. Native Windows
acceptance remains separate from Wine.

## Baseline checks before parent-review corrections

| Check | Result |
| --- | --- |
| `cargo fmt --all --check` and `git diff --check` | Passed. |
| `cargo test --offline --locked --workspace` | 148 passed and one opt-in long transcode ignored. The long AAC remux and BnF cover export passed. |
| `cargo test --offline --locked -p m4b-editor-desktop` | 96 passed on final lookup code, including rendered progress, result rows, thumbnails, retry and source settings, and SQLite migration and reopen. |
| `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` | Passed on Linux. |
| `cargo clippy --offline --locked --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings` | Passed. |
| `python3 scripts/test-release.py --scratch "$TMPDIR/release-tests"` | 24 passed with WiX and MSI tools, including corresponding-source inventory and private-file exclusions. |
| `cargo build --offline --locked --release --workspace --target x86_64-pc-windows-gnu` | Built the desktop and CLI executables. Both passed the release PE import checks and retain their GUI and console subsystems, respectively. |
| `cargo test --offline --locked --workspace --target x86_64-pc-windows-gnu --no-run` | Linked nine Windows test executables. |

MSI packaging, exact installer and upgrade checks under Wine, and native
Windows acceptance are outside this implementation validation run.

## Parent-review corrections

| Check | Result |
| --- | --- |
| `cargo test --offline --locked -p m4b-editor-desktop online::` | 20 passed, 0 failed, 81 filtered out. Synthetic regressions cover all four query edits after partial provider success or failure, structured BnF fallbacks and conflicts, provider result windows, and credited metadata and covers through Save, Save As and reopen. |
| `cargo test --offline --locked -p m4b-editor-core legacy_project_can_save_and_reopen_series_and_volume` | 1 passed, 0 failed. A project predating the source record reopens and saves. |
| `cargo test --offline --locked -p m4b-editor-core --test ffmpeg credited_bnf_cover_survives_real_export` | 1 passed, 0 failed, 10 filtered out. The attached exported cover retained the PNG source and retrieval date credit. |
| `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` | Passed on Linux. |
| `cargo clippy --offline --locked --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings` | Passed for Windows GNU. |
| `cargo fmt --all --check` and `git diff --check` | Passed. |

The corrections used synthetic fixtures and one Cargo build job. Save As was
exercised through the desktop save path’s project persistence API, using a
different directory and retaining the existing cover asset reference. The
native file picker, live provider requests, full workspace suite, long AAC
test, release build and MSI were outside this correction pass.

## Final local acceptance and publication preflight — 4 December 2026

The supervisor subsequently rebuilt the corrected candidate and exercised real
Open Library and BnF searches in the Linux GUI. Edition selection, separate
metadata and credited-cover application, project save/readback and persisted
source settings passed. Private query examples and screenshots remain in the
ignored local evidence directory, outside corresponding sources.

The exact local MSI passed installation, real bundled-tool exports, upgrade
from the local 0.6.0 MSI, uninstall and external-data preservation under Wine.
Its SHA-256 is
`7058edf3ae89fd9d62586c1f41030711a7fd09f335217c72e5da6b542df36966`.
This does not validate future CI or publicly rebuilt installer bytes.

The publication preflight reran the locked offline workspace suite with the
pinned Linux media tools and serial tests: 154 passed, zero failed, one optional
long transcode ignored. Rustfmt, strict Linux and Windows GNU Clippy, all 24
packaging regressions with WiX/MSI tools, four source-fetch tests, the Windows
test-runner regression and all 21 fixture hashes passed. The lightweight
credential/private-example scan and source-inventory exclusions passed; this
is not the deferred general security audit.

Publication is authorized only on `aruel-perso/m4b-editor`, with branch CI and
exact hosted-installer acceptance before `v0.6.1`, then release CI, pinned-key
manifest verification and public-byte installer acceptance. The compatibility
repository is excluded. No native Windows GUI/hardware certification or live
in-app upgrade is established by the Wine evidence.
