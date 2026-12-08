use m4b_editor_core::*;
use std::{
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
fn synth(path: &Path, frequency: u32, rate: u32) {
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency={frequency}:duration=1:sample_rate={rate}"),
            "-c:a",
            "pcm_s16le"
        ])
        .arg(path)
        .status()
        .unwrap()
        .success());
}
fn probe_json(backend: &DesktopFfmpeg, path: &Path, args: &[&str]) -> serde_json::Value {
    let output = Command::new(&backend.ffprobe)
        .args(["-v", "error", "-of", "json"])
        .args(args)
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn credited_bnf_cover_survives_real_export() {
    let dir = tempfile::tempdir().unwrap();
    let backend = DesktopFfmpeg::default();
    let input = dir.path().join("input.wav");
    synth(&input, 440, 44100);
    let mut project = Project::default();
    project.import(&backend, vec![input]).unwrap();
    let cover = dir.path().join("cover.png");
    let file = std::fs::File::create(&cover).unwrap();
    write_bnf_cover_png(file, 8, 8, &[180; 8 * 8 * 4], "2025-01-03").unwrap();
    project.cover = Some(cover);
    let output = dir.path().join("book.m4b");
    backend
        .export(&project, &output, Arc::default(), &mut |_| {})
        .unwrap();
    let bytes = std::fs::read(output).unwrap();
    let credit = "Bibliothèque nationale de France (BnF), 2025-01-03".as_bytes();
    assert!(bytes
        .windows(credit.len() + 4)
        .any(|chunk| { chunk.starts_with(&[0xff, 0xfe]) && chunk.ends_with(credit) }));
}

#[test]
fn series_and_volume_roundtrip_through_real_audio_tags() {
    let dir = tempfile::tempdir().unwrap();
    let backend = DesktopFfmpeg::default();
    let input = dir.path().join("input.wav");
    synth(&input, 440, 44100);
    let mut project = Project::default();
    project.import(&backend, vec![input]).unwrap();
    project.metadata.title = "An independent title".into();
    project.metadata.series = "Série = # ; \u{2605}".into();
    project.metadata.volume = "1.5".into();
    let cover = dir.path().join("cover.png");
    std::fs::write(&cover, include_bytes!("../../../tests/fixtures/cover.png")).unwrap();
    project.cover = Some(cover);
    let mut inputs = Vec::new();

    for (format, extension, volume) in [
        (ExportFormat::M4b, "m4b", "1.5"),
        (ExportFormat::Mp3, "mp3", "Hors-série"),
        (ExportFormat::Flac, "flac", "1.5"),
    ] {
        project.settings.format = format;
        project.metadata.volume = volume.into();
        let output = dir.path().join(format!("book.{extension}"));
        backend
            .export(&project, &output, Arc::default(), &mut |_| {})
            .unwrap();
        let probe = backend.probe(&output).unwrap();
        assert_eq!(probe.metadata.title, project.metadata.title);
        assert_eq!(probe.metadata.series, project.metadata.series);
        assert_eq!(probe.metadata.volume, volume);
        assert!(probe.has_cover);
        let mut imported = Project::default();
        imported.import(&backend, vec![output.clone()]).unwrap();
        assert_eq!(imported.metadata.series, project.metadata.series);
        assert_eq!(imported.metadata.volume, volume);
        if format == ExportFormat::M4b {
            let mut reopened = backend.open(&output).unwrap();
            assert!(!reopened.can_remux());
            assert_eq!(reopened.metadata.series, project.metadata.series);
            assert_eq!(reopened.metadata.volume, volume);
            reopened.metadata.series.clear();
            reopened.metadata.volume.clear();
            let cleared = dir.path().join("cleared.m4b");
            backend
                .export_metadata_only(&reopened, &cleared, &mut |_| {})
                .unwrap();
            let tags = backend.probe(&cleared).unwrap().metadata;
            assert!(tags.series.is_empty() && tags.volume.is_empty());
        }
        inputs.push(output);
    }
    let mut imported = Project::default();
    imported.import(&backend, inputs.clone()).unwrap();
    assert_eq!(imported.metadata.series, project.metadata.series);
    assert!(imported.metadata.volume.is_empty());
    let mut existing = Project::default();
    existing.metadata.series = "Manual series".into();
    existing.metadata.volume = "Special".into();
    existing.import(&backend, inputs).unwrap();
    assert_eq!(existing.metadata.series, "Manual series");
    assert_eq!(existing.metadata.volume, "Special");
}

#[test]
fn first_audio_batch_keeps_series_and_volume_coherent() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.wav");
    synth(&input, 440, 44100);
    let backend = DesktopFfmpeg::default();
    let mut source = Project::default();
    source.import(&backend, vec![input]).unwrap();
    source.settings.format = ExportFormat::Flac;
    let mut output = |series: &str, volume: &str, name: &str| {
        let path = dir.path().join(name);
        source.metadata.series = series.into();
        source.metadata.volume = volume.into();
        backend
            .export(&source, &path, Arc::default(), &mut |_| {})
            .unwrap();
        path
    };
    let series = output("Saga", "", "series.flac");
    let volume = output("", "2", "volume.flac");
    let invalid = dir.path().join("invalid-series.flac");
    assert!(Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(&volume)
        .args([
            "-c",
            "copy",
            "-metadata",
            &format!("series={}", "x".repeat(513))
        ])
        .arg(&invalid)
        .status()
        .unwrap()
        .success());
    let foreign = output("Other", "3", "foreign.flac");
    let matching = output("Saga", "1.5", "matching.flac");
    for (manual_series, manual_volume, inputs, expected) in [
        ("", "", vec![series.clone(), volume.clone()], ("Saga", "")),
        ("", "", vec![series.clone(), foreign.clone()], ("", "")),
        ("Saga", "", vec![foreign, volume.clone()], ("Saga", "")),
        ("Saga", "", vec![matching.clone()], ("Saga", "1.5")),
        ("", "Special", vec![matching], ("", "Special")),
        ("", "", vec![volume], ("", "2")),
        ("", "", vec![invalid], ("", "")),
    ] {
        let mut book = Project::default();
        book.metadata.series = manual_series.into();
        book.metadata.volume = manual_volume.into();
        book.import(&backend, inputs).unwrap();
        assert_eq!(
            (book.metadata.series.as_str(), book.metadata.volume.as_str()),
            expected
        );
    }
}

