use super::*;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader};

// Disambiguate an explicitly empty description from older files that use comment as a fallback.
pub(crate) const DESCRIPTION_CLEARED: &str = "m4b_editor_description_cleared";
const MODELED_TAGS: &[&str] = &[
    "title",
    "album",
    "artist",
    "album_artist",
    "composer",
    "description",
    "genre",
    "date",
    "copyright",
    "publisher",
    "language",
    "series",
    "volume",
    DESCRIPTION_CLEARED,
];

pub(crate) struct CopyPlan {
    audio: Vec<Value>,
    embedded_cover: Option<u32>,
    pub(crate) global_tags: Vec<(String, String)>,
    pub(crate) source_chapters: Vec<(Chapter, u64)>,
}

fn index(stream: &Value) -> Result<u32> {
    Ok(stream["index"]
        .as_u64()
        .context("No stream index")?
        .try_into()?)
}

pub(crate) fn chapters(document: &Value) -> Result<Vec<(Chapter, u64)>> {
    document["chapters"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|chapter| {
            let milliseconds = |key| -> Result<u64> {
                let time = chapter[key]
                    .as_str()
                    .context("Missing chapter timestamp")?
                    .parse::<f64>()?;
                ensure!(
                    time.is_finite() && (0. ..1e9).contains(&time),
                    "Invalid chapter timestamp"
                );
                Ok((time * 1000.).round() as u64)
            };
            Ok((
                Chapter {
                    start_ms: milliseconds("start_time")?,
                    title: tag(&chapter["tags"], "title"),
                },
                milliseconds("end_time")?,
            ))
        })
        .collect()
}

impl CopyPlan {
    pub(crate) fn inspect(project: &Project, document: &Value) -> Result<Self> {
        let track = &project.tracks[0];
        ensure!(
            tag(&document["format"], "format_name")
                .split(',')
                .any(|name| name == "mov"),
            "Metadata-only export requires an M4B (MP4) container"
        );
        let streams = document["streams"]
            .as_array()
            .context("No source streams")?;
        let source_chapters = chapters(document)?;
        let mut audio = Vec::new();
        let mut embedded_cover = None;
        let mut chapter_track = false;
        for stream in streams {
            match stream["codec_type"].as_str() {
                Some("audio") => audio.push(stream.clone()),
                Some("video") if stream["disposition"]["attached_pic"] == 1 => {
                    ensure!(
                        embedded_cover.replace(index(stream)?).is_none(),
                        "Metadata-only export supports one embedded cover"
                    );
                }
                // The MOV muxer regenerates its chapter track from the chapter list.
                Some("data")
                    if stream["codec_tag_string"] == "text"
                        && tag(&stream["tags"], "handler_name") == "SubtitleHandler"
                        && !source_chapters.is_empty()
                        && !chapter_track =>
                {
                    chapter_track = true
                }
                _ => bail!("Metadata-only export cannot preserve an auxiliary source stream"),
            }
        }
        ensure!(!audio.is_empty(), "No source audio");
        if let Some(selected) = track.stream_index {
            let position = audio
                .iter()
                .position(|stream| stream["index"] == selected)
                .context("Selected audio stream is missing")?;
            let stream = audio.remove(position);
            audio.insert(0, stream);
        }
        if project.cover.as_ref() != Some(&track.path) {
            embedded_cover = None;
        }
        let global_tags = document["format"]["tags"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, _)| {
                !MODELED_TAGS
                    .iter()
                    .chain(["major_brand", "minor_version", "compatible_brands"].iter())
                    .any(|known| key.eq_ignore_ascii_case(known))
            })
            .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
            .collect();
        Ok(Self {
            audio,
            embedded_cover,
            global_tags,
            source_chapters,
        })
    }

    pub(crate) fn embedded_cover(&self) -> Option<u32> {
        self.embedded_cover
    }

    pub(crate) fn map_audio(&self, args: &mut Vec<std::ffi::OsString>) -> Result<()> {
        for (output, stream) in self.audio.iter().enumerate() {
            let index = index(stream)?;
            args.extend(["-map".into(), format!("0:{index}").into()]);
            let active: Vec<_> = stream["disposition"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| (value == 1).then_some(name.as_str()))
                .collect();
            args.extend([
                format!("-disposition:a:{output}").into(),
                if active.is_empty() {
                    "0".into()
                } else {
                    active.join("+").into()
                },
            ]);
        }
        Ok(())
    }

    pub(crate) fn has_comment(&self) -> bool {
        self.global_tags
            .iter()
            .any(|(key, value)| key.eq_ignore_ascii_case("comment") && !value.is_empty())
            || !tag(&self.audio[0]["tags"], "comment").is_empty()
    }

    pub(crate) fn missing_tags<'a>(&'a self, output: &Value) -> Vec<(&'a str, &'a str)> {
        self.global_tags
            .iter()
            .filter(|(key, _)| tag(&output["format"]["tags"], key).is_empty())
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect()
    }

    pub(crate) fn verify(
        &self,
        backend: &DesktopFfmpeg,
        source: (&Path, u64),
        output: (&Path, u64),
        document: &Value,
    ) -> Result<()> {
        for (key, value) in &self.global_tags {
            ensure!(
                tag(&document["format"]["tags"], key) == *value,
                "Metadata-only export cannot preserve source tag '{key}'"
            );
        }
        let output_streams: Vec<_> = document["streams"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|stream| stream["codec_type"] == "audio")
            .collect();
        ensure!(
            output_streams.len() == self.audio.len(),
            "Audio stream count changed during metadata export"
        );
        for (position, (original, actual)) in self.audio.iter().zip(output_streams).enumerate() {
            let source_index = index(original)?;
            let output_index = index(actual)?;
            let supported = |key| original[key] == actual[key];
            let mut original_tags = original["tags"].clone();
            let mut actual_tags = actual["tags"].clone();
            if position == 0 {
                for tags in [&mut original_tags, &mut actual_tags] {
                    if let Some(tags) = tags.as_object_mut() {
                        tags.retain(|key, _| !key.eq_ignore_ascii_case("language"));
                    }
                }
            }
            ensure!(
                ["codec_name", "codec_tag_string", "profile", "sample_rate", "channels",
                 "channel_layout", "sample_fmt", "bits_per_sample", "bits_per_raw_sample",
                 "initial_padding", "time_base", "start_pts", "duration_ts", "disposition",
                 "side_data_list"].into_iter().all(supported)
                    && original_tags == actual_tags
                    && packet_digest(backend, source, source_index)? == packet_digest(backend, output, output_index)?,
                "Metadata-only export cannot preserve audio stream {source_index} properties, timing or compressed packets"
            );
        }
        if self.embedded_cover.is_some() {
            let original = backend.cover_fingerprint_at(source.0, source.1);
            ensure!(
                original.is_some() && original == backend.cover_fingerprint_at(output.0, output.1),
                "Embedded cover changed during metadata export"
            );
        }
        Ok(())
    }
}

