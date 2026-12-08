//! Admission for the in-memory sample indexes of classic M4B.
use crate::*;
use serde_json::Value;

const MIB: u64 = 1024 * 1024;
pub(crate) const INPUT_FLOOR: u64 = 128 * MIB;
const OUTPUT_FLOOR: u64 = 64 * MIB;
const MAX_ALLOCATION: u64 = 1536 * MIB;
const MAX_PEAK: u64 = 4096 * MIB;
// macOS uses this fixed 1 GiB admission budget because it has no live headroom check.
const FALLBACK_BUDGET: u64 = 1024 * MIB;

#[derive(Clone, Copy, Default)]
pub(crate) struct Samples {
    largest: u64,
    total: u64,
}

impl Samples {
    pub(crate) fn add(&mut self, count: u64) -> Result<()> {
        self.largest = self.largest.max(count);
        self.total = self
            .total
            .checked_add(count)
            .context("Audio packet count overflow")?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct InputPlan {
    pub(crate) probe: u64,
    pub(crate) verify: u64,
    peak: u64,
}

impl InputPlan {
    fn new(samples: Samples, floor: u64) -> Result<Self> {
        // MOV retains 24 bytes per initial index entry. Rebuilding the index
        // can retain both arrays, expanded timing data and allocator slack.
        // Source sample tables are charged separately by MediaInput::admit.
        Ok(Self {
            probe: bytes(samples.largest, 56)?.max(floor),
            verify: bytes(samples.largest, 64)?.max(floor),
            peak: bytes(samples.total, 104)?
                .checked_add(floor)
                .context("Audio memory estimate overflow")?,
        })
    }
}

pub(crate) fn open_regular(path: &Path) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Keep readers compatible, but deny writers and pathname replacement
        // while this admitted input is retained by the media job.
        options.share_mode(1); // FILE_SHARE_READ
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    ensure!(
        fs::metadata(path)?.is_file(),
        "Media source must be a regular file"
    );
    let file = options
        .open(path)
        .with_context(|| format!("Open media source {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "Media source must be a regular file"
    );
    Ok(file)
}

#[cfg(any(target_os = "macos", test))]
fn needs_read_snapshot(stable: bool, classic: bool, plan: InputPlan) -> bool {
    !stable && classic && plan.verify > INPUT_FLOOR
}

#[cfg(any(target_os = "macos", test))]
fn needs_copy_snapshot(stable: bool, classic: bool, samples: Samples) -> Result<bool> {
    Ok(!stable && classic && mux_bytes(samples.largest)? > INPUT_FLOOR)
}

pub(crate) struct MediaInput {
    pub(crate) original: PathBuf,
    pub(crate) read_path: PathBuf,
    _file: fs::File,
    #[cfg(target_os = "macos")]
    _snapshot: Option<tempfile::TempDir>,
    #[cfg(target_os = "macos")]
    before: fs::Metadata,
    pub(crate) stable: bool,
}

impl MediaInput {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let original =
            dunce::canonicalize(path).with_context(|| format!("Read source {}", path.display()))?;
        let file = open_regular(&original)?;
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let read_path = PathBuf::from(format!(
                "/proc/{}/fd/{}",
                std::process::id(),
                file.as_raw_fd()
            ));
            if open_regular(&read_path).is_ok() {
                // FFmpeg opens the retained inode with its own seek position.
                return Ok(Self {
                    original,
                    read_path,
                    _file: file,
                    stable: true,
                });
            }
        }
        Ok(Self {
            #[cfg(target_os = "macos")]
            before: file.metadata()?,
            read_path: original.clone(),
            original,
            _file: file,
            #[cfg(target_os = "macos")]
            _snapshot: None,
            stable: cfg!(windows),
        })
    }