#[test]
fn real_export_roundtrip_order_cover_and_no_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let b = DesktopFfmpeg::default();
    let a = dir.path().join("track2.wav");
    let z = dir.path().join("track10.wav");
    synth(&a, 440, 44100);
    synth(&z, 880, 32000);
    // Dependency-free tiny PPM cover, decoded and converted by FFmpeg.
    let cover = dir.path().join("cover.ppm");
    std::fs::write(&cover, b"P6\n2 2\n255\n\xff\0\0\xff\0\0\xff\0\0\xff\0\0").unwrap();
    let mut p = Project::default();
    p.import(&b, vec![z, a.clone()]).unwrap();
    assert_eq!(
        dunce::canonicalize(&p.tracks[0].path).unwrap(),
        dunce::canonicalize(a).unwrap()
    );
    p.metadata = Metadata {
        title: "Livre = # ; é".into(),
        author: "Author".into(),
        narrator: "Narrator".into(),
        description: "First line\nSecond line".into(),
        genre: "Audiobook".into(),
        date: "2025".into(),
        copyright: "© Author".into(),
        ..Metadata::default()
    };
    p.cover = Some(cover);
    let project = dir.path().join("book.json");
    p.save(&project).unwrap();
    let p = Project::load(&project).unwrap();
    let output = dir.path().join("book.m4b");
    let cancel = Arc::new(AtomicBool::new(false));
    let mut progress = 0.;
    b.export(&p, &output, cancel, &mut |e| {
        if let ExportEvent::Progress(v) = e {
            progress = v;
        }
    })
    .unwrap();
    assert_eq!(progress, 1.);
    let probe = b.probe(&output).unwrap();
    assert_eq!(probe.track.codec, "aac");
    assert!(probe.track.duration_ms.abs_diff(2000) < 100);
    assert_eq!(probe.chapters.len(), 2);
    assert_eq!(probe.chapters[1].start_ms, 1000);
    assert!(probe.has_cover);
    assert_eq!(probe.metadata.title, p.metadata.title);
    let reopened = b.open(&output).unwrap();
    assert_eq!(reopened.cover.as_deref(), Some(output.as_path()));
    assert_eq!(reopened.chapters.len(), p.chapters.len());
    assert_eq!(reopened.metadata.narrator, p.metadata.narrator);
    // A new default bitrate must not re-encode an existing AAC audiobook.
    for (i, source) in [&output, p.cover.as_ref().unwrap()].iter().enumerate() {
        let preview = dir.path().join(format!("preview-{i}.png"));
        b.extract_cover_preview(source, &preview).unwrap();
        let bytes = std::fs::read(preview).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()) <= 560);
        assert!(u32::from_be_bytes(bytes[20..24].try_into().unwrap()) <= 560);
    }
    let mut remux = reopened.clone();
    remux.settings.vbr_quality = None;
    remux.settings.lossless_remux = true;
    remux.settings.bitrate_kbps = 320;
    remux.metadata.title = "Remuxed title".into();
    assert!(remux.can_remux());
    let remux_output = dir.path().join("remuxed.m4b");
    let mut remux_log = false;
    b.export(
        &remux,
        &remux_output,
        Arc::new(AtomicBool::new(false)),
        &mut |event| {
            if let ExportEvent::Log(message) = event {
                remux_log |= message.contains("Lossless AAC remux");
            }
        },
    )
    .unwrap();
    assert!(remux_log);
    let packets = |path: &std::path::Path| {
        let output = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_packets",
                "-show_data_hash",
                "sha256",
                "-show_entries",
                "packet=data_hash",
                "-of",
                "json",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let packets: Vec<String> = result["packets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|packet| packet["data_hash"].as_str().unwrap().to_owned())
            .collect();
        assert!(!packets.is_empty());
        packets
    };
    assert_eq!(packets(&output), packets(&remux_output));
    assert_eq!(
        b.probe(&remux_output).unwrap().metadata.title,
        "Remuxed title"
    );
    let original = std::fs::read(&output).unwrap();
    let mut metadata_edit = reopened.clone();
    metadata_edit.metadata.title = "Revised edition".to_owned();
    metadata_edit.metadata.book_language = "fra".to_owned();
    metadata_edit.chapters[0].title = "New chapter name".to_owned();
    let metadata_output = dir.path().join("metadata-only.m4b");
    b.export_metadata_only(&metadata_edit, &metadata_output, &mut |_| {})
        .unwrap();
    let verified = b.probe(&metadata_output).unwrap();
    assert_eq!(verified.metadata.title, "Revised edition");
    assert_eq!(verified.metadata.book_language, "fra");
    assert_eq!(verified.chapters[0].title, "New chapter name");
    assert_eq!(verified.track.sample_rate, probe.track.sample_rate);
    assert_eq!(verified.track.channels, probe.track.channels);
    assert_eq!(packets(&output), packets(&metadata_output));
    assert_eq!(
        b.cover_fingerprint(&output, &Job::default()),
        b.cover_fingerprint(&metadata_output, &Job::default())
    );
    let replacement = dir.path().join("replacement.ppm");
    std::fs::write(
        &replacement,
        b"P6\n2 2\n255\n\0\xff\0\0\xff\0\0\xff\0\0\xff\0",
    )
    .unwrap();
    let mut cover_edit = metadata_edit.clone();
    cover_edit.cover = Some(replacement);
    let replaced = dir.path().join("cover-replaced.m4b");
    b.export_metadata_only(&cover_edit, &replaced, &mut |_| {})
        .unwrap();
    assert!(b.open(&replaced).unwrap().cover.is_some());
    assert_ne!(
        b.cover_fingerprint(&output, &Job::default()),
        b.cover_fingerprint(&replaced, &Job::default())
    );
    cover_edit.cover = None;
    let removed = dir.path().join("cover-removed.m4b");
    b.export_metadata_only(&cover_edit, &removed, &mut |_| {})
        .unwrap();
    assert!(b.open(&removed).unwrap().cover.is_none());
    let published = std::fs::read(&metadata_output).unwrap();
    for existing in [&output, &metadata_output] {
        assert!(b
            .export_metadata_only(&metadata_edit, existing, &mut |_| {})
            .is_err());
    }
    let cancelled = dir.path().join("cancelled-metadata.m4b");
    let mut cancelled_backend = b.clone();
    cancelled_backend.job = Job::default();
    let cancel = cancelled_backend.job.cancel.clone();
    assert!(cancelled_backend
        .export_metadata_only(&metadata_edit, &cancelled, &mut |event| {
            if matches!(event, ExportEvent::Phase(ExportPhase::Publishing)) {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .is_err());
    assert!(!cancelled.exists());
    assert_eq!(std::fs::read(&metadata_output).unwrap(), published);
    assert_eq!(std::fs::read(&output).unwrap(), original);
    remux.settings.lossless_remux = false;
    assert!(!remux.can_remux());
    let mut imported = Project::default();
    imported.import(&b, vec![output.clone()]).unwrap();
    assert_eq!(imported.metadata.genre, p.metadata.genre);
    assert_eq!(imported.chapters.len(), p.chapters.len());
    assert!(imported.cover.is_some());
    let import_source = dir.path().join("import-source.m4b");
    std::fs::copy(&output, &import_source).unwrap();
    let mut owned = Project::named("Imported").unwrap();
    owned
        .import_assets(
            &b,
            vec![import_source.clone()],
            &dir.path().join("owned.assets"),
        )
        .unwrap();
    std::fs::remove_file(import_source).unwrap();
    assert!(owned.cover.as_ref().unwrap().is_file());
    assert_eq!(owned.metadata.copyright, p.metadata.copyright);
    let owned_output = dir.path().join("owned.m4b");
    b.export(
        &owned,
        &owned_output,
        Arc::new(AtomicBool::new(false)),
        &mut |_| {},
    )
    .unwrap();
    // Decode small windows and count zero crossings: validates audible concatenation order.
    for (offset, expected) in [("0.2", 440.), ("1.2", 880.)] {
        let raw = Command::new("ffmpeg")
            .args(["-v", "error", "-ss", offset, "-i"])
            .arg(&output)
            .args([
                "-t", "0.5", "-map", "0:a:0", "-ac", "1", "-ar", "48000", "-f", "s16le", "-",
            ])
            .output()
            .unwrap();
        assert!(raw.status.success());
        let samples: Vec<i16> = raw
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        let crossings = samples.windows(2).filter(|w| w[0] <= 0 && w[1] > 0).count() as f64;
        let hz = crossings * 48000. / samples.len() as f64;
        assert!((hz - expected).abs() < 12., "{hz} != {expected}");
    }
    let before = std::fs::read(&output).unwrap();
    assert!(b
        .export(&p, &output, Arc::new(AtomicBool::new(false)), &mut |_| {})
        .is_err());
    assert_eq!(std::fs::read(&output).unwrap(), before);
    let cancelled = dir.path().join("cancelled.m4b");
    assert!(b
        .export(&p, &cancelled, Arc::new(AtomicBool::new(true)), &mut |_| {})
        .is_err());
    assert!(!cancelled.exists());
    let active = dir.path().join("active-cancel.m4b");
    let token = Arc::new(AtomicBool::new(false));
    let signal = token.clone();
    assert!(b
        .export(
            &p,
            &active,
            token,
            &mut |event| if matches!(event,ExportEvent::Progress(v) if
    v>0.)
            {
                signal.store(true, Ordering::Relaxed)
            }
        )
        .is_err());
    assert!(!active.exists());
    let race = dir.path().join("race.m4b");
    assert!(b
        .export(
            &p,
            &race,
            Arc::new(AtomicBool::new(false)),
            &mut |event| if matches!(event,ExportEvent::Log(ref s) if
    s=="Encoding AAC and chapters")
            {
                std::fs::write(&race, b"other writer").unwrap();
            }
        )
        .is_err());
    assert_eq!(std::fs::read(&race).unwrap(), b"other writer");
    let invalid = dir.path().join("broken.png");
    std::fs::write(&invalid, b"not an image").unwrap();
    let mut broken = p.clone();
    broken.cover = Some(invalid);
    let failed = dir.path().join("failed.m4b");
    assert!(b
        .export(
            &broken,
            &failed,
            Arc::new(AtomicBool::new(false)),
            &mut |_| {}
        )
        .is_err());
    assert!(!failed.exists());
    assert!(!std::fs::read_dir(dir.path()).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".m4b-editor-")));
}

#[test]
fn mp3_padding_does_not_shift_following_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let mp3 = dir.path().join("track1.mp3");
    let wav = dir.path().join("track2.wav");
    // Genuine one-second MP3 generated by FFmpeg/libmp3lame; input decoding must
    // not require shipping an MP3 encoder in the Windows runtime.
    std::fs::write(&mp3, include_bytes!("fixtures/one-second-tone.mp3")).unwrap();
    synth(&wav, 880, 44100);
    let b = DesktopFfmpeg::default();
    let mut p = Project::default();
    p.import(&b, vec![wav, mp3]).unwrap();
    // FFmpeg versions differ in whether header duration includes MP3 padding.
    assert!((900..=1200).contains(&p.chapters[1].start_ms));
    let out = dir.path().join("gapless.m4b");
    b.export(&p, &out, Arc::new(AtomicBool::new(false)), &mut |_| {})
        .unwrap();
    let probe = b.probe(&out).unwrap();
    assert_eq!(probe.chapters[1].start_ms, 1000);
    assert!(probe.track.duration_ms.abs_diff(2000) < 100);
}

