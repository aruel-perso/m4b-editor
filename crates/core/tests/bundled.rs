use m4b_editor_core::DesktopFfmpeg;

#[test]
fn bundled_tools_are_preferred_by_absolute_executable_directory() {
    let directory = tempfile::tempdir().unwrap();
    let bin = directory.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let ffmpeg = bin.join(format!("ffmpeg{suffix}"));
    let ffprobe = bin.join(format!("ffprobe{suffix}"));
    std::fs::write(&ffmpeg, b"test fixture, never executed").unwrap();
    std::fs::write(&ffprobe, b"test fixture, never executed").unwrap();
    for name in [format!("ffmpeg{suffix}"), format!("ffprobe{suffix}")] {
        std::fs::write(directory.path().join(name), b"historical layout").unwrap();
    }
    let backend = DesktopFfmpeg::discover_in(Some(directory.path()));
    assert_eq!(backend.ffmpeg, ffmpeg);
    assert_eq!(backend.ffprobe, ffprobe);
    assert!(backend.ffmpeg.is_absolute());
    std::fs::remove_file(ffprobe).unwrap();
    let legacy = DesktopFfmpeg::discover_in(Some(directory.path()));
    assert_eq!(legacy.ffmpeg.parent(), Some(directory.path()));
    assert_eq!(legacy.ffprobe.parent(), Some(directory.path()));
}

#[test]
fn developer_build_without_bundle_can_use_path() {
    let backend = DesktopFfmpeg::discover_in(None);
    assert_eq!(
        backend.ffmpeg,
        std::path::PathBuf::from(if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        })
    );
    assert_eq!(
        backend.ffprobe,
        std::path::PathBuf::from(if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        })
    );
}