    pub(crate) fn admit(&mut self, job: &Job) -> Result<(InputPlan, crate::mp4::Index)> {
        job.check()?;
        let index = crate::mp4::index_samples(&mut self._file)?;
        let mut plan = InputPlan::new(index.samples, INPUT_FLOOR)?;
        plan.peak = plan
            .peak
            .checked_add(index.table_peak)
            .context("MP4 table memory estimate overflow")?;
        plan.probe = plan.probe.max(index.table_allocation);
        plan.verify = plan.verify.max(index.table_allocation);
        admit(
            "source probe and decode",
            plan.verify,
            plan.peak,
            memory_budget(),
        )?;
        #[cfg(target_os = "macos")]
        if needs_read_snapshot(self.stable, index.classic, plan) {
            self.retain_snapshot(job)?;
        }
        if !self.stable || !index.classic {
            ensure!(plan.verify <= INPUT_FLOOR,
                "This source requires widened MP4 reads without a retained classic MP4 input; split or repackage it");
        }
        Ok((plan, index))
    }

    pub(crate) fn retain_for_copy(
        &mut self,
        _job: &Job,
        _index: &crate::mp4::Index,
        _samples: Samples,
    ) -> Result<bool> {
        #[cfg(target_os = "macos")]
        if needs_copy_snapshot(self.stable, _index.classic, _samples)? {
            self.retain_snapshot(_job)?;
            return Ok(true);
        }
        Ok(false)
    }

    #[cfg(target_os = "macos")]
    fn retain_snapshot(&mut self, job: &Job) -> Result<()> {
        let (snapshot, path) = snapshot_source(&mut self._file, &self.before, job)?;
        self._file = open_regular(&path)?;
        self.read_path = path;
        self._snapshot = Some(snapshot);
        self.stable = true;
        Ok(())
    }
}

#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
fn snapshot_source(
    source: &mut fs::File,
    before: &fs::Metadata,
    job: &Job,
) -> Result<(tempfile::TempDir, PathBuf)> {
    use std::{
        io::{Read, Seek, SeekFrom},
        os::unix::fs::{MetadataExt, PermissionsExt},
    };

    // Compare handle metadata across indexing and copying. Ignore atime,
    // which can change as a result of these reads.
    let unchanged = |after: fs::Metadata| -> Result<()> {
        ensure!(
            before.len() == after.len()
                && before.mtime() == after.mtime()
                && before.mtime_nsec() == after.mtime_nsec()
                && before.ctime() == after.ctime()
                && before.ctime_nsec() == after.ctime_nsec(),
            "Media source changed during snapshot"
        );
        Ok(())
    };

    job.check()?;
    unchanged(source.metadata()?)?;
    let snapshot = tempfile::Builder::new()
        .prefix("m4b-editor-source-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .context("Create media source snapshot directory")?;
    jobs::preflight_bytes(snapshot.path(), before.len())?;
    let path = snapshot.path().join("source.m4b");
    let mut output = fs::File::create_new(&path).context("Create media source snapshot")?;
    source.seek(SeekFrom::Start(0))?;
    let mut remaining = before.len();
    let mut buffer = [0; 65536];
    while remaining > 0 {
        job.check()?;
        let capacity = remaining.min(buffer.len() as u64) as usize;
        let count = source.read(&mut buffer[..capacity])?;
        ensure!(count > 0, "Media source truncated during snapshot");
        output.write_all(&buffer[..count])?;
        remaining -= count as u64;
    }
    unchanged(source.metadata()?)?;
    job.check()?;
    Ok((snapshot, path))
}

pub(crate) struct OutputPlan {
    pub(crate) mux: u64,
    pub(crate) read: InputPlan,
}

fn bytes(count: u64, stride: u64) -> Result<u64> {
    count
        .checked_mul(stride)
        .context("Audio memory estimate overflow; split the audiobook")
}

fn packets(duration_ms: u64, rate: u64, frame_samples: u64) -> Result<u64> {
    bytes(duration_ms, rate)?
        .div_ceil(1000 * frame_samples)
        .checked_add(2)
        .context("Audio packet count overflow; split the audiobook")
}

pub(crate) fn stream_duration_ms(stream: &Value) -> Option<u64> {
    let seconds = stream["duration"].as_str()?.parse::<f64>().ok()?;
    (seconds.is_finite() && seconds > 0. && seconds < 1e9).then(|| (seconds * 1000.).ceil() as u64)
}

fn copied_packets(stream: &Value, index: &crate::mp4::Index) -> Result<u64> {
    let id = stream["id"].as_str().and_then(|id| {
        if let Some(hex) = id.strip_prefix("0x") {
            u64::from_str_radix(hex, 16).ok()
        } else {
            id.parse().ok()
        }
    });
    if index.classic {
        if let Some(&count) = id.and_then(|id| index.tracks.get(&id)).filter(|&&n| n > 0) {
            return Ok(count);
        }
    }
    let frames = stream["nb_frames"]
        .as_str()
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|&n| n > 0);
    // Without a classic table bound, a reported frame count alone cannot
    // account for edit replay or fragmented packet counts.
    ensure!(
        stream["codec_name"] == "aac",
        "No defensible packet bound for this M4B copy stream; repackage or transcode the audio"
    );
    let duration_ms =
        stream_duration_ms(stream).context("Missing per-stream duration for M4B copy")?;
    let rate = stream["sample_rate"]
        .as_str()
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .context("Missing source sample rate for M4B copy; reimport or transcode the audio")?;
    // Includes 480-sample AAC-LD/ELD as well as LC's 960/1024.
    Ok(packets(duration_ms, rate, 480)?.max(frames.unwrap_or(0)))
}

