use crate::updater::{self, Channel};
use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use std::{
    ffi::{c_void, OsString},
    fs::{self, File, OpenOptions},
    io::Read,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

type Handle = *mut c_void;
const NO_CONSOLE: u32 = 0x0800_0000;
const WAIT_LIMIT: u32 = 120_000;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn QueryFullProcessImageNameW(
        handle: Handle,
        flags: u32,
        output: *mut u16,
        size: *mut u32,
    ) -> i32;
    fn GetSystemDirectoryW(output: *mut u16, size: u32) -> u32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: Handle,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        value_type: *mut u32,
        data: *mut c_void,
        bytes: *mut u32,
    ) -> i32;
}

struct Parent(OwnedHandle);

impl Parent {
    fn acquire(pid: u32) -> Result<Self> {
        // SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION.
        let handle = unsafe { OpenProcess(0x0010_1000, 0, pid) };
        ensure!(
            !handle.is_null(),
            "Could not open the editor process: {}",
            std::io::Error::last_os_error()
        );
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    fn executable(&self) -> Result<PathBuf> {
        let mut path = vec![0_u16; 32768];
        let mut length = path.len() as u32;
        let result = unsafe {
            QueryFullProcessImageNameW(self.0.as_raw_handle(), 0, path.as_mut_ptr(), &mut length)
        };
        ensure!(result != 0, "Could not identify the editor process");
        Ok(OsString::from_wide(&path[..length as usize]).into())
    }

    fn wait(&self) -> Result<()> {
        ensure!(
            unsafe { WaitForSingleObject(self.0.as_raw_handle(), WAIT_LIMIT) } == 0,
            "The editor did not exit. Close it and retry the update."
        );
        Ok(())
    }
}

fn registered_executable() -> Result<PathBuf> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let key = wide("Software\\M4B-Editor");
    let name = wide("Executable");
    let mut buffer = vec![0_u16; 32768];
    let mut bytes = (buffer.len() * 2) as u32;
    // HKCU, REG_SZ, 64-bit view as authored in the MSI.
    let result = unsafe {
        RegGetValueW(
            -2147483647_isize as Handle,
            key.as_ptr(),
            name.as_ptr(),
            0x0001_0002,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    ensure!(
        result == 0 && bytes >= 2,
        "Integrated updates require the installed MSI edition. Update portable copies manually."
    );
    let end = buffer
        .iter()
        .position(|&word| word == 0)
        .context("Invalid installed editor path")?;
    Ok(OsString::from_wide(&buffer[..end]).into())
}

pub fn ensure_installed(app: &Path) -> Result<()> {
    ensure!(
        dunce::canonicalize(registered_executable()?)? == dunce::canonicalize(app)?,
        "Integrated updates require the installed MSI edition. Update portable copies manually."
    );
    Ok(())
}

const HELPER_DIRECTORY_PREFIX: &str = "m4b-update-helper-";

fn update_lock() -> std::io::Result<File> {
    let directory = crate::state_directory();
    fs::create_dir_all(&directory)?;
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("update.lock"))
}

pub fn in_progress() -> bool {
    update_lock()
        .is_ok_and(|lock| matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
}

pub fn cleanup_finished() {
    // Deleting an executing PE can fail until the completion window closes.
    std::thread::spawn(|| {
        for _ in 0..15 {
            let Ok(root) = dunce::canonicalize(std::env::temp_dir()) else {
                return;
            };
            let Ok(entries) = fs::read_dir(&root) else {
                return;
            };
            let mut pending = false;
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with(HELPER_DIRECTORY_PREFIX))
                {
                    let directory = entry.path();
                    if directory.join("completed").is_file()
                        && dunce::canonicalize(&directory)
                            .is_ok_and(|resolved| resolved == directory)
                    {
                        match fs::remove_file(directory.join("updater.exe")) {
                            Ok(()) => {}
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(_) => {
                                pending = true;
                                continue;
                            }
                        }
                        let _ = fs::remove_file(directory.join("completed"));
                        let _ = fs::remove_file(directory.join("ready"));
                        let _ = fs::remove_dir(directory);
                    }
                }
            }
            if !pending {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

pub fn start(
    msi: &Path,
    envelope: &[u8],
    channel: Channel,
    french: bool,
    project: Option<&Path>,
) -> Result<()> {
    let executable = std::env::current_exe()?;
    ensure_installed(&executable)?;
    let directory = tempfile::Builder::new()
        .prefix(HELPER_DIRECTORY_PREFIX)
        .tempdir()?;
    let helper = directory.path().join("updater.exe");
    fs::copy(&executable, &helper)?;
    fs::copy(msi, directory.path().join("update.msi"))?;
    fs::write(directory.path().join("manifest.json"), envelope)?;
    let mut handoff = Command::new(&helper);
    handoff
        .arg("--windows-update-helper")
        .arg(std::process::id().to_string())
        .arg(if channel == Channel::Stable {
            "stable"
        } else {
            "prerelease"
        })
        .arg(if french { "fr" } else { "en" })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    handoff.args(project);
    let mut child = handoff.spawn().context("Start graphical update helper")?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if directory.path().join("ready").is_file() {
            let _ = directory.keep();
            return Ok(());
        }
        if child.try_wait()?.is_some() {
            bail!("The graphical update helper exited before it was ready");
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("The graphical update helper did not become ready");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Waiting,
    Verifying,
    Installing,
    Finished(bool),
}

fn installer_code(code: Option<i32>) -> Result<bool> {
    match code {
        Some(0) => Ok(false),
        Some(3010 | 1641) => Ok(true),
        _ => bail!(
            "Windows Installer returned {code:?}. Check available disk space and retry the update."
        ),
    }
}

fn system_directory() -> Result<PathBuf> {
    let mut buffer = vec![0_u16; 32768];
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    ensure!(
        length > 0 && length < buffer.len(),
        "Could not locate Windows Installer"
    );
    Ok(OsString::from_wide(&buffer[..length]).into())
}

fn installer_command(system: &Path, msi: &Path) -> Command {
    let mut installer = Command::new(system.join("msiexec.exe"));
    installer
        .arg("/i")
        .arg(msi)
        .args(["/qn", "/norestart"])
        .creation_flags(NO_CONSOLE);
    installer
}

fn install(directory: &Path, channel: Channel, phase: impl Fn(Phase)) -> Result<bool> {
    phase(Phase::Verifying);
    let mut bytes = Vec::new();
    File::open(directory.join("manifest.json"))?
        .take(16_385)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 16_384,
        "Installer manifest exceeds the size limit"
    );
    let manifest = updater::verify(&bytes, channel)?.manifest;
    let msi = directory.join("update.msi");
    // Prevent any other process from writing or replacing this installer between
    // verification and the end of Windows Installer's read.
    let file = OpenOptions::new().read(true).share_mode(1).open(&msi)?;
    updater::verify_file(file.try_clone()?, &manifest)?;
    let system = system_directory()?;
    phase(Phase::Installing);
    let status = installer_command(&system, &msi)
        .status()
        .context("Start Windows Installer")?;
    drop(file);
    installer_code(status.code())
}

pub fn run(
    pid: &OsString,
    channel: &OsString,
    language: &OsString,
    project: Option<OsString>,
) -> eframe::Result<()> {
    let init = (|| -> Result<_> {
        let pid = pid.to_str().context("Invalid editor process ID")?.parse()?;
        let channel = match channel.to_str() {
            Some("stable") => Channel::Stable,
            Some("prerelease") => Channel::Prerelease,
            _ => bail!("Unknown update channel"),
        };
        let parent = Parent::acquire(pid)?;
        let app = parent.executable()?;
        ensure_installed(&app)?;
        let helper = dunce::canonicalize(std::env::current_exe()?)?;
        let directory = helper.parent().context("Missing update directory")?;
        let temp = dunce::canonicalize(std::env::temp_dir())?;
        ensure!(
            helper.file_name().is_some_and(|name| name == "updater.exe")
                && directory.parent() == Some(temp.as_path())
                && directory
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(HELPER_DIRECTORY_PREFIX)),
            "Invalid update helper location"
        );
        Ok((parent, channel, directory.to_owned()))
    })();
    let (parent, channel, directory) = match init {
        Ok(values) => values,
        Err(error) => {
            rfd::MessageDialog::new()
                .set_title("M4B Editor")
                .set_description(format!("{error:#}"))
                .show();
            return Ok(());
        }
    };
    let fr = language == "fr";
    let (tx, rx) = mpsc::channel();
    let mut thread = Some(move |ctx: egui::Context| {
        std::thread::spawn(move || {
            let phase = |phase| {
                let _ = tx.send(Ok(phase));
                ctx.request_repaint();
            };
            let result = (|| -> Result<bool> {
                let lock = update_lock()?;
                lock.try_lock()
                    .context("Another update is already running")?;
                File::create(directory.join("ready"))?;
                updater::windows_handoff(
                    || parent.wait(),
                    || {
                        let result = install(&directory, channel, phase);
                        let _ = fs::remove_file(directory.join("update.msi"));
                        let _ = fs::remove_file(directory.join("manifest.json"));
                        let _ = File::create(directory.join("completed"));
                        result
                    },
                    || {
                        lock.unlock()?;
                        Command::new(registered_executable()?)
                            .args(project)
                            .spawn()
                            .context("Update installed. Open M4B Editor from the Start menu.")?;
                        Ok(())
                    },
                )
            })();
            if let Ok(restart) = result {
                phase(Phase::Finished(restart));
            }
            if let Err(error) = result {
                let _ = tx.send(Err(format!("{error:#}")));
                ctx.request_repaint();
            }
        });
    });
    eframe::run_native(
        "M4B Editor",
        eframe::NativeOptions {
            viewport: crate::desktop_viewport()
                .with_inner_size([410., 245.])
                .with_resizable(false),
            ..Default::default()
        },
        Box::new(move |cc| {
            thread.take().unwrap()(cc.egui_ctx.clone());
            Ok(Box::new(Window {
                rx,
                phase: Phase::Waiting,
                error: None,
                fr,
                close_at: None,
            }))
        }),
    )
}

struct Window {
    rx: mpsc::Receiver<Result<Phase, String>>,
    phase: Phase,
    error: Option<String>,
    close_at: Option<Instant>,
    fr: bool,
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Ok(phase) => {
                    self.phase = phase;
                    if matches!(phase, Phase::Finished(false)) {
                        self.close_at = Some(Instant::now() + Duration::from_secs(3));
                    }
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(close_at) = self.close_at {
            if Instant::now() >= close_at {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(close_at.saturating_duration_since(Instant::now()));
            }
        }
        let done = self.error.is_some() || matches!(self.phase, Phase::Finished(_));
        if !done && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let tr = |key| crate::catalog::text(self.fr, key);
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                crate::update_icon(ui, 1.);
                if let Some(error) = &self.error {
                    ui.heading(tr("Update failed"));
                    ui.label(error);
                } else {
                    ui.heading(tr(match self.phase {
                        Phase::Waiting => "Waiting for the editor to close",
                        Phase::Verifying => "Verifying update",
                        Phase::Installing => "Installing update",
                        Phase::Finished(false) => "Update complete",
                        Phase::Finished(true) => "Update complete. Restart Windows to finish.",
                    }));
                    if !done {
                        ui.spinner();
                    }
                }
                if done && ui.button(tr("Close")).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_wait_holds_a_live_process_handle_and_silent_arguments() {
        use super::*;
        let instance = std::env::current_exe().unwrap();
        let process = Parent::acquire(std::process::id()).unwrap();
        assert_eq!(
            dunce::canonicalize(process.executable().unwrap()).unwrap(),
            dunce::canonicalize(instance).unwrap()
        );
        assert_eq!(
            unsafe { WaitForSingleObject(process.0.as_raw_handle(), 0) },
            258
        ); // WAIT_TIMEOUT
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "windows_update::tests::wait_fixture",
                "--ignored",
            ])
            .creation_flags(NO_CONSOLE)
            .spawn()
            .unwrap();
        let handle = Parent::acquire(child.id()).unwrap();
        handle.wait().unwrap();
        assert!(child.wait().unwrap().success());
        let msi = Path::new(r"C:\Test Files\update.msi");
        let command = installer_command(Path::new(r"C:\Windows"), msi);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("/i"),
                msi.as_os_str(),
                std::ffi::OsStr::new("/qn"),
                std::ffi::OsStr::new("/norestart")
            ]
        );
    }

    #[test]
    #[ignore = "child process for the native handoff test"]
    fn wait_fixture() {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }

    #[test]
    fn only_success_codes_allow_relaunch() {
        assert!(!super::installer_code(Some(0)).unwrap());
        assert!(super::installer_code(Some(3010)).unwrap());
        assert!(super::installer_code(Some(1641)).unwrap());
        assert!(super::installer_code(Some(1603)).is_err());
        assert!(super::installer_code(None).is_err());
    }
}
