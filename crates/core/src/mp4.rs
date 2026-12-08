//! Write iTunes freeform tags without displacing media data.
//! FFmpeg's mdta mode loses attached pictures on some supported versions.
use crate::*;
use std::io::{Read, Seek, SeekFrom};
const COVER_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Index {
    pub(crate) samples: audio_memory::Samples,
    pub(crate) tracks: std::collections::BTreeMap<u64, u64>,
    pub(crate) table_peak: u64,
    pub(crate) table_allocation: u64,
    pub(crate) classic: bool,
    cover_bytes: u64,
    cover_packets: u64,
}

impl Index {
    // The peak stride allows for temporary buffers and allocator growth
    // while preserving the largest individual allocation separately.
    fn table(&mut self, count: u64, allocation_stride: u64, peak_stride: u64) {
        self.table_allocation = self.table_allocation.max(count * allocation_stride);
        self.table_peak += count * peak_stride;
    }
}

/// Walk box headers and a bounded number of small table records.
pub(crate) fn index_samples(file: &mut fs::File) -> Result<Index> {
    let length = file.metadata()?.len();
    let mut remaining = 8192;
    let mut index = Index::default();
    let mut movies = 0;
    let mut offset = 0;
    let mut ambiguous = false;
    while offset < length {
        let Some(atom) = read_box(file, offset, length, &mut remaining)? else {
            if movies != 0 || offset != 0 {
                ambiguous = true;
            }
            break;
        };
        match &atom.kind {
            b"moov" => {
                movies += 1;
                collect_samples(
                    file,
                    atom,
                    &mut remaining,
                    &mut index,
                    length,
                    &mut ambiguous,
                )?;
            }
            b"free"
                if atom.end - atom.body >= 8
                    && matches!(&read_fields::<4>(file, atom, 4)?, b"mvhd" | b"cmov") =>
            {
                ambiguous = true;
                collect_samples(
                    file,
                    atom,
                    &mut remaining,
                    &mut index,
                    length,
                    &mut ambiguous,
                )?;
            }
            b"ftyp" | b"wide" | b"free" | b"skip" | b"mdat" => (),
            _ => {
                ambiguous = true;
                scan_box(
                    file,
                    atom,
                    &mut remaining,
                    &mut index,
                    None,
                    length,
                    &mut ambiguous,
                    0,
                )?;
            }
        }
        offset = atom.end;
    }
    index.classic = movies == 1 && !ambiguous;
    Ok(index)
}

#[derive(Clone, Copy)]
struct BoxHeader {
    kind: [u8; 4],
    body: u64,
    end: u64,
}

