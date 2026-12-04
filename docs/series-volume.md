# Series and volume metadata

Use **Series** and **Volume** in Metadata (**Série** and **Tome** in French).
Both fields are optional text. Volume can be `1.5`, `II`, or `Hors-série`.
Each field accepts up to 512 UTF-8 bytes with no control characters or
surrounding whitespace. Clear the field to remove its value from the next
export. Version-1 projects store the fields under `metadata.series` and
`metadata.volume`. Projects that omit the keys load with empty values.
The existing read-only MCP `inspect_project` result includes both keys.

## Audio files

| Format | Series | Volume |
| --- | --- | --- |
| M4B (MP4) | iTunes freeform `----:com.apple.iTunes:series` | iTunes freeform `----:com.apple.iTunes:volume` |
| MP3 | ID3v2 user text frame `TXXX` with description `series` | ID3v2 user text frame `TXXX` with description `volume` |
| FLAC | Vorbis comment `series` | Vorbis comment `volume` |

The editor reads these keys case-insensitively as format-level metadata.
M4B writes the same UTF-8 freeform atom layout used for the publisher. MP3
and FLAC use FFmpeg's custom text-tag handling. Empty fields are omitted.
A reader needs to support custom tags and recognize these keys to display or
retain them. Player-specific series grouping depends on that reader. Title,
album, track and disc fields keep their existing meanings.

Opening an M4B reads its tags directly. The first batch of audio tracks can
fill blank project fields when the series tags agree. A named series gets a
volume only from tracks that also carry that series, and their nonempty volume
tags must agree. Volume-only tags can fill an empty Volume when the batch and
the project have no series. Import trims tags and drops both tags from a
track when its series is invalid, so the associated volume cannot become
a volume-only tag. Import preserves manual entries. Later batches retain
existing project metadata.

## Open Library in 0.6.0

Search starts with both filters off. For a filtered search, the editor checks
up to 20 returned editions per work in a batch of up to 12 works. The chosen
edition must satisfy every active filter. The language filter accepts a
single confirmed edition language. Edition language must come from the
edition’s language records. Unknown and multilingual entries are excluded
when a language filter is active.

The series field can supply a position when one unambiguous entry ends in
` #N`, ` #N.N`, or a MARC series delimiter followed by a decimal number. The
filter compares decimal positions without rounding. Unknown entries,
conflicting series positions and special labels are excluded when a volume
filter is active. The catalog can supply a publisher series even when the
author uses a different narrative series. [Open Library field guide](https://openlibrary.org/addbook/help)

Select a row to preview its data. Apply selected metadata commits the checked
fields. A numbered Series and Volume are a single selection so a replacement
keeps the two values associated. A bare series can fill or replace Series if
Volume is blank. It leaves an existing pair intact if the incoming series
name differs. Cover application remains an independent action.
