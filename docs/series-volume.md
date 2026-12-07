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

## Open Library

Lookup can import a single distinct, valid series entry from the
search-matched edition. The edition key must match, and any supplied work
links must include the selected work. A bare entry fills Series only. An
explicit trailing ` #N` or ` #N.N` in the edition’s series field fills
Series and Volume together. For example, edition `OL61416418M` lists
`Dungeon Crawler Carl #1`, which fills `Dungeon Crawler Carl` and `1`.
Lookup skips conflicting entries, ambiguous hash numbering and compound
MARC statements. Titles and edition volume properties supply no series
position. Open Library documents Series as a publisher series, which
can differ from a narrative series.

A numbered entry fills a blank pair or adds a missing volume to a
matching series. Lookup preserves any existing volume and its series,
including a manual volume with a blank Series. A bare series can replace
Series when Volume is empty.
[Open Library field guide](https://openlibrary.org/addbook/help) ·
[Edition schema](https://openlibrary.org/type/edition.json) ·
[Example edition](https://openlibrary.org/books/OL61416418M)