#[test]
fn long_aac_remux_publishes_after_full_verification() {
    use std::{
        io::Write,
        time::{Duration, Instant},
    };

    let started = Instant::now();
    let report = |message: std::fmt::Arguments<'_>| {
        eprintln!(
            "[long AAC remux +{:.1}s] {message}",
            started.elapsed().as_secs_f64()
        );
    };
    let dir = tempfile::tempdir().unwrap();
    let backend = DesktopFfmpeg::default();
    let elementary = dir.path().join("silence.aac");
    let source = dir.path().join("long.m4a");
    let output = dir.path().join("long.m4b");
    // One steady-state frame from FFmpeg's AAC-LC encoding of 48 kHz mono
    // anullsrc, including its ADTS header and 1024 samples of silence.
    const SILENT_FRAME: [u8; 11] = [
        0xff, 0xf1, 0x4c, 0x40, 0x01, 0x7f, 0xfc, 0x01, 0x18, 0x20, 0x07,
    ];
    // Over 2.9 million packets cross both the old mux and 24-byte demux
    // index thresholds. Write in blocks to avoid millions of small writes.
    let mut input = std::fs::File::create(&elementary).unwrap();
    let block = SILENT_FRAME.repeat(1024);
    for _ in 0..2839 {
        input.write_all(&block).unwrap();
    }
    drop(input);
    report(format_args!("fixture mux started"));
    assert!(Command::new(&backend.ffmpeg)
        .args(["-v", "error", "-max_alloc", "268435456", "-f", "aac", "-i"])
        .arg(&elementary)
        .args(["-t", "62000", "-c:a", "copy", "-f", "ipod"])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    report(format_args!("fixture mux finished"));
    let mut project = Project::default();
    report(format_args!("import started"));
    project.import(&backend, vec![source]).unwrap();
    report(format_args!("import finished"));
    project.settings.vbr_quality = None;
    project.settings.lossless_remux = true;
    assert!(project.can_remux());
    let mut verifying = false;
    let mut verified_time_us = 0;
    let mut published = false;
    let mut next_activity_report = Instant::now();
    report(format_args!("export started"));
    backend
        .export(
            &project,
            &output,
            Arc::new(AtomicBool::new(false)),
            &mut |event| match event {
                ExportEvent::Phase(phase) => {
                    if matches!(phase, ExportPhase::VerifyingAudio) {
                        verifying = true;
                    }
                    report(format_args!("export phase {phase:?}"));
                    next_activity_report = Instant::now();
                }
                ExportEvent::Activity {
                    stdout_bytes,
                    media_time_us,
                    idle_ms,
                    outcome,
                    ..
                } => {
                    if verifying {
                        verified_time_us = verified_time_us.max(media_time_us);
                    }
                    let now = Instant::now();
                    if now >= next_activity_report || outcome != "running" {
                        report(format_args!(
                            "export activity stdout_bytes={stdout_bytes} media_time_us={media_time_us} idle_ms={idle_ms} outcome={outcome}"
                        ));
                        next_activity_report = now + Duration::from_secs(20);
                    }
                }
                ExportEvent::Progress(1.) => published = true,
                _ => {}
            },
        )
        .unwrap();
    report(format_args!("export finished"));
    assert!(published && output.is_file());
    assert!(verified_time_us.abs_diff(62_000_000_000) < 500_000);
    report(format_args!("final probe started"));
    let track = backend.probe(&output).unwrap().track;
    report(format_args!("final probe finished"));
    assert_eq!(track.codec, "aac");
    assert!(track.duration_ms.abs_diff(62_000_000) < 500);
}

