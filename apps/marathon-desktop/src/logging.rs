//! Where the logs go.
//!
//! On Linux and macOS: stderr, as always. On Windows the release build is a
//! GUI-subsystem program, so double-clicking it opens no console window,
//! but a console is then not there to read the logs from either. So:
//!
//! 1. If stderr is already usable (it was redirected, or this is a debug
//!    build, which keeps the console subsystem), use it.
//! 2. Else, if the program was started from a terminal, attach to that
//!    terminal's console and use it, so `--help`, argument errors, and logs
//!    appear there as with any command-line program.
//! 3. Else (started from Explorer or a shortcut) write to
//!    `%LOCALAPPDATA%\marathon\marathon-desktop.log`, replacing the last
//!    run's file. If that cannot be opened either, the logs are lost.
//!
//! Filtering is controlled with `RUST_LOG` (default `info`).

use std::fs::File;
use std::path::PathBuf;
use std::sync::Mutex;

use tracing_subscriber::EnvFilter;

/// Starts logging. Call once, first thing in `main`.
pub fn init() {
    let builder = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()));
    match platform::log_file() {
        Some(file) => builder
            .with_writer(Mutex::new(file))
            .with_ansi(false)
            .init(),
        None => builder.init(),
    }
}

/// The log file under the user's local data directory.
// Used on Windows only, but tested everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
fn log_path(data_local_dir: Option<PathBuf>) -> Option<PathBuf> {
    Some(
        data_local_dir?
            .join("marathon")
            .join("marathon-desktop.log"),
    )
}

/// Creates (or truncates) the log file and its directory.
#[cfg_attr(not(windows), allow(dead_code))]
fn open_log_file(path: &std::path::Path) -> std::io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    File::create(path)
}

#[cfg(not(windows))]
mod platform {
    use std::fs::File;

    /// Always stderr.
    pub fn log_file() -> Option<File> {
        None
    }
}

#[cfg(windows)]
mod platform {
    use std::fs::{File, OpenOptions};
    use std::os::windows::io::IntoRawHandle;

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        SetStdHandle,
    };

    /// The log file to write to, or `None` to log to stderr (which is made
    /// usable first if possible).
    pub fn log_file() -> Option<File> {
        if stderr_usable() || attach_parent_console() {
            return None;
        }
        let path = super::log_path(dirs::data_local_dir())?;
        super::open_log_file(&path).ok()
    }

    fn stderr_usable() -> bool {
        // SAFETY: `GetStdHandle` only reads the process's standard handle.
        let handle = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        !handle.is_null() && handle != INVALID_HANDLE_VALUE
    }

    /// Attaches to the console of the process that started this one, and
    /// points the standard output and error handles at it. Fails when there
    /// is no such console (started from Explorer).
    fn attach_parent_console() -> bool {
        // SAFETY: no pointers are passed; failure is reported by the return
        // value.
        if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } == 0 {
            return false;
        }
        let Ok(conout) = OpenOptions::new().write(true).open("CONOUT$") else {
            return false;
        };
        // The console owns this handle for the rest of the process's life,
        // so it is deliberately never closed: `into_raw_handle` leaks it.
        let handle = conout.into_raw_handle();
        // SAFETY: `handle` is a valid, open handle that is never closed.
        unsafe {
            SetStdHandle(STD_OUTPUT_HANDLE, handle) != 0
                && SetStdHandle(STD_ERROR_HANDLE, handle) != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_lives_under_the_local_data_directory() {
        let path = log_path(Some(PathBuf::from("data"))).unwrap();
        assert_eq!(
            path,
            PathBuf::from("data")
                .join("marathon")
                .join("marathon-desktop.log")
        );
    }

    #[test]
    fn there_is_no_log_without_a_data_directory() {
        assert_eq!(log_path(None), None);
    }

    #[test]
    fn opening_the_log_makes_its_directory_and_replaces_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = log_path(Some(dir.path().to_owned())).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "old run").unwrap();
        open_log_file(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");

        let fresh = dir.path().join("a").join("b").join("x.log");
        open_log_file(&fresh).unwrap();
        assert!(fresh.is_file());
    }
}