pub(crate) fn mapped_samples<'a>(
    streams: impl Iterator<Item = &'a Value>,
    selected: Option<u32>,
    index: &crate::mp4::Index,
) -> Result<Samples> {
    let mut samples = Samples::default();
    for stream in streams.filter(|s| {
        s["codec_type"] == "audio"
            && selected.is_none_or(|i| s["index"].as_u64() == Some(u64::from(i)))
    }) {
        samples.add(copied_packets(stream, index)?)?;
    }
    ensure!(
        samples.total > 0,
        "No audio packets for the M4B copy mapping"
    );
    Ok(samples)
}

// FFmpeg 8.0.1 MOVIentry is 72 bytes on 64-bit targets and grows
// in blocks of 1024. Allow 12.5% headroom for packet-count variation.
fn mux_bytes(count: u64) -> Result<u64> {
    bytes(count.div_ceil(1024), 1024 * 81)
}

impl OutputPlan {
    pub(crate) fn transcode(duration_ms: u64, tracks: usize) -> Result<Self> {
        Self::transcode_with_budget(duration_ms, tracks, memory_budget(), OUTPUT_FLOOR)
    }

    fn transcode_with_budget(
        duration_ms: u64,
        tracks: usize,
        budget: u64,
        mux_floor: u64,
    ) -> Result<Self> {
        let mut samples = Samples::default();
        // 48 kHz staging, AAC-LC at 1024 samples per packet. Include encoder
        // delay/padding and allow 100 ms per track for source timeline rounding.
        let duration_ms = duration_ms
            .checked_add(bytes(tracks as u64, 100)?)
            .context("Audio duration overflow; split the audiobook")?;
        samples.add(packets(duration_ms, 48_000, 1024)?)?;
        Self::new(samples, None, budget, mux_floor)
    }

    pub(crate) fn copy(
        samples: Samples,
        source: InputPlan,
        retained_classic: bool,
    ) -> Result<Self> {
        let plan = Self::new(samples, Some(source), memory_budget(), OUTPUT_FLOOR)?;
        ensure!(
            retained_classic || plan.mux <= INPUT_FLOOR,
            "Widened M4B copy requires a retained classic MP4 input"
        );
        Ok(plan)
    }

    fn new(
        samples: Samples,
        source: Option<InputPlan>,
        budget: u64,
        mux_floor: u64,
    ) -> Result<Self> {
        let mux = mux_bytes(samples.largest)?
            .max(mux_floor)
            .max(source.map_or(0, |p| p.verify));
        let mux_peak = mux_bytes(samples.total)?
            .checked_add(source.map_or(0, |p| p.peak))
            .and_then(|n| n.checked_add(OUTPUT_FLOOR))
            .context("M4B mux memory estimate overflow; split the audiobook")?;
        let read = InputPlan::new(samples, OUTPUT_FLOOR)?;
        admit("mux", mux, mux_peak, budget)?;
        admit("output probe", read.probe, read.peak, budget)?;
        admit("full audio verification", read.verify, read.peak, budget)?;
        Ok(Self { mux, read })
    }
}