/// Opt-in acceptance for a complete multi-track transcode, full output decode,
/// and cancellation during a running encoder with an isolated destination.
#[test]
#[ignore = "long-form synthetic audio workflow; needs FFmpeg and 450 MiB free"]
fn long_form_export_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let backend = DesktopFfmpeg::default();
    let mut inputs = Vec::new();
    for i in [10, 2, 1] {
        let path = dir.path().join(format!("track{i}.flac"));
        assert!(Command::new(&backend.ffmpeg)
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i"])
            .arg(format!(
                "sine=frequency={}:duration=300:sample_rate=12000",
                400 + i
            ))
            .arg(&path)
            .status()
            .unwrap()
            .success());
        inputs.push(path);
    }
    let mut project = Project::default();
    project.import(&backend, inputs).unwrap();
    assert_eq!(project.duration_ms(), 900_000);
    assert!(project.tracks[1].path.ends_with("track2.flac"));
    let output = dir.path().join("long.m4b");
    let mut values = Vec::new();
    let mut verified = false;
    backend
        .export(
            &project,
            &output,
            Arc::new(AtomicBool::new(false)),
            &mut |event| match event {
                ExportEvent::Progress(value) => values.push(value),
                ExportEvent::Phase(ExportPhase::VerifyingAudio) => verified = true,
                _ => {}
            },
        )
        .unwrap();
    assert!(verified);
    assert!(values
        .windows(2)
        .all(|pair| pair[1] + f32::EPSILON >= pair[0]));
    assert!(values.iter().any(|v| (0.45..0.95).contains(v)));
    assert_eq!(values.last(), Some(&1.));
    let output = backend.probe(&output).unwrap();
    assert_eq!(output.track.codec, "aac");
    assert!(output.track.duration_ms.abs_diff(900_000) < 100);
    assert_eq!(
        output
            .chapters
            .iter()
            .map(|c| c.start_ms)
            .collect::<Vec<_>>(),
        [0, 300_000, 600_000]
    );

    let cancelled = dir.path().join("cancelled.m4b");
    let cancel = Arc::new(AtomicBool::new(false));
    let error = backend
        .export(&project, &cancelled, cancel.clone(), &mut |event| {
            if matches!(event, ExportEvent::Progress(value) if value > 0.) {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();
    assert!(error.to_string().contains("cancelled"));
    assert!(!cancelled.exists());
    assert!(!std::fs::read_dir(dir.path()).unwrap().any(|entry| entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".m4b-editor-")));
}

#[test]
fn vbr_export_probes_aac_reencode_and_mp3() {
    let root = tempfile::tempdir().unwrap();
    let backend = DesktopFfmpeg::default();
    let input = std::env::var_os("M4B_EDITOR_TEST_FIXTURES")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures"))
        .join("tagged.m4b");
    let original = std::fs::read(&input).unwrap();
    let mut project = backend.open(&input).unwrap();
    assert_eq!(project.settings.vbr_quality, Some(VbrQuality::Standard));
    assert!(!project.can_remux());
    project.settings.vbr_quality = Some(VbrQuality::High);
    assert!(!project.can_remux());
    project.cover = None;
    for (format, codec) in [(ExportFormat::M4b, "aac"), (ExportFormat::Mp3, "mp3")] {
        project.settings.format = format;
        let output = root.path().join(format!("test.{}", format.extension()));
        let mut phases = Vec::new();
        let start = std::time::Instant::now();
        backend
            .export(
                &project,
                &output,
                Arc::new(AtomicBool::new(false)),
                &mut |event| {
                    if let ExportEvent::Phase(phase) = event {
                        phases.push((phase, start.elapsed()));
                    }
                },
            )
            .unwrap();
        assert!(matches!(
            phases.as_slice(),
            [
                (ExportPhase::CheckingSources, _),
                (ExportPhase::PreparingTrack(1), _),
                (ExportPhase::Encoding, _),
                (ExportPhase::CheckingOutput, _),
                (ExportPhase::VerifyingAudio, _),
                (ExportPhase::Publishing, _),
            ]
        ));
        let probe = backend.probe(&output).unwrap();
        assert_eq!(probe.track.codec, codec);
        assert!(probe.track.duration_ms.abs_diff(project.duration_ms()) < 120);
        assert_eq!(probe.chapters.len(), project.chapters.len());
        eprintln!(
            "{codec} VBR: {} ms, {} bytes, phases {phases:?}",
            probe.track.duration_ms,
            output.metadata().unwrap().len()
        );
    }
    assert_eq!(std::fs::read(input).unwrap(), original);
}

#[test]
fn export_rejects_cover_over_pixel_limit_during_conversion() {
    let dir = tempfile::tempdir().unwrap();
    let backend = DesktopFfmpeg::default();
    let input = dir.path().join("input.wav");
    synth(&input, 440, 44100);
    let mut project = Project::default();
    project.import(&backend, vec![input]).unwrap();

    let cover = dir.path().join("oversized.png");
    let mut encoder = png::Encoder::new(std::fs::File::create(&cover).unwrap(), 4096, 2049);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&vec![0; 4096 * 2049])
        .unwrap();
    project.cover = Some(cover);

    let output = dir.path().join("export.m4b");
    let mut muxing = false;
    let error = backend
        .export(&project, &output, Arc::default(), &mut |event| {
            muxing |= matches!(event, ExportEvent::Phase(ExportPhase::Encoding));
        })
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("cover conversion"),
        "{error:#}"
    );
    assert!(!muxing && !output.exists());
}

