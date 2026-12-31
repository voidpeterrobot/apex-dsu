//! Launches the sibling Windows service without inheriting a console.
//! The child has no parent-death hook, so the panel can exit immediately.
#![cfg(windows)]
#![forbid(unsafe_code)]

use apex_control::{Mode, Source};
use std::{
    env,
    fs::{self, File},
    io,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub fn log_path(port: u16) -> io::Result<PathBuf> {
    let root =
        env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("missing LOCALAPPDATA"))?;
    Ok(PathBuf::from(root)
        .join("ApexDSU")
        .join(format!("service-{port}.log")))
}

pub fn launch(port: u16, mode: Mode) -> io::Result<Child> {
    if apex_control::mode(port)?.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Apex DSU is already running",
        ));
    }
    let app = env::current_exe()?.with_file_name("apex-dsud.exe");
    if !app.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "keep apex-dsud.exe beside this executable",
        ));
    }
    let log = log_path(port)?;
    fs::create_dir_all(log.parent().unwrap())?;
    let mut cmd = Command::new(app);
    cmd.arg(match mode.source {
        Source::Simulation => "--simulate",
        Source::Live => "--live",
        Source::Replay => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "use apex-dsud --replay FILE",
            ));
        }
    });
    if mode.full_pad {
        cmd.arg("--full-pad");
    }
    cmd.arg("--port")
        .arg(port.to_string())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(log)?)
        .spawn()
}
