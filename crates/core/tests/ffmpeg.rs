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
            assert!(reopened.can_remux());
            assert_eq!(reopened.metadata.series, project.metadata.series);
            assert_eq!(reopened.metadata.volume, volume);
            reopened.metadata.series.clear();
            reopened.metadata.volume.clear();
            let cleared = dir.path().join("cleared.m4b");
            backend
                .export(&reopened, &cleared, Arc::default(), &mut |_| {})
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
    use std::io::Write;
    let mut input = std::fs::File::create(&elementary).unwrap();
    let block = SILENT_FRAME.repeat(1024);
    for _ in 0..2839 {
        input.write_all(&block).unwrap();
    }
    drop(input);
    assert!(Command::new(&backend.ffmpeg)
        .args(["-v", "error", "-max_alloc", "268435456", "-f", "aac", "-i"])
        .arg(&elementary)
        .args(["-t", "62000", "-c:a", "copy", "-f", "ipod"])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    let mut project = Project::default();
    project.import(&backend, vec![source]).unwrap();
    assert!(project.can_remux());
    let mut verifying = false;
    let mut verified_time_us = 0;
    let mut published = false;
    backend
        .export(
            &project,
            &output,
            Arc::new(AtomicBool::new(false)),
            &mut |event| match event {
                ExportEvent::Phase(ExportPhase::VerifyingAudio) => verifying = true,
                ExportEvent::Activity { media_time_us, .. } if verifying => {
                    verified_time_us = verified_time_us.max(media_time_us);
                }
                ExportEvent::Progress(1.) => published = true,
                _ => {}
            },
        )
        .unwrap();
    assert!(published && output.is_file());
    assert!(verified_time_us.abs_diff(62_000_000_000) < 500_000);
    let track = backend.probe(&output).unwrap().track;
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
    assert!(project.can_remux());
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