fn read_box(
    file: &mut fs::File,
    offset: u64,
    end: u64,
    remaining: &mut usize,
) -> Result<Option<BoxHeader>> {
    ensure!(
        *remaining > 0,
        "MP4 has too many boxes for audio memory preflight"
    );
    *remaining -= 1;
    if end - offset < 8 {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut header = [0; 8];
    file.read_exact(&mut header)?;
    let (size, width) = match u32::from_be_bytes(header[..4].try_into()?) {
        0 => (end - offset, 8),
        1 if end - offset >= 16 => {
            let mut size = [0; 8];
            file.read_exact(&mut size)?;
            (u64::from_be_bytes(size), 16)
        }
        1 => return Ok(None),
        size => (u64::from(size), 8),
    };
    Ok((width <= size && size <= end - offset).then(|| BoxHeader {
        kind: header[4..].try_into().unwrap(),
        body: offset + width,
        end: offset + size,
    }))
}

fn visit_boxes(
    file: &mut fs::File,
    parent: BoxHeader,
    remaining: &mut usize,
    mut visit: impl FnMut(&mut fs::File, BoxHeader, &mut usize) -> Result<()>,
) -> Result<()> {
    let mut offset = parent.body;
    while offset < parent.end {
        let atom = read_box(file, offset, parent.end, remaining)?
            .context("Invalid MP4 sample-table box")?;
        visit(file, atom, remaining)?;
        offset = atom.end;
    }
    Ok(())
}

#[derive(Default)]
struct TrackTables {
    id: Option<u64>,
    edits: u64,
    sample_count: u64,
    fixed: bool,
    chunks: u64,
    stsc: Option<(BoxHeader, u64)>,
    possibly_unit_timing: bool,
    unit_timing: bool,
    composition_timing: bool,
    pcm_v0: bool,
    audio: bool,
    seen: std::collections::BTreeSet<[u8; 4]>,
}

fn collect_samples(
    file: &mut fs::File,
    movie: BoxHeader,
    remaining: &mut usize,
    index: &mut Index,
    length: u64,
    ambiguous: &mut bool,
) -> Result<()> {
    visit_boxes(file, movie, remaining, |file, atom, remaining| {
        if &atom.kind == b"trak" {
            let mut track = TrackTables::default();
            scan_boxes(
                file,
                atom,
                remaining,
                index,
                Some(&mut track),
                length,
                ambiguous,
                0,
            )?;
            let mut packets = track.sample_count;
            if track.possibly_unit_timing && track.chunks > 0 {
                let (table, count) = track.stsc.context("Missing MP4 chunk mapping")?;
                let (frames, grouped) = chunk_packets(file, table, count, track.chunks, remaining)?;
                packets = if track.audio
                    && track.unit_timing
                    && track.fixed
                    && track.pcm_v0
                    && !track.composition_timing
                    && frames == track.sample_count
                {
                    grouped
                } else {
                    packets.max(frames)
                };
            }
            packets = packets
                .checked_mul(track.edits.max(1))
                .context("MP4 edit list packet count overflow")?;
            index.samples.add(packets)?;
            if let Some(id) = track.id {
                ensure!(
                    index.tracks.insert(id, packets).is_none(),
                    "Duplicate MP4 track ID"
                );
            }
        } else {
            scan_box(file, atom, remaining, index, None, length, ambiguous, 0)?;
        }
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
fn scan_boxes(
    file: &mut fs::File,
    parent: BoxHeader,
    remaining: &mut usize,
    index: &mut Index,
    mut track: Option<&mut TrackTables>,
    length: u64,
    ambiguous: &mut bool,
    depth: usize,
) -> Result<()> {
    ensure!(depth < 12, "MP4 boxes are nested too deeply");
    visit_boxes(file, parent, remaining, |file, atom, remaining| {
        if &parent.kind == b"ilst" && atom.kind[0] == 0 {
            // Numeric mdta item keys can identify QuickTime artwork.
            charge_cover(file, atom, remaining, index)?;
        }
        scan_box(
            file,
            atom,
            remaining,
            index,
            track.as_deref_mut(),
            length,
            ambiguous,
            depth,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn scan_box(
    file: &mut fs::File,
    mut atom: BoxHeader,
    remaining: &mut usize,
    index: &mut Index,
    track: Option<&mut TrackTables>,
    length: u64,
    ambiguous: &mut bool,
    depth: usize,
) -> Result<()> {
    match &atom.kind {
        b"mdia" | b"minf" | b"stbl" | b"edts" | b"udta" | b"ilst" | b"dinf" | b"tref" => {
            if matches!(&atom.kind, b"udta" | b"ilst") {
                let size = atom.end - atom.body;
                ensure!(size <= 32 * 1024 * 1024, "MP4 metadata box exceeds 32 MiB");
                index.table(size, 1, 3);
            }
            return scan_boxes(
                file,
                atom,
                remaining,
                index,
                track,
                length,
                ambiguous,
                depth + 1,
            );
        }
        b"meta" => {
            // FFmpeg searches four-byte boundaries for the metadata handler.
            let size = atom.end - atom.body;
            ensure!(size <= 32 * 1024 * 1024, "MP4 metadata box exceeds 32 MiB");
            index.table(size, 1, 3);
            let mut skip = 0;
            while size > skip + 8 && &read_fields::<4>(file, atom, skip + 4)? != b"hdlr" {
                ensure!(
                    *remaining > 0,
                    "MP4 metadata handler exceeds preflight scan limit"
                );
                *remaining -= 1;
                skip += 4;
            }
            if size <= skip + 8 {
                return Ok(());
            }
            atom.body += skip;
            return scan_boxes(
                file,
                atom,
                remaining,
                index,
                track,
                length,
                ambiguous,
                depth + 1,
            );
        }
        b"keys" => {
            let count = bounded_count(file, atom, 4, 8)?;
            index.table(count, 8, 24);
            index.table(atom.end - atom.body, 1, 2);
            return Ok(());
        }
        b"covr" => {
            charge_cover(file, atom, remaining, index)?;
            return Ok(());
        }
        b"cmov" | b"hoov" => bail!("Unsupported compressed or nonstandard MP4 movie box"),
        b"mvex" | b"moov" | b"trak" | b"moof" | b"traf" | b"trun" | b"tfhd" | b"tfdt" | b"trex"
        | b"sidx" | b"uuid" | b"wave" | b"sinf" | b"schi" | b"senc" | b"saiz" | b"saio"
        | b"pssh" | b"iloc" | b"iinf" | b"iprp" => {
            *ambiguous = true;
            return Ok(());
        }
        _ => (),
    }
    let Some(track) = track else {
        if matches!(
            &atom.kind,
            b"stsz"
                | b"stz2"
                | b"stsc"
                | b"stts"
                | b"ctts"
                | b"co64"
                | b"stco"
                | b"stss"
                | b"stps"
                | b"stsd"
                | b"sgpd"
                | b"sbgp"
                | b"sdtp"
                | b"elst"
        ) {
            *ambiguous = true;
        }
        return Ok(());
    };
    let kind = match &atom.kind {
        b"stz2" => *b"stsz",
        b"co64" => *b"stco",
        _ => atom.kind,
    };
    let (width, allocation_stride, peak_stride) = match &atom.kind {
        b"stsc" => (12, 12, 24),
        b"stco" => (4, 8, 8),
        b"co64" => (8, 8, 8),
        b"stts" | b"ctts" => (8, 9, 24),
        b"stss" | b"stps" => (4, 4, 8),
        b"stsd" | b"dref" => (8, 64, 128),
        b"stsz" | b"stz2" | b"elst" | b"tkhd" | b"hdlr" | b"sdtp" | b"sbgp" | b"sgpd" => (0, 0, 0),
        _ => return Ok(()),
    };
    if !matches!(&kind, b"hdlr" | b"sbgp" | b"sgpd") {
        ensure!(track.seen.insert(kind), "Duplicate MP4 sample-table box");
    }
    if width != 0 {
        let count = bounded_count(file, atom, 4, width)?;
        index.table(count, allocation_stride, peak_stride);
        match &atom.kind {
            b"co64" | b"stco" => track.chunks = count,
            b"stsc" => track.stsc = Some((atom, count)),
            b"stts" if count == 1 => {
                let delta = read_u32(file, atom, 12)?;
                track.unit_timing = delta == 1;
                track.possibly_unit_timing = track.unit_timing || delta > u32::MAX - 480_000;
            }
            b"ctts" => track.composition_timing = count > 0,
            b"stsd" => {
                let size = atom.end - atom.body;
                ensure!(
                    size <= 16 * 1024 * 1024 && count <= 1024,
                    "MP4 sample descriptions exceed limit"
                );
                index.table(size, 1, 2);
                track.pcm_v0 = sample_descriptions(file, atom, count, remaining, ambiguous)?;
            }
            b"dref" => {
                ensure!(
                    atom.end - atom.body <= 1024 * 1024,
                    "MP4 data references exceed limit"
                );
                index.table(atom.end - atom.body, 1, 2);
            }
            _ => (),
        }
        return Ok(());
    }
    match &atom.kind {
        b"tkhd" => {
            let offset = match read_fields::<1>(file, atom, 0)?[0] {
                0 => 12,
                1 => 20,
                _ => bail!("Unsupported MP4 track header version"),
            };
            track.id = Some(u64::from(read_u32(file, atom, offset)?));
        }
        b"hdlr" => track.audio |= &read_fields::<4>(file, atom, 8)? == b"soun",
        b"stsz" | b"stz2" => {
            let size = u64::from(read_u32(file, atom, 4)?);
            let count = u64::from(read_u32(file, atom, 8)?);
            track.fixed = &atom.kind == b"stsz" && size != 0;
            if track.fixed {
                ensure!(
                    size * count <= length,
                    "MP4 fixed sample sizes exceed file length"
                );
            } else {
                let width = if &atom.kind == b"stsz" {
                    32
                } else {
                    size & 0xff
                };
                ensure!(
                    matches!(width, 4 | 8 | 16 | 32)
                        && (count * width).div_ceil(8) <= atom.end - atom.body - 12,
                    "MP4 sample count exceeds its table size"
                );
                index.table(count, 4, 8);
            }
            track.sample_count = count;
        }
        b"elst" => {
            let width = match read_fields::<1>(file, atom, 0)?[0] {
                0 => 12,
                1 => 20,
                _ => bail!("Unsupported MP4 edit list version"),
            };
            let count = bounded_count(file, atom, 4, width)?;
            index.table(count, 24, 48);
            track.edits = count;
            if count <= 64 {
                let time_width = (width - 4) / 2;
                for i in 0..count {
                    let offset = 8 + i * width + time_width;
                    let empty = if time_width == 4 {
                        read_fields::<4>(file, atom, offset)? == [0xff; 4]
                    } else {
                        read_fields::<8>(file, atom, offset)? == [0xff; 8]
                    };
                    if !empty {
                        break;
                    }
                    track.edits -= 1;
                }
            }
        }
        b"sdtp" => {
            read_u32(file, atom, 0)?;
            index.table(atom.end - atom.body - 4, 1, 2);
        }
        b"sbgp" | b"sgpd" => {
            let version = read_fields::<1>(file, atom, 0)?[0];
            let grouping = read_fields::<4>(file, atom, 4)?;
            if &atom.kind == b"sbgp" {
                ensure!(version <= 1, "Unsupported MP4 sample group version");
                index.table(
                    bounded_count(file, atom, 8 + 4 * u64::from(version), 8)?,
                    8,
                    16,
                );
                // HEVC sync groups can expand run lengths independently of stsz.
                *ambiguous |= &grouping == b"sync";
            } else if &grouping == b"sync" {
                ensure!(version <= 2, "Unsupported MP4 sample group version");
                let (offset, width) = if version == 0 {
                    (8, 1)
                } else {
                    let width = u64::from(read_u32(file, atom, 8)?);
                    (
                        12 + 4 * u64::from(version == 2),
                        if width == 0 { 5 } else { width },
                    )
                };
                index.table(bounded_count(file, atom, offset, width)?, 1, 2);
            }
        }
        _ => (),
    }
    Ok(())
}

fn charge_cover(
    file: &mut fs::File,
    atom: BoxHeader,
    remaining: &mut usize,
    index: &mut Index,
) -> Result<()> {
    let size = atom.end - atom.body;
    index.cover_bytes += size;
    ensure!(
        index.cover_bytes <= COVER_BYTES,
        "MP4 compressed covers exceed 16 MiB"
    );
    index.table(size, 1, 2);
    // Each recognized data box can create its own attached-picture stream,
    // even when very little compressed data is present.
    let mut offset = 0;
    while size - offset > 8 {
        ensure!(*remaining > 0, "MP4 cover exceeds preflight scan limit");
        *remaining -= 1;
        let width = u64::from(read_u32(file, atom, offset)?);
        if width < 16
            || width > size - offset
            || &read_fields::<4>(file, atom, offset + 4)? != b"data"
        {
            break;
        }
        if matches!(read_u32(file, atom, offset + 8)?, 13 | 14 | 27) {
            index.cover_packets += 1;
            ensure!(
                index.cover_packets <= 16,
                "MP4 has more than 16 embedded cover packets"
            );
        }
        offset += width;
    }
    Ok(())
}

fn sample_descriptions(
    file: &mut fs::File,
    table: BoxHeader,
    count: u64,
    remaining: &mut usize,
    ambiguous: &mut bool,
) -> Result<bool> {
    let mut offset = table.body + 8;
    let mut grouped_pcm = false;
    for _ in 0..count {
        let entry = read_box(file, offset, table.end, remaining)?
            .context("Invalid MP4 sample description size")?;
        offset = entry.end;
        match &entry.kind {
            b"sowt" | b"twos" | b"raw " | b"mp4a" | b"alac" | b"ac-3" | b"ec-3" | b"Opus"
            | b"fLaC" => {
                if read_fields::<2>(file, entry, 8)? != [0, 0] {
                    *ambiguous = true;
                    continue;
                }
                let mut config = entry;
                ensure!(
                    config.end - config.body >= 28,
                    "Truncated MP4 audio description"
                );
                config.body += 28;
                let mut plain_pcm = true;
                visit_boxes(file, config, remaining, |file, atom, _| {
                    let layout_only = &atom.kind == b"chan"
                        && atom.end - atom.body == 16
                        && read_u32(file, atom, 12)? == 0;
                    plain_pcm &= layout_only;
                    *ambiguous |= !layout_only
                        && !matches!(
                            &atom.kind,
                            b"esds" | b"alac" | b"dac3" | b"dec3" | b"dOps" | b"dfLa" | b"btrt"
                        );
                    Ok(())
                })?;
                grouped_pcm |=
                    count == 1 && plain_pcm && matches!(&entry.kind, b"sowt" | b"twos" | b"raw ");
            }
            // FFmpeg consumes these chapter/subtitle descriptions as data.
            b"text" | b"tx3g" if entry.end - entry.body <= 128 => (),
            _ => *ambiguous = true,
        }
    }
    ensure!(
        offset == table.end,
        "Unexpected bytes in MP4 sample descriptions"
    );
    Ok(grouped_pcm)
}

fn read_fields<const N: usize>(
    file: &mut fs::File,
    atom: BoxHeader,
    offset: u64,
) -> Result<[u8; N]> {
    ensure!(
        offset + N as u64 <= atom.end - atom.body,
        "Truncated MP4 table or box"
    );
    file.seek(SeekFrom::Start(atom.body + offset))?;
    let mut fields = [0; N];
    file.read_exact(&mut fields)?;
    Ok(fields)
}

fn read_u32(file: &mut fs::File, atom: BoxHeader, offset: u64) -> Result<u32> {
    Ok(u32::from_be_bytes(read_fields(file, atom, offset)?))
}

fn bounded_count(file: &mut fs::File, atom: BoxHeader, offset: u64, width: u64) -> Result<u64> {
    let count = u64::from(read_u32(file, atom, offset)?);
    ensure!(
        count <= (atom.end - atom.body - offset - 4) / width,
        "MP4 {} count exceeds its table size",
        String::from_utf8_lossy(&atom.kind)
    );
    Ok(count)
}

fn chunk_packets(
    file: &mut fs::File,
    table: BoxHeader,
    entries: u64,
    chunks: u64,
    remaining: &mut usize,
) -> Result<(u64, u64)> {
    ensure!(
        entries > 0 && entries <= *remaining as u64,
        "MP4 chunk mapping exceeds preflight limit"
    );
    *remaining -= entries as usize;
    let (mut first, mut samples) = (1, 0u64);
    let (mut frames, mut packets) = (0u64, 0u64);
    for i in 0..=entries {
        let (next, per_chunk) = if i == entries {
            (chunks + 1, 0)
        } else {
            let run = read_fields::<12>(file, table, 8 + i * 12)?;
            let next = u64::from(u32::from_be_bytes(run[..4].try_into()?));
            let per_chunk = u64::from(u32::from_be_bytes(run[4..8].try_into()?));
            ensure!(per_chunk > 0 && next <= chunks, "Invalid MP4 chunk mapping");
            (next, per_chunk)
        };
        ensure!(
            if i == 0 { next == 1 } else { next > first },
            "Invalid MP4 chunk run"
        );
        frames += (next - first) * samples;
        packets += (next - first) * samples.div_ceil(1024);
        (first, samples) = (next, per_chunk);
    }
    Ok((frames, packets))
}

fn atom(kind: &[u8; 4], data: &[u8]) -> Result<Vec<u8>> {
    let len = u32::try_from(data.len().checked_add(8).context("Atom size overflow")?)?;
    Ok([len.to_be_bytes().as_slice(), kind, data].concat())
}
fn child(file: &mut fs::File, start: u64, end: u64, kind: &[u8; 4]) -> Result<(u64, u64)> {
    let mut offset = start;
    while offset + 8 <= end {
        file.seek(SeekFrom::Start(offset))?;
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let size = u64::from(u32::from_be_bytes(header[..4].try_into()?));
        ensure!(
            size >= 8 && size <= end - offset,
            "Invalid MP4 metadata atom"
        );
        if &header[4..] == kind {
            return Ok((offset, size));
        }
        offset += size;
    }
    bail!("Missing MP4 metadata container")
}
pub(crate) fn write_freeform(path: &Path, tags: &[(&str, &str)]) -> Result<()> {
    let mut fields = Vec::new();
    for (name, value) in tags.iter().filter(|(_, value)| !value.is_empty()) {
        ensure!(value.len() <= 65536, "MP4 {name} tag too large");
        fields.extend(atom(
            b"----",
            &[
                atom(b"mean", &[&[0; 4][..], b"com.apple.iTunes"].concat())?,
                atom(b"name", &[&[0; 4][..], name.as_bytes()].concat())?,
                atom(
                    b"data",
                    &[&[0, 0, 0, 1, 0, 0, 0, 0][..], value.as_bytes()].concat(),
                )?,
            ]
            .concat(),
        )?);
    }
    if fields.is_empty() {
        return Ok(());
    }
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let length = file.metadata()?.len();
    let mut offset = 0;
    while offset + 8 <= length {
        file.seek(SeekFrom::Start(offset))?;
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let mut size = u64::from(u32::from_be_bytes(header[..4].try_into()?));
        let mut header_size = 8;
        if size == 1 {
            let mut extended = [0; 8];
            file.read_exact(&mut extended)?;
            size = u64::from_be_bytes(extended);
            header_size = 16;
        }
        ensure!(
            size >= header_size && size <= length - offset,
            "Invalid MP4 container size"
        );
        if &header[4..] == b"moov" {
            ensure!(
                offset + size == length && header_size == 8,
                "Freeform tags require trailing MP4 metadata"
            );
            let udta = child(&mut file, offset + 8, offset + size, b"udta")?;
            let meta = child(&mut file, udta.0 + 8, udta.0 + udta.1, b"meta")?;
            ensure!(meta.1 >= 12, "Invalid MP4 metadata");
            let ilst = child(&mut file, meta.0 + 12, meta.0 + meta.1, b"ilst")?;
            let growth = fields.len() as u64;
            let containers = [(offset, size), udta, meta, ilst];
            for &(_, len) in &containers {
                u32::try_from(len.checked_add(growth).context("Atom size overflow")?)?;
            }
            let insertion = ilst.0 + ilst.1;
            let mut cursor = length;
            let mut buffer = [0u8; 65536];
            while cursor > insertion {
                let count = (cursor - insertion).min(buffer.len() as u64) as usize;
                cursor -= count as u64;
                file.seek(SeekFrom::Start(cursor))?;
                file.read_exact(&mut buffer[..count])?;
                file.seek(SeekFrom::Start(cursor + growth))?;
                file.write_all(&buffer[..count])?;
            }
            file.seek(SeekFrom::Start(insertion))?;
            file.write_all(&fields)?;
            for (pos, len) in containers {
                file.seek(SeekFrom::Start(pos))?;
                file.write_all(&u32::try_from(len + growth)?.to_be_bytes())?;
            }
            return Ok(());
        }
        offset += size;
    }
    bail!("Missing MP4 movie metadata")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn boxed(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
        atom(kind, &parts.concat()).unwrap()
    }

    fn scan(bytes: &[u8]) -> Result<Index> {
        use std::io::Write;
        let mut file = tempfile::tempfile()?;
        file.write_all(bytes)?;
        index_samples(&mut file)
    }

    fn movie(tables: &[&[u8]], extra_track: &[u8], extra_movie: &[u8]) -> Vec<u8> {
        let stbl = boxed(b"stbl", tables);
        let minf = boxed(b"minf", &[&stbl]);
        let hdlr = boxed(b"hdlr", &[&[0; 8], b"soun"]);
        let mdia = boxed(b"mdia", &[&hdlr, &minf]);
        let tkhd = boxed(b"tkhd", &[&[0; 12], &1u32.to_be_bytes()]);
        let trak = boxed(b"trak", &[&tkhd, &mdia, extra_track]);
        boxed(b"moov", &[&trak, extra_movie])
    }

    fn words(kind: &[u8; 4], values: &[u32]) -> Vec<u8> {
        atom(
            kind,
            &values
                .iter()
                .flat_map(|value| value.to_be_bytes())
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn rejects_independent_sample_table_and_edit_counts_before_demux() {
        for kind in [
            b"stsc", b"stco", b"co64", b"stts", b"ctts", b"stss", b"stps", b"stsd",
        ] {
            let table = words(kind, &[0, u32::MAX]);
            let error = scan(&movie(&[&table], &[], &[])).err().unwrap();
            assert!(
                error.to_string().contains("count exceeds its table size"),
                "{error:#}"
            );
        }
        for kind in [b"stsz", b"stz2"] {
            let table = words(kind, &[0, if kind == b"stsz" { 0 } else { 4 }, u32::MAX]);
            assert!(scan(&movie(&[&table], &[], &[])).is_err());
        }
        let elst = boxed(b"edts", &[&words(b"elst", &[0x01000000, u32::MAX])]);
        assert!(scan(&movie(&[], &elst, &[])).is_err());
        let keys = words(b"keys", &[0, u32::MAX]);
        assert!(scan(&movie(&[], &[], &keys)).is_err());
    }

    #[test]
    fn charges_separate_tables_and_keeps_fragments_off_the_classic_plan() {
        let stsc = words(b"stsc", &[0, 1, 1, 20, 1]);
        let stco = words(b"stco", &[0, 2, 0, 20]);
        let stts = words(b"stts", &[0, 1, 40, 1024]);
        let ctts = words(b"ctts", &[0, 1, 40, 0]);
        let elst = boxed(b"edts", &[&words(b"elst", &[0, 1, 900, 0, 65536])]);
        let classic = movie(&[&stsc, &stco, &stts, &ctts], &elst, &[]);
        let index = scan(&classic).unwrap();
        assert!(index.classic);
        assert!(index.table_peak >= 24 + 16 + 24 + 24 + 48);
        assert!(index.table_allocation >= 24);
        assert!(
            !scan(&[classic, boxed(b"moof", &[])].concat())
                .unwrap()
                .classic
        );
    }

    #[test]
    fn caps_cover_bytes_across_ilst_entries() {
        let data = vec![0; 8 * 1024 * 1024];
        let first = boxed(b"covr", &[&data]);
        let second = boxed(&1u32.to_be_bytes(), &[&data, &[0]]);
        let list = boxed(b"ilst", &[&first, &second]);
        let handler = boxed(b"hdlr", &[&[0; 12]]);
        let meta = boxed(b"meta", &[&[0; 4], &handler, &list]);
        let error = scan(&movie(&[], &[], &meta)).err().unwrap();
        assert!(error.to_string().contains("compressed covers"));
    }

    #[test]
    fn fixed_pcm_groups_packets_per_chunk_and_rejects_bad_chunk_runs() {
        let pcm = boxed(b"sowt", &[&[0; 28], &words(b"chan", &[0, 0, 0, 0])]);
        let stsd = boxed(b"stsd", &[&0u32.to_be_bytes(), &1u32.to_be_bytes(), &pcm]);
        let stsz = words(b"stsz", &[0, 2, 3074]);
        let stts = words(b"stts", &[0, 1, 3074, 1]);
        let stco = words(b"stco", &[0, 3, 0, 10, 20]);
        let stsc = words(b"stsc", &[0, 2, 1, 1025, 1, 3, 1024, 1]);
        let media = boxed(b"mdat", &[&[0; 6148]]);
        let index = scan(
            &[
                media.clone(),
                movie(&[&stsd, &stsz, &stts, &stco, &stsc], &[], &[]),
            ]
            .concat(),
        )
        .unwrap();
        assert!(index.classic);
        // Two chunks each need two packets and the last chunk needs one.
        assert_eq!(index.tracks[&1], 5);
        let bad = words(b"stsc", &[0, 2, 1, 1025, 1, 1, 1024, 1]);
        assert!(
            scan(&[media, movie(&[&stsd, &stsz, &stts, &stco, &bad], &[], &[])].concat()).is_err()
        );
    }

    #[test]
    fn large_trailing_movie_is_rewritten_without_moving_media() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.m4b");
        let ilst = atom(b"ilst", &[]).unwrap();
        let meta = atom(b"meta", &[&[0; 4][..], &ilst].concat()).unwrap();
        let udta = atom(b"udta", &meta).unwrap();
        let free = atom(b"free", &vec![7; 17 * 1024 * 1024]).unwrap();
        let moov = atom(b"moov", &[udta, free].concat()).unwrap();
        let media = atom(b"mdat", b"media bytes").unwrap();
        fs::write(&path, [&media[..], &moov].concat()).unwrap();
        write_freeform(&path, &[("publisher", "Publisher")]).unwrap();
        let result = fs::read(&path).unwrap();
        assert_eq!(&result[..media.len()], media);
        assert!(result.windows(9).any(|w| w == b"Publisher"));
        assert_eq!(
            result.len() as u64,
            media.len() as u64
                + u32::from_be_bytes(result[media.len()..media.len() + 4].try_into().unwrap())
                    as u64
        );
    }
}