#[cfg(test)]
pub(crate) fn small_mux_regression_plan(duration_ms: u64, floor: u64) -> Result<OutputPlan> {
    OutputPlan::transcode_with_budget(duration_ms, 0, MAX_PEAK, floor)
}

fn admit(phase: &str, allocation: u64, peak: u64, budget: u64) -> Result<()> {
    ensure!(
        allocation <= MAX_ALLOCATION && peak <= MAX_PEAK,
        "M4B {phase} exceeds the memory policy ({} MiB per allocation, {} MiB total estimated, limits {} and {} MiB). Split the audiobook",
        allocation.div_ceil(MIB), peak.div_ceil(MIB), MAX_ALLOCATION / MIB, MAX_PEAK / MIB
    );
    ensure!(
        peak <= budget,
        "Insufficient memory for M4B {phase}: estimated {} MiB, budget {} MiB. Free memory, raise the container memory limit, or split the audiobook",
        peak.div_ceil(MIB), budget / MIB
    );
    Ok(())
}

fn memory_budget() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let host = fs::read_to_string("/proc/meminfo").ok().and_then(|info| {
            info.lines().find_map(|line| {
                line.strip_prefix("MemAvailable:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()?
                    .checked_mul(1024)
            })
        });
        let cgroup = cgroup_available().unwrap_or(Some(FALLBACK_BUDGET));
        if let Some(available) = host.into_iter().chain(cgroup).min() {
            return available - available / 4;
        }
    }
    #[cfg(windows)]
    if let Some(available) = windows_available_memory() {
        return available - available / 4;
    }
    FALLBACK_BUDGET
}

#[cfg(windows)]
fn windows_available_memory() -> Option<u64> {
    #[repr(C)]
    struct MemoryStatus {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        available_phys: u64,
        total_page_file: u64,
        available_page_file: u64,
        total_virtual: u64,
        available_virtual: u64,
        available_extended_virtual: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    }
    let mut status = MemoryStatus {
        length: std::mem::size_of::<MemoryStatus>() as u32,
        memory_load: 0,
        total_phys: 0,
        available_phys: 0,
        total_page_file: 0,
        available_page_file: 0,
        total_virtual: 0,
        available_virtual: 0,
        available_extended_virtual: 0,
    };
    // MEMORYSTATUSEX owns no pointers; the API fills the size-checked structure.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return None;
    }
    Some(status.available_phys.min(status.available_virtual))
}

#[cfg(target_os = "linux")]
fn cgroup_available() -> Result<Option<u64>> {
    let membership = fs::read_to_string("/proc/self/cgroup")?;
    let mounts = fs::read_to_string("/proc/self/mountinfo")?;
    cgroup_available_from(&membership, &mounts)
}

#[cfg(target_os = "linux")]
fn mount_path(field: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut bytes = field.as_bytes().iter().copied();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        decoded.push(if byte == b'\\' {
            match [bytes.next()?, bytes.next()?, bytes.next()?] {
                [b'0', b'4', b'0'] => b' ',
                [b'0', b'1', b'1'] => b'\t',
                [b'0', b'1', b'2'] => b'\n',
                [b'1', b'3', b'4'] => b'\\',
                _ => return None,
            }
        } else {
            byte
        });
    }
    Some(std::ffi::OsString::from_vec(decoded).into())
}

#[cfg(target_os = "linux")]
fn cgroup_reclaimable(stat: &str, v2: bool, usage: u64) -> u64 {
    let value = |key| {
        stat.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next()? == key)
                .then(|| fields.next()?.parse::<u64>().ok())
                .flatten()
        })
    };
    let keys = if v2 {
        ["inactive_file", "file_dirty", "file_writeback"]
    } else {
        ["total_inactive_file", "total_dirty", "total_writeback"]
    };
    match (value(keys[0]), value(keys[1]), value(keys[2])) {
        (Some(inactive), Some(dirty), Some(writeback)) => inactive
            .saturating_sub(dirty.saturating_add(writeback))
            .min(usage),
        _ => 0,
    }
}