#[cfg(unix)]
#[test]
fn short_mp3_preview_uses_pcm_duration_with_padded_probe_duration() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = tempfile::tempdir().unwrap();
    let mut backend = DesktopFfmpeg::default();
    let input = dir.path().join("input.wav");
    synth(&input, 440, 48_000);
    let mut project = Project::default();
    project.import(&backend, vec![input]).unwrap();
    project.settings.format = ExportFormat::Mp3;

    // Older ffprobe versions report all ten MP3 frames (240 ms), including
    // the delay and padding that FFmpeg discards during the real decode.
    let wrapper = dir.path().join("ffprobe-padded-mp3");
    let executable = backend.ffprobe.to_string_lossy().replace('\'', "'\\''");
    fs::write(
        &wrapper,
        format!(
            r#"#!/bin/sh
for path do :; done
case "$path" in
    *.mp3)
        document=$('{executable}' "$@") || exit $?
        printf '%s\n' "$document" | sed 's/"duration": "0\.200000"/"duration": "0.240000"/g'
        ;;
    *) exec '{executable}' "$@" ;;
esac
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    backend.ffprobe = wrapper;

    let output = dir.path().join("preview.mp3");
    let mut verifying = false;
    let mut decoded_bytes = 0;
    backend
        .encoded_preview(
            &project,
            &output,
            150,
            200,
            Arc::default(),
            &mut |event| match event {
                ExportEvent::Phase(ExportPhase::VerifyingAudio) => verifying = true,
                ExportEvent::Activity { stdout_bytes, .. } if verifying => {
                    decoded_bytes = decoded_bytes.max(stdout_bytes);
                }
                _ => {}
            },
        )
        .unwrap();
    let document = probe_json(&backend, &output, &["-show_streams"]);
    assert_eq!(document["streams"][0]["duration"], "0.240000");
    assert_eq!(decoded_bytes, 9_600 * 2);
}

#[cfg(unix)]
#[test]
fn export_refuses_zero_exit_staging_decode_error() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = tempfile::tempdir().unwrap();
    let mut backend = DesktopFfmpeg::default();
    let input = dir.path().join("input.wav");
    synth(&input, 440, 48_000);
    let original = fs::read(&input).unwrap();
    let mut project = Project::default();
    project.import(&backend, vec![input.clone()]).unwrap();
    assert_eq!(project.duration_ms(), 1000);

    let wrapper = dir.path().join("ffmpeg-truncate-staging");
    let executable = backend.ffmpeg.to_string_lossy().replace('\'', "'\\''");
    fs::write(
        &wrapper,
        format!(
            r#"#!/bin/sh
for arg do
    shift
    case "$arg" in
        */track0.wav)
            '{executable}' "$@" -t 0.5 "$arg" || exit $?
            printf 'Error while decoding stream #0:0\n' >&2
            exit 0
            ;;
    esac
    set -- "$@" "$arg"
done
exec '{executable}' "$@"
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    backend.ffmpeg = wrapper;

    let output = dir.path().join("truncated.m4b");
    let mut published = false;
    let result = backend.export(&project, &output, Arc::default(), &mut |event| {
        published |= matches!(event, ExportEvent::Phase(ExportPhase::Publishing));
    });
    let outcome = (published, output.exists());
    assert_eq!(fs::read(&input).unwrap(), original);
    assert_eq!(outcome, (false, false), "Export result: {result:?}");
    let error = result.unwrap_err();
    assert!(
        format!("{error:#}").contains("Error while decoding stream #0:0"),
        "{error:#}"
    );
}

#[cfg(unix)]
#[test]
fn export_refuses_publication_after_zero_exit_index_error_or_short_decode() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = tempfile::tempdir().unwrap();
    let real = DesktopFfmpeg::default();
    let input = dir.path().join("input.wav");
    synth(&input, 440, 44100);
    let mut project = Project::default();
    project.import(&real, vec![input]).unwrap();

    for (name, stage, simulated, expected) in [
        (
            "time-table",
            "ipod",
            "\"$ffmpeg\" \"$@\" || exit $?; printf 'Cannot add Time' >&2; sleep 0.1; printf ' To Sample entry\n' >&2; exit 0",
            "Cannot add Time To Sample entry",
        ),
        (
            "short-decode",
            "s16le",
            r"printf '\000\000'; exit 0",
            "coverage",
        ),
    ] {
        let wrapper = dir.path().join(name);
        let executable = real.ffmpeg.to_string_lossy().replace('\'', "'\\''");
        fs::write(&wrapper, format!(
            "#!/bin/sh\nffmpeg='{executable}'\nfor arg do\n  if [ \"$arg\" = '{stage}' ]; then {simulated}; fi\ndone\nexec \"$ffmpeg\" \"$@\"\n"
        )).unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
        let mut backend = real.clone();
        backend.ffmpeg = wrapper;
        let output = dir.path().join(format!("{name}.m4b"));
        let mut published = false;
        let error = backend
            .export(&project, &output, Arc::default(), &mut |event| {
                published |= matches!(event, ExportEvent::Phase(ExportPhase::Publishing));
            })
            .unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        assert!(!published && !output.exists());
    }
}

