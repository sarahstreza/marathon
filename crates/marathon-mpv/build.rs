//! Links libmpv.
//!
//! On Linux and macOS it is found with `pkg-config`: install the distro's
//! mpv development package (`mpv-devel` on Fedora, `libmpv-dev` on
//! Debian/Ubuntu) or `brew install mpv` on macOS.
//!
//! On Windows, set `MARATHON_MPV_DIR` to a directory holding the import
//! library: `mpv.lib` for the MSVC target, or `libmpv.dll.a` for the GNU
//! target. `scripts/windows/fetch-mpv.ps1` downloads a libmpv build and makes
//! `mpv.lib` from its DLL; the DLL (`libmpv-2.dll`) must then sit next to the
//! executable or on `PATH` at run time. Without the variable, Windows falls
//! back to `pkg-config` too, which covers MSYS2.
//!
//! The render API and the event fields this crate reads need client API
//! 2.0 (mpv 0.35) or newer; `mpv.pc` carries the client API version. The
//! Windows route cannot check it, so it relies on the fetch script's pinned
//! build.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=MARATHON_MPV_DIR");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    if windows && let Some(dir) = std::env::var_os("MARATHON_MPV_DIR") {
        link_from_dir(Path::new(&dir));
        return;
    }
    if let Err(err) = pkg_config::Config::new()
        .atleast_version("2.0")
        .probe("mpv")
    {
        // `cargo:warning` is the only way a build script can explain
        // itself; panicking would hide the hint behind a backtrace.
        println!("cargo:warning=libmpv (client API >= 2.0) not found via pkg-config: {err}");
        if windows {
            println!(
                "cargo:warning=set MARATHON_MPV_DIR to a directory with mpv.lib; scripts/windows/fetch-mpv.ps1 makes one"
            );
        } else {
            println!(
                "cargo:warning=install mpv's development package (mpv-devel, libmpv-dev, or `brew install mpv`)"
            );
        }
        std::process::exit(1);
    }
}

/// Links `mpv` from an import library in `dir` (Windows).
fn link_from_dir(dir: &Path) {
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc");
    let import_library = if msvc { "mpv.lib" } else { "libmpv.dll.a" };
    if !dir.join(import_library).is_file() {
        println!(
            "cargo:warning=MARATHON_MPV_DIR ({}) has no {import_library}; scripts/windows/fetch-mpv.ps1 makes one",
            dir.display()
        );
        std::process::exit(1);
    }
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=dylib=mpv");
}
