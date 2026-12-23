//! Per-user opt-in. Do not schedule validation unless Apple has actually
//! extended the lifetime of the login cookie in this WebView2 profile.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, WebviewWindow};

static PROBED: AtomicBool = AtomicBool::new(false);

pub fn pending(window: &WebviewWindow) -> Option<PathBuf> {
    let path = window.path().app_data_dir().ok()?.join("refresh.pending");
    let target = std::fs::read_to_string(&path).ok()?;
    (std::env::current_exe().ok()? == Path::new(target.trim())).then_some(path)
}

pub fn first_probe(window: &WebviewWindow) -> bool {
    !PROBED.load(Ordering::Relaxed)
        && pending(window).is_some()
        && !PROBED.swap(true, Ordering::SeqCst)
}

pub fn schedule(window: &WebviewWindow) -> std::io::Result<()> {
    let Some(path) = pending(window) else {
        return Ok(());
    };
    let root = std::env::var_os("SystemRoot")
        .ok_or_else(|| std::io::Error::other("SystemRoot missing"))?;
    let powershell = PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let result = Command::new(powershell)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("session-refresh.ps1"),
        ])
        .env("ICLOUD_NOTES_APP", std::env::current_exe()?)
        .status()?;
    if !result.success() {
        return Err(std::io::Error::other(
            "Windows did not register the refresh task",
        ));
    }
    std::fs::remove_file(path)
}
