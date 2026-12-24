//! Windows resources for yagura.exe: the app icon (Explorer, shortcuts, and the
//! window itself via `Icon::from_resource`) and version info (file properties,
//! Task Manager, the installer's version).

#[path = "windows/resource.rs"]
mod resource;

use std::env;
use std::fs;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=windows/resource.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // Only Microsoft's linker, and lld in its place, take a .res file.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let part = |p: &str| env::var(format!("CARGO_PKG_VERSION_{p}")).unwrap().parse().unwrap();
    let ico = fs::read("assets/icon.ico").unwrap();
    let res = resource::res(
        &ico,
        &resource::Version {
            number: [part("MAJOR"), part("MINOR"), part("PATCH"), 0],
            strings: &[
                ("CompanyName", "tattsun"),
                ("FileDescription", "yagura"),
                ("FileVersion", &version),
                ("InternalName", "yagura"),
                ("OriginalFilename", "yagura.exe"),
                ("ProductName", "yagura"),
                ("ProductVersion", &version),
            ],
        },
    )
    .unwrap();
    let path = Path::new(&env::var("OUT_DIR").unwrap()).join("yagura.res");
    fs::write(&path, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", path.display());
}
