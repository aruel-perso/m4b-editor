# Long classic M4B exports — 0.6.2 analysis

Classic MP4 muxing retains an index proportional to the number of encoded audio
packets. The prior 256 MiB allocation ceiling rejected valid long AAC books.
The failure is reproducible with the bundled FFmpeg 8.0.1 and synthetic AAC;
it is not sufficient evidence of exhausted physical RAM.

## Implementation

- Plan bounded mux, source probing and full-verification budgets independently.
- Base transcoding on staged 48 kHz AAC packet density; use accounted source
  sample tables and actual mapped streams for copy operations.
- Admit operations before costly preparation, retaining safety limits and
  reporting insufficient resources rather than saturating a fixed ceiling.
- Keep classic M4B output; do not silently switch to fragmented MP4.
- Preserve strict cover limits, account for source sample tables, and reject
  error-level probe/index diagnostics even with a zero process exit status.
- Verify decoded audio coverage before publishing the output.

Linux admission includes the effective cgroup hierarchy and clean inactive
file cache only, with a safety reserve. Windows uses available-memory reporting.
See [testing](testing.md) for precise policy limits and platform constraints.

## Evidence and boundaries

The application-level 100-hour synthetic classic AAC M4B acceptance passed,
including full decode, chapter and metadata checks. Separate file-size testing
exercises offsets beyond 4 GiB; its current status is recorded in the
[0.6.2 validation record](validation-0.6.2.md).

An initial large-file fixture replayed AAC edit lists on every seed loop,
creating missing decoded samples despite a continuous declared duration. A
short reproduction establishes the problem before application export. The
synthetic generator now ignores the seed edit list and has a no-deficit
coverage regression; production input handling and integrity checks are not
relaxed by that fixture-specific setting.

Synthetic acceptance does not certify every player or every user audiobook.
Private input names, raw logs and machine-specific records are excluded from
published sources. RAR and language-tag changes are outside this correction.
