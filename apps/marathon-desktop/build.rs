//! On Windows, embeds the app icon and version information in the
//! executable, so Explorer, the taskbar, and the file's Properties dialog
//! show Marathon's icon and name. Needs `rc.exe` (Visual Studio's C++ build
//! tools or the Windows SDK). Does nothing elsewhere.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../packaging/windows/marathon.ico");
    #[cfg(windows)]
    embed_resources();
}

#[cfg(windows)]
fn embed_resources() {
    let mut resources = winresource::WindowsResource::new();
    resources
        .set_icon("../../packaging/windows/marathon.ico")
        .set("ProductName", "Marathon")
        .set("FileDescription", "Marathon desktop player");
    if let Err(err) = resources.compile() {
        // `cargo:warning` is the only way a build script can explain
        // itself; panicking would hide the hint behind a backtrace.
        println!("cargo:warning=cannot embed the Windows icon and version info: {err}");
        std::process::exit(1);
    }
}