#[cfg(target_os = "linux")]
fn cgroup_available_from(membership: &str, mounts: &str) -> Result<Option<u64>> {
    let mut available = None;
    let mut unresolved = false;
    for line in membership.lines() {
        let mut fields = line.splitn(3, ':');
        let (Some(_), Some(controllers), Some(group)) =
            (fields.next(), fields.next(), fields.next())
        else {
            bail!("Invalid cgroup membership");
        };
        let v2 = controllers.is_empty();
        if !v2
            && !controllers
                .split(',')
                .any(|controller| controller == "memory")
        {
            continue;
        }
        let group = Path::new(group);
        ensure!(
            group.is_absolute()
                && !group
                    .components()
                    .any(|c| c == std::path::Component::ParentDir),
            "Invalid cgroup memory membership path"
        );
        let (limit, usage) = if v2 {
            ("memory.max", "memory.current")
        } else {
            ("memory.limit_in_bytes", "memory.usage_in_bytes")
        };
        let mut matched = false;
        let mut full_hierarchy = false;
        for (root, mount) in mounts.lines().filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let mut filesystem = after.split_whitespace();
            let kind = filesystem.next()?;
            filesystem.next()?;
            let options = filesystem.next()?;
            if !(v2 && kind == "cgroup2"
                || !v2 && kind == "cgroup" && options.split(',').any(|option| option == "memory"))
            {
                return None;
            }
            let mut fields = before.split_whitespace().skip(3);
            Some((mount_path(fields.next()?)?, mount_path(fields.next()?)?))
        }) {
            // A namespace-relative hierarchy is usable when its mount exposes
            // "/" in the same coordinate system as /proc/self/cgroup.
            let Ok(relative) = group.strip_prefix(&root) else {
                continue;
            };
            matched = true;
            full_hierarchy |= root == Path::new("/");
            for ancestor in relative.ancestors() {
                let directory = mount.join(ancestor);
                let read = |name| fs::read_to_string(directory.join(name));
                // The true v2 root has no memory controller limit files.
                let value = match read(limit) {
                    Err(e)
                        if v2
                            && root == Path::new("/")
                            && ancestor.as_os_str().is_empty()
                            && e.kind() == std::io::ErrorKind::NotFound
                            && directory.join("cgroup.controllers").is_file() =>
                    {
                        continue
                    }
                    Ok(value) => value,
                    Err(_) => {
                        unresolved = true;
                        continue;
                    }
                };
                if v2 && value.trim() == "max" {
                    continue;
                }
                let Ok(limit) = value.trim().parse::<u64>() else {
                    unresolved = true;
                    continue;
                };
                let free = if let Some(usage) =
                    read(usage).ok().and_then(|v| v.trim().parse::<u64>().ok())
                {
                    let reclaimable = read("memory.stat")
                        .ok()
                        .map_or(0, |stat| cgroup_reclaimable(&stat, v2, usage));
                    limit.saturating_sub(usage.saturating_sub(reclaimable))
                } else {
                    unresolved = true;
                    limit.min(FALLBACK_BUDGET)
                };
                available = Some(available.map_or(free, |previous: u64| previous.min(free)));
            }
        }
        // Ancestors above a subtree mount are invisible.
        unresolved |= !matched || !full_hierarchy;
    }
    if unresolved {
        available = Some(available.unwrap_or(u64::MAX).min(FALLBACK_BUDGET));
    }
    Ok(available)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcode(hours_ms: u64, budget: u64) -> Result<OutputPlan> {
        OutputPlan::transcode_with_budget(hours_ms, 0, budget, OUTPUT_FLOOR)
    }

    #[test]
    fn audio_memory_crosses_old_mux_ceiling_and_admits_100_hours() {
        let before = packets(22 * 3_600_000, 48_000, 1024).unwrap();
        let after = packets(81_000_000, 48_000, 1024).unwrap();
        assert!(before.div_ceil(1024) * 1024 * 72 < 256 * MIB);
        assert!(after.div_ceil(1024) * 1024 * 72 > 256 * MIB);
        assert!(transcode(81_000_000, MAX_PEAK).unwrap().mux > 256 * MIB);
        let plan = transcode(100 * 3_600_000, MAX_PEAK).unwrap();
        assert!(plan.read.probe > 512 * MIB);
        assert!(plan.mux > plan.read.verify && plan.read.verify > plan.read.probe);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_cache_credit_is_clean_inactive_only_and_fail_closed() {
        assert_eq!(
            cgroup_reclaimable(
                "inactive_file 800\nfile_dirty 100\nfile_writeback 50\nactive_file 9000\n",
                true,
                1000
            ),
            650
        );
        assert_eq!(cgroup_reclaimable("total_inactive_file 800\ntotal_dirty 100\ntotal_writeback 50\ninactive_file 9000\n", false, 1000), 650);
        assert_eq!(cgroup_reclaimable("inactive_file 800\n", true, 1000), 0);
        assert_eq!(
            cgroup_reclaimable(
                "inactive_file bad\nfile_dirty 0\nfile_writeback 0\n",
                true,
                1000
            ),
            0
        );
        assert_eq!(
            cgroup_reclaimable(
                "inactive_file 800\nfile_dirty 900\nfile_writeback 50\n",
                true,
                1000
            ),
            0
        );
        assert_eq!(
            cgroup_reclaimable(
                "inactive_file 800\nfile_dirty 0\nfile_writeback 0\n",
                true,
                100
            ),
            100
        );
        assert_eq!(cgroup_reclaimable("inactive_file 18446744073709551615\nfile_dirty 18446744073709551615\nfile_writeback 1\n", true, 100), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_cache_credit_still_obeys_tightest_ancestor() {
        let temp = tempfile::tempdir().unwrap();
        let leaf = temp.path().join("leaf");
        fs::create_dir(&leaf).unwrap();
        for (dir, limit, usage, cached) in [
            (temp.path(), "1000", "950", "100"),
            (leaf.as_path(), "2000", "1800", "500"),
        ] {
            fs::write(dir.join("memory.max"), limit).unwrap();
            fs::write(dir.join("memory.current"), usage).unwrap();
            fs::write(
                dir.join("memory.stat"),
                format!("inactive_file {cached}\nfile_dirty 10\nfile_writeback 20\n"),
            )
            .unwrap();
        }
        let mounts = format!(
            "30 23 0:29 / {} rw - cgroup2 none rw",
            temp.path().display()
        );
        assert_eq!(
            cgroup_available_from("0::/leaf", &mounts).unwrap(),
            Some(120)
        );
        fs::write(temp.path().join("memory.stat"), "inactive_file bad").unwrap();
        assert_eq!(
            cgroup_available_from("0::/leaf", &mounts).unwrap(),
            Some(50)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn audio_memory_cgroup_uses_tightest_ancestor_for_v1_and_v2() {
        let temp = tempfile::tempdir().unwrap();
        let mount = temp.path().join(r"mount point\memory");
        let escaped_mount = mount
            .to_string_lossy()
            .replace('\\', r"\134")
            .replace(' ', r"\040");
        let leaf = mount.join("app/worker");
        fs::create_dir_all(&leaf).unwrap();
        for (fs_type, options, membership, limit, usage) in [
            (
                "cgroup2",
                "rw",
                "0::/slice root\\memory/app/worker",
                "memory.max",
                "memory.current",
            ),
            (
                "cgroup",
                "rw,memory",
                "4:memory:/slice root\\memory/app/worker",
                "memory.limit_in_bytes",
                "memory.usage_in_bytes",
            ),
        ] {
            let mountinfo = format!(
                "30 23 0:29 /slice\\040root\\134memory {escaped_mount} rw - {fs_type} none {options}"
            );
            fs::write(mount.join(limit), "900").unwrap();
            fs::write(mount.join(usage), "800").unwrap();
            fs::write(leaf.join(limit), "400").unwrap();
            fs::write(leaf.join(usage), "50").unwrap();
            assert_eq!(
                cgroup_available_from(membership, &mountinfo).unwrap(),
                Some(100)
            );
            fs::write(leaf.join(usage), "401").unwrap();
            assert_eq!(
                cgroup_available_from(membership, &mountinfo).unwrap(),
                Some(0)
            );
            let other = mountinfo.replace(r"/slice\040root\134memory", "/unrelated");
            assert_eq!(
                cgroup_available_from(membership, &other).unwrap(),
                Some(FALLBACK_BUDGET)
            );
            let namespace = mountinfo.replace(r"/slice\040root\134memory", "/");
            fs::write(leaf.join(usage), "50").unwrap();
            let relative = membership.replace(r"/slice root\memory", "");
            assert_eq!(
                cgroup_available_from(&relative, &namespace).unwrap(),
                Some(100)
            );
            fs::remove_file(leaf.join(limit)).unwrap();
            assert_eq!(
                cgroup_available_from(&relative, &namespace).unwrap(),
                Some(100)
            );
        }
    }

    #[test]
    fn macos_snapshot_policy_uses_mapped_copy_samples() {
        let short = 48_000 / 1024;
        let long = 11 * 3600 * 48_000 / 1024;
        let mut index = crate::mp4::Index::default();
        index.classic = true;
        for (id, count) in [(1, short), (2, long)] {
            index.tracks.insert(id, count);
            index.samples.add(count).unwrap();
        }
        let streams = [
            serde_json::json!({"codec_type": "audio", "index": 0, "id": "0x1"}),
            serde_json::json!({"codec_type": "audio", "index": 1, "id": "0x2"}),
        ];
        let plan = InputPlan::new(index.samples, INPUT_FLOOR).unwrap();
        assert_eq!(plan.verify, INPUT_FLOOR);
        assert!(!needs_read_snapshot(false, index.classic, plan));
        let short = mapped_samples(streams.iter(), Some(0), &index).unwrap();
        let long = mapped_samples(streams.iter(), Some(1), &index).unwrap();
        let all = mapped_samples(streams.iter(), None, &index).unwrap();
        assert!(!needs_copy_snapshot(false, index.classic, short).unwrap());
        assert!(needs_copy_snapshot(false, index.classic, long).unwrap());
        assert!(needs_copy_snapshot(false, index.classic, all).unwrap());
        assert!(!needs_copy_snapshot(true, index.classic, long).unwrap());
        assert!(!needs_copy_snapshot(false, false, long).unwrap());

        index.samples.add(62_000 * 48_000 / 1024).unwrap();
        let wider_read = InputPlan::new(index.samples, INPUT_FLOOR).unwrap();
        assert!(needs_read_snapshot(false, index.classic, wider_read));
    }

    #[test]
    fn copy_uses_per_stream_durations_and_only_charges_mapped_outputs() {
        let streams = [
            serde_json::json!({"index":0,"codec_type":"audio","codec_name":"aac",
                "duration":"1","sample_rate":"48000","id":"0x1"}),
            serde_json::json!({"index":1,"codec_type":"audio","codec_name":"aac",
                "duration":"3600","sample_rate":"48000","id":"0x2"}),
        ];
        let mut index = crate::mp4::Index::default();
        let selected = mapped_samples(streams.iter(), Some(0), &index).unwrap();
        let all = mapped_samples(streams.iter(), None, &index).unwrap();
        assert_eq!(selected.total, 102);
        assert_eq!(all.total, 360_104);
        index.classic = true;
        index.tracks.extend([(1, 49), (2, 168_750)]);
        assert_eq!(
            mapped_samples(streams.iter(), Some(0), &index)
                .unwrap()
                .total,
            49
        );
        let mut unknown = streams[1].clone();
        unknown["codec_name"] = "alac".into();
        unknown["nb_frames"] = "123".into();
        assert_eq!(copied_packets(&unknown, &index).unwrap(), 168_750);
        assert!(copied_packets(&unknown, &Default::default()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn regular_open_rejects_fifo_and_directory() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let temp = tempfile::tempdir().unwrap();
        let fifo = temp.path().join("fifo.m4b");
        let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is a live NUL-terminated pathname.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(MediaInput::open(&fifo)
            .err()
            .unwrap()
            .to_string()
            .contains("regular file"));
        assert!(MediaInput::open(temp.path()).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn retained_read_survives_path_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("audio.m4b");
        fs::write(&path, "original").unwrap();
        let input = MediaInput::open(&path).unwrap();
        assert!(input.stable);
        fs::rename(&path, temp.path().join("previous.m4b")).unwrap();
        fs::write(&path, "replacement").unwrap();
        assert_eq!(fs::read(&input.read_path).unwrap(), b"original");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn snapshot_copies_retained_handle_and_cleans_up() {
        use std::io::{Seek, SeekFrom};

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("audio.m4b");
        let previous = temp.path().join("previous.m4b");
        let contents = vec![42; 65537];
        fs::write(&path, &contents).unwrap();
        let mut source = open_regular(&path).unwrap();
        fs::rename(&path, &previous).unwrap();
        fs::write(&path, "replacement").unwrap();

        let before = source.metadata().unwrap();
        let job = Job::default();
        source.seek(SeekFrom::Start(123)).unwrap();
        let (snapshot, copy) = snapshot_source(&mut source, &before, &job).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), contents);
        assert_eq!(fs::read(&previous).unwrap(), contents);
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        drop(snapshot);
        assert!(!copy.exists());

        let expired = Job::new(job.cancel.clone(), Duration::ZERO);
        let err = snapshot_source(&mut source, &before, &expired).unwrap_err();
        assert_eq!(err.to_string(), "Operation deadline exceeded");
        fs::write(&previous, "changed").unwrap();
        let err = snapshot_source(&mut source, &before, &job).unwrap_err();
        assert!(err.to_string().contains("source changed"));
        job.cancel.store(true, AtomicOrdering::Relaxed);
        let err = snapshot_source(&mut source, &before, &job).unwrap_err();
        assert_eq!(err.to_string(), "Operation cancelled");
    }

    #[cfg(windows)]
    #[test]
    fn windows_retained_read_denies_writers_and_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("audio.m4b");
        fs::write(&path, "original").unwrap();
        let input = MediaInput::open(&path).unwrap();
        assert!(input.stable);
        assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
        assert!(fs::rename(&path, temp.path().join("previous.m4b")).is_err());
        assert_eq!(fs::read(&input.read_path).unwrap(), b"original");
        drop(input);
        assert!(fs::OpenOptions::new().write(true).open(&path).is_ok());
        assert!(windows_available_memory().is_some_and(|available| available > 0));
    }

    #[test]
    fn audio_memory_uses_copy_density_and_rejects_excess() {
        let stream = serde_json::json!({"codec_name":"aac","sample_rate":"96000","nb_frames":"8100000",
            "duration":"36000","id":"0x1"});
        let mut index = crate::mp4::Index::default();
        index.classic = true;
        index.tracks.insert(1, 8_100_000);
        assert_eq!(copied_packets(&stream, &index).unwrap(), 8_100_000);
        let mut samples = Samples::default();
        samples
            .add(copied_packets(&stream, &index).unwrap())
            .unwrap();
        assert!(
            OutputPlan::new(samples, None, MAX_PEAK, OUTPUT_FLOOR)
                .unwrap()
                .mux
                > transcode(81_000_000, MAX_PEAK).unwrap().mux
        );
        let no_count =
            serde_json::json!({"codec_name":"aac","sample_rate":"96000","duration":"81000"});
        assert!(copied_packets(&no_count, &index).unwrap() > 8_100_000);
        assert!(transcode(u64::MAX, MAX_PEAK)
            .err()
            .unwrap()
            .to_string()
            .contains("overflow"));
        assert!(transcode(300 * 3_600_000, MAX_PEAK)
            .err()
            .unwrap()
            .to_string()
            .contains("memory policy"));
        assert!(transcode(100 * 3_600_000, 512 * MIB)
            .err()
            .unwrap()
            .to_string()
            .contains("Insufficient memory"));
    }
}