#[test]
fn metadata_export_preserves_secondary_audio_and_clears_selected_language() {
    let dir = tempfile::tempdir().unwrap();
    let b = DesktopFfmpeg::default();
    let first = dir.path().join("one.wav");
    synth(&first, 360, 44100);
    let extended = dir.path().join("long.wav");
    assert!(Command::new(&b.ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=540:duration=3:sample_rate=48000",
            "-c:a",
            "pcm_s16le"
        ])
        .arg(&extended)
        .status()
        .unwrap()
        .success());
    let source = dir.path().join("dual.m4b");
    assert!(Command::new(&b.ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(&first)
        .arg("-i")
        .arg(&extended)
        .args([
            "-map",
            "0:a",
            "-map",
            "1:a",
            "-c:a",
            "aac",
            "-metadata:s:a:0",
            "language=eng",
            "-metadata:s:a:1",
            "language=fra",
            "-metadata:s:a:0",
            "handler_name=Original audio",
            "-disposition:a:0",
            "default",
            "-disposition:a:1",
            "0",
            "-f",
            "ipod"
        ])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    let mut project = b.open(&source).unwrap();
    assert_eq!(project.metadata.book_language, "eng");
    project.select_stream(&b, 0, 1).unwrap();
    project.metadata.book_language.clear();
    let output = dir.path().join("edited.m4b");
    let mut verifying = false;
    let mut decoded_streams = Vec::new();
    b.export_metadata_only(&project, &output, &mut |event| match event {
        ExportEvent::Phase(ExportPhase::VerifyingAudio) => verifying = true,
        ExportEvent::Activity {
            outcome: "completed",
            media_time_us,
            ..
        } if verifying => {
            decoded_streams.push(media_time_us);
        }
        _ => (),
    })
    .unwrap();
    assert_eq!(decoded_streams.len(), 2);
    assert!(decoded_streams[0].abs_diff(3_000_000) < 70_000);
    assert!(decoded_streams[1].abs_diff(1_000_000) < 70_000);
    let source_streams = probe_json(&b, &source, &["-show_streams"]);
    let output_streams = probe_json(&b, &output, &["-show_streams"]);
    for key in [
        "disposition",
        "tags",
        "duration_ts",
        "time_base",
        "start_pts",
    ] {
        assert_eq!(
            source_streams["streams"][0][key], output_streams["streams"][1][key],
            "{key}"
        );
    }
    assert_eq!(
        source_streams["streams"][1]["disposition"],
        output_streams["streams"][0]["disposition"]
    );
    for (from, to) in [("0", "1"), ("1", "0")] {
        let packets = |file: &Path, stream| {
            probe_json(&b, file, &[
            "-select_streams", stream, "-show_packets", "-show_data_hash", "sha256", "-show_entries",
            "packet=pts,dts,duration,size,data_hash:packet_side_data=side_data_type,skip_samples,discard_padding"
        ])
        };
        let original = packets(&source, from);
        assert!(
            original["packets"][0]["side_data_list"][0]["skip_samples"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_eq!(original, packets(&output, to));
    }
    assert!(b.probe(&source).unwrap().chapters.is_empty());
    assert!(b.probe(&output).unwrap().chapters.is_empty());
    let streams = b.audio_streams(&output).unwrap();
    assert_eq!(streams.len(), 2);
    assert_eq!(
        (streams[0].sample_rate, streams[1].sample_rate),
        (48000, 44100)
    );
    assert_eq!(streams[1].language, "eng");
    assert!(b.probe(&output).unwrap().metadata.book_language.is_empty());
}

#[test]
fn audio_bitrate_is_the_reported_stream_mean_weighted_by_playback_duration() {
    let backend = DesktopFfmpeg::default();
    let dir = tempfile::tempdir().unwrap();
    let short = dir.path().join("short.wav");
    let long = dir.path().join("long.wav");
    synth(&short, 480, 44100);
    assert!(Command::new(&backend.ffmpeg)
        .args(["-v", "error", "-stream_loop", "2", "-i"])
        .arg(&short)
        .args(["-ar", "48000"])
        .arg(&long)
        .status()
        .unwrap()
        .success());
    let mut project = Project::default();
    assert_eq!(project.audio_bitrate_bps(), None);
    project.import(&backend, vec![short, long]).unwrap();
    assert_eq!(project.tracks[0].audio_bitrate_bps, Some(768000));
    assert_eq!(project.tracks[1].audio_bitrate_bps, Some(705600));
    assert_eq!(project.audio_bitrate_bps(), Some(752400.));
    project.tracks[0].audio_bitrate_bps = None;
    assert_eq!(project.audio_bitrate_bps(), None);
    project.remove_track(0).unwrap();
    assert_eq!(project.audio_bitrate_bps(), Some(705600.));
    project.tracks[0].duration_ms = 0;
    assert_eq!(project.audio_bitrate_bps(), None);
}

#[test]
fn metadata_export_preserves_chapterless_layout_and_unmodeled_tags() {
    let dir = tempfile::tempdir().unwrap();
    let backend = DesktopFfmpeg::default();
    let wav = dir.path().join("input.wav");
    synth(&wav, 440, 44100);
    let source = dir.path().join("source.m4b");
    let tags = [
        ("title", "Original"),
        ("artist", "Clear this"),
        ("comment", "Keep this comment"),
        ("track", "2/7"),
        ("disc", "1/3"),
        ("custom_catalog_id", "Entry 42"),
    ];
    let mut ffmpeg = Command::new(&backend.ffmpeg);
    ffmpeg.args(["-v", "error", "-i"]).arg(&wav).args([
        "-c:a",
        "aac",
        "-movflags",
        "use_metadata_tags",
    ]);
    for (key, value) in tags {
        ffmpeg.args(["-metadata", &format!("{key}={value}")]);
    }
    assert!(ffmpeg
        .args(["-f", "ipod"])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    let original = std::fs::read(&source).unwrap();
    let source_tags = probe_json(&backend, &source, &["-show_format"]);
    let mut project = backend.open(&source).unwrap();
    assert!(backend.probe(&source).unwrap().chapters.is_empty());
    assert_eq!(project.chapters.len(), 1);
    assert_eq!(project.metadata.description, "Keep this comment");
    project.metadata.title = "Revised".into();
    project.metadata.author.clear();
    project.metadata.description.clear();
    let saved = dir.path().join("book.m4bproj");
    project.save(&saved).unwrap();
    let mut project = Project::load(&saved).unwrap();
    let edited = dir.path().join("edited.m4b");
    backend
        .export_metadata_only(&project, &edited, &mut |_| {})
        .unwrap();
    assert!(backend.probe(&edited).unwrap().chapters.is_empty());
    let readback = backend.open(&edited).unwrap();
    assert_eq!(readback.metadata.title, "Revised");
    assert!(readback.metadata.author.is_empty());
    assert!(readback.metadata.description.is_empty());
    let edited_tags = probe_json(&backend, &edited, &["-show_format"]);
    for (key, value) in tags.into_iter().skip(2) {
        assert_eq!(source_tags["format"]["tags"][key], value, "{key}");
        assert_eq!(edited_tags["format"]["tags"][key], value, "{key}");
    }
    let encoder = source_tags["format"]["tags"]["encoder"].as_str().unwrap();
    assert_eq!(edited_tags["format"]["tags"]["encoder"], encoder);
    assert_eq!(std::fs::read(&source).unwrap(), original);

    // Explicitly resetting chapters adds the one-per-track chapter.
    project.reset_chapters();
    project.chapters.push(Chapter {
        start_ms: 420,
        title: "Next".into(),
    });
    let chaptered = dir.path().join("chaptered.m4b");
    backend
        .export_metadata_only(&project, &chaptered, &mut |_| {})
        .unwrap();
    assert_eq!(backend.open(&chaptered).unwrap().chapters.len(), 2);

    // Keep an end time that differs from the audio duration, including after a rename.
    let metadata = dir.path().join("short-chapters.ffmeta");
    std::fs::write(
        &metadata,
        concat!(
            ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=420\ntitle=First\n",
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART=420\nEND=850\ntitle=Last\n"
        ),
    )
    .unwrap();
    let short_chapters = dir.path().join("short-chapters.m4b");
    assert!(Command::new(&backend.ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(&chaptered)
        .args(["-f", "ffmetadata", "-i"])
        .arg(&metadata)
        .args([
            "-map",
            "0:a",
            "-c:a",
            "copy",
            "-map_chapters",
            "1",
            "-f",
            "ipod"
        ])
        .arg(&short_chapters)
        .status()
        .unwrap()
        .success());
    let mut project = backend.open(&short_chapters).unwrap();
    let before = probe_json(&backend, &short_chapters, &["-show_chapters"]);
    assert_eq!(before["chapters"][0]["end_time"], "0.420000");
    assert_eq!(before["chapters"][1]["end_time"], "0.850000");
    let unchanged = dir.path().join("same-chapters.m4b");
    backend
        .export_metadata_only(&project, &unchanged, &mut |_| {})
        .unwrap();
    assert_eq!(
        before,
        probe_json(&backend, &unchanged, &["-show_chapters"])
    );
    project.chapters[1].title = "Renamed".into();
    let renamed = dir.path().join("renamed-chapter.m4b");
    backend
        .export_metadata_only(&project, &renamed, &mut |_| {})
        .unwrap();
    let after = probe_json(&backend, &renamed, &["-show_chapters"]);
    assert_eq!(after["chapters"][1]["end_time"], "0.850000");
    assert_eq!(backend.open(&renamed).unwrap().chapters[1].title, "Renamed");

    project.chapters.clear();
    assert!(project.validate().is_err());
    let removed = dir.path().join("removed.m4b");
    backend
        .export_metadata_only(&project, &removed, &mut |_| {})
        .unwrap();
    assert!(backend.probe(&removed).unwrap().chapters.is_empty());
    let reopened = backend.open(&removed).unwrap();
    assert!(reopened.synthesized_source_chapter.is_some());
    let second_save = dir.path().join("removed-again.m4b");
    backend
        .export_metadata_only(&reopened, &second_save, &mut |_| {})
        .unwrap();
    assert!(backend.probe(&second_save).unwrap().chapters.is_empty());
}

fn bundled_acceptance() -> (tempfile::TempDir, DesktopFfmpeg) {
    let bundle = std::env::var_os("M4B_TEST_BUNDLED_FFMPEG_DIR").expect(
        "Set M4B_TEST_BUNDLED_FFMPEG_DIR to the directory containing bundled ffmpeg and ffprobe",
    );
    let bundle = std::fs::canonicalize(bundle).unwrap();
    let backend = DesktopFfmpeg::discover_in(Some(&bundle));
    for tool in [&backend.ffmpeg, &backend.ffprobe] {
        assert!(tool.is_absolute() && tool.starts_with(&bundle) && tool.is_file());
        let banner = Command::new(tool).arg("-version").output().unwrap();
        assert!(banner.status.success());
        assert!(String::from_utf8_lossy(&banner.stdout)
            .lines()
            .next()
            .unwrap()
            .contains("version 8.0.1"));
    }
    (tempfile::tempdir().unwrap(), backend)
}

fn run_fixture(command: &mut Command) {
    let result = command.output().unwrap();
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn export_large_fixture(
    backend: &DesktopFfmpeg,
    source: &Path,
    output: &Path,
    expected_ms: u64,
    min_size: u64,
) {
    let mut project = backend.open(source).unwrap();
    project.metadata.title = "Synthetic audiobook".into();
    project.metadata.author = "Synthetic author".into();
    project.metadata.publisher = "Synthetic publisher".into();
    project.settings.vbr_quality = None;
    project.settings.lossless_remux = true;
    project.chapters = vec![
        Chapter {
            start_ms: 0,
            title: "First half".into(),
        },
        Chapter {
            start_ms: expected_ms / 2,
            title: "Second half".into(),
        },
    ];
    assert!(project.can_remux());
    let mut verifying = false;
    let mut verified_us = 0;
    backend
        .export(
            &project,
            output,
            Arc::new(AtomicBool::new(false)),
            &mut |event| match event {
                ExportEvent::Phase(ExportPhase::VerifyingAudio) => verifying = true,
                ExportEvent::Activity { media_time_us, .. } if verifying => {
                    verified_us = verified_us.max(media_time_us);
                }
                _ => {}
            },
        )
        .unwrap();
    assert!(verified_us.abs_diff(expected_ms * 1000) < 500_000);
    assert!(output.metadata().unwrap().len() > min_size);
    let probe = backend.probe(output).unwrap();
    assert_eq!(probe.track.codec, "aac");
    assert!(probe.track.duration_ms.abs_diff(expected_ms) < 500);
    assert_eq!(probe.metadata.title, project.metadata.title);
    assert_eq!(probe.metadata.author, project.metadata.author);
    assert_eq!(probe.metadata.publisher, project.metadata.publisher);
    assert_eq!(probe.chapters, project.chapters);
}

#[test]
#[ignore = "opt-in: Linux with procfs, bundled FFmpeg, 5 GiB available memory and a full decode"]
fn bundled_classic_m4b_100_hours() {
    use std::io::Write;
    let (dir, backend) = bundled_acceptance();
    let elementary = dir.path().join("silence.aac");
    let source = dir.path().join("source.m4a");
    let output = dir.path().join("100-hours.m4b");
    let frame = [
        0xff, 0xf1, 0x4c, 0x40, 0x01, 0x7f, 0xfc, 0x01, 0x18, 0x20, 0x07,
    ];
    let packets = 16_875_000;
    let mut input = std::io::BufWriter::new(std::fs::File::create(&elementary).unwrap());
    let block = frame.repeat(1024);
    for _ in 0..packets / 1024 {
        input.write_all(&block).unwrap();
    }
    input
        .write_all(&block[..(packets % 1024) * frame.len()])
        .unwrap();
    input.into_inner().unwrap();
    run_fixture(
        Command::new(&backend.ffmpeg)
            .args(["-v", "error", "-max_alloc", "1610612736", "-f", "aac", "-i"])
            .arg(&elementary)
            .args(["-c:a", "copy", "-bsf:a", "aac_adtstoasc", "-f", "ipod"])
            .arg(&source),
    );
    export_large_fixture(&backend, &source, &output, 360_000_000, 0);
}

#[test]
fn looped_aac_fixture_preserves_decoded_coverage() {
    const AAC_FRAME_SAMPLES: usize = 1024;
    const EXPECTED_SAMPLES: usize = 8 * 48_000;
    const SEED_SAMPLES: usize = 48 * AAC_FRAME_SAMPLES;
    // The encoder adds one priming packet to the PCM frames.
    const SEED_PACKETS: usize = SEED_SAMPLES / AAC_FRAME_SAMPLES + 1;
    let dir = tempfile::tempdir().unwrap();
    let backend = DesktopFfmpeg::default();
    let seed = dir.path().join("seed.m4a");
    let source = dir.path().join("looped.m4a");
    // End the PCM input on an AAC frame boundary so the seed has no partial tail packet.
    run_fixture(
        Command::new(&backend.ffmpeg)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-af",
                &format!("atrim=end_sample={SEED_SAMPLES}"),
            ])
            .args(["-c:a", "aac", "-threads:a", "1", "-f", "ipod"])
            .arg(&seed),
    );
    // Replaying the seed edit list drops encoder delay on every loop while
    // retaining timestamp gaps. Ignore it only for this synthetic generator.
    run_fixture(
        Command::new(&backend.ffmpeg)
            .args([
                "-v",
                "error",
                "-ignore_editlist",
                "1",
                "-stream_loop",
                "-1",
                "-i",
            ])
            .arg(&seed)
            .args(["-t", "8", "-c:a", "copy", "-f", "ipod"])
            .arg(&source),
    );
    let decoded = Command::new(&backend.ffmpeg)
        .args(["-v", "error", "-xerror", "-i"])
        .arg(&source)
        .args([
            "-map",
            "0:a:0",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-c:a",
            "pcm_s16le",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .output()
        .unwrap();
    assert!(
        decoded.status.success() && decoded.stderr.is_empty(),
        "Looped AAC decode exited with {}: {}",
        decoded.status,
        String::from_utf8_lossy(&decoded.stderr)
    );
    let probe = probe_json(
        &backend,
        &source,
        &["-select_streams", "a:0", "-show_packets"],
    );
    let packets = probe["packets"].as_array().expect("Expected AAC packets");
    let mut seam_packets = 0;
    for (index, packet) in packets.iter().enumerate() {
        // FFmpeg 6.1 can overlap the last packet with the first packet of the
        // next loop. The MP4 muxer gives the overlapping packet a one-sample
        // duration, but the AAC decoder still emits a full frame.
        if packet["duration"].as_u64() == Some(1) && (index + 1) % SEED_PACKETS == 0 {
            seam_packets += 1;
        } else {
            assert_eq!(
                packet["duration"].as_u64(),
                Some(AAC_FRAME_SAMPLES as u64),
                "Unexpected AAC packet duration at packet {index}: {packet}"
            );
        }
    }
    let expected_decoded_samples = EXPECTED_SAMPLES + seam_packets * AAC_FRAME_SAMPLES;
    assert_eq!(
        decoded.stdout.len(),
        expected_decoded_samples * 2,
        "Decoded {} samples ({} mono s16le bytes), expected {expected_decoded_samples} samples \
         ({EXPECTED_SAMPLES} coverage samples plus {seam_packets} AAC seam packets)",
        decoded.stdout.len() / 2,
        decoded.stdout.len()
    );
}

#[test]
#[ignore = "opt-in: bundled FFmpeg, 20 GiB temp space and a full decode of a >4 GiB M4B"]
fn bundled_classic_m4b_over_4_gib() {
    let (dir, backend) = bundled_acceptance();
    let pcm = dir.path().join("noise.wav");
    let seed = dir.path().join("seed.m4a");
    let source = dir.path().join("source.m4a");
    let output = dir.path().join("over-4gib.m4b");
    // Deterministic stereo noise keeps the actual AAC bitrate near the target.
    let bytes = 48_000u32 * 4 * 8;
    let mut wave = Vec::new();
    wave.extend(b"RIFF");
    wave.extend((36 + bytes).to_le_bytes());
    wave.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    wave.extend(48_000u32.to_le_bytes());
    wave.extend(192_000u32.to_le_bytes());
    wave.extend(b"\x04\0\x10\0data");
    wave.extend(bytes.to_le_bytes());
    let mut state = 1u32;
    for _ in 0..bytes / 2 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        wave.extend(((state >> 16) as u16).to_le_bytes());
    }
    std::fs::write(&pcm, wave).unwrap();
    run_fixture(
        Command::new(&backend.ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(&pcm)
            .args([
                "-c:a",
                "aac",
                "-threads:a",
                "1",
                "-b:a",
                "320k",
                "-f",
                "ipod",
            ])
            .arg(&seed),
    );
    run_fixture(
        Command::new(&backend.ffmpeg)
            .args([
                "-v",
                "error",
                "-max_alloc",
                "1073741824",
                "-ignore_editlist",
                "1",
                "-stream_loop",
                "-1",
                "-i",
            ])
            .arg(&seed)
            .args(["-t", "151200", "-c:a", "copy", "-f", "ipod"])
            .arg(&source),
    );
    assert!(source.metadata().unwrap().len() > 4 * 1024 * 1024 * 1024);
    export_large_fixture(
        &backend,
        &source,
        &output,
        151_200_000,
        4 * 1024 * 1024 * 1024,
    );
}