fn packet_digest(
    backend: &DesktopFfmpeg,
    (path, max_alloc): (&Path, u64),
    index: u32,
) -> Result<[u8; 32]> {
    let (packets, stderr, status) = jobs::capture_stdout_until(
        command(&backend.ffprobe)
            .args([
                "-v", "error", "-max_alloc", &max_alloc.to_string(), "-max_pixels", AUDIO_PROBE_MAX_PIXELS,
                "-select_streams", &index.to_string(), "-show_packets", "-show_streams",
                "-show_data_hash", "sha256", "-show_entries",
                "packet=pts,dts,duration,size,flags,data_hash:packet_side_data=side_data_type,skip_samples,discard_padding,skip_reason,discard_reason:stream=extradata_hash",
                "-of", "compact=p=1:nk=0", "-i",
            ])
            .arg(path),
        &backend.job,
        Duration::from_secs(86400),
        |pipe| {
            std::thread::spawn(move || {
                let mut digest = Sha256::new();
                let mut count = 0u64;
                let mut hashes = 0u64;
                for line in BufReader::new(pipe).lines() {
                    let line = line?;
                    if line.starts_with("stream|") {
                        if let Some(extra) = line.split('|').find(|field| field.starts_with("extradata_hash=")) {
                            digest.update(extra);
                        }
                        continue;
                    }
                    // Older FFprobe prints the packet hash on a continuation line when
                    // side data is present. Hash it along with the packet and side data.
                    if line.starts_with("packet|") {
                        count += 1;
                        if !line.split('|').any(|field| field.strip_prefix("size=").is_some_and(|size| size.parse::<u64>().is_ok())) {
                            return Err(std::io::Error::other("Missing audio packet size"));
                        }
                    }
                    for hash in line.split('|').filter_map(|field| field.strip_prefix("data_hash=SHA256:")) {
                        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                            return Err(std::io::Error::other("Invalid audio packet digest"));
                        }
                        hashes += 1;
                    }
                    digest.update(line.as_bytes());
                    digest.update(b"\n");
                }
                if count != hashes {
                    return Err(std::io::Error::other("Missing audio packet hashes"));
                }
                Ok((count, <[u8; 32]>::from(digest.finalize())))
            })
        },
    )?;
    ensure!(
        status.success() && packets.0 > 0 && stderr.is_empty(),
        "Could not verify compressed audio: {}",
        String::from_utf8_lossy(&stderr)
    );
    Ok(packets.1)
}
