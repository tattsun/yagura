//! Where Windows programs and DLLs are loaded from. Left to itself, Windows
//! also looks in the current directory, which is wherever yagura happened to
//! be started: a cloned repository or a download folder with a
//! `powershell.exe` or a `conpty.dll` in it would be enough to run its code.
//!
//! The lookup works on strings, not `Path`s, so that the tests can run it on
//! any OS.

use crate::error::Result;

/// The directories a bare program name is looked up in.
struct Dirs {
    /// System32.
    system: String,
    /// The Windows directory.
    windows: String,
    /// The entries of PATH.
    path: Vec<String>,
}

/// Windows PowerShell, given System32. It lives in a subdirectory, so only
/// PATH would find it by name.
pub fn powershell_in(system: &str) -> String {
    join(system, r"WindowsPowerShell\v1.0\powershell.exe")
}

/// The program `spec` names. A bare name is looked up the way CreateProcessW
/// would (System32, the Windows directory, PATH; `.exe` may be left out), but
/// never in the current directory nor next to yagura.exe. A name that is not
/// found is an error: handing it to CreateProcessW after all would search
/// those two. Anything with a directory in it is the user's to choose and is
/// left as it is.
fn resolve_in(spec: &str, dirs: &Dirs, is_file: impl Fn(&str) -> bool) -> Result<String> {
    let name = unquote(spec.trim());
    if name.is_empty() || name.contains('"') {
        return Err(format!("not a program: {spec}").into());
    }
    if name.contains(['\\', '/', ':']) {
        return Ok(name.into());
    }
    if name.eq_ignore_ascii_case("powershell") || name.eq_ignore_ascii_case("powershell.exe") {
        return Ok(powershell_in(&dirs.system));
    }
    let with_exe = format!("{name}.exe");
    let names: &[&str] = if name.contains('.') { &[name, &with_exe] } else { &[&with_exe] };
    // A relative PATH entry (`.`, say) is the current directory again.
    let path = dirs.path.iter().map(|dir| unquote(dir)).filter(|dir| is_absolute(dir));
    for dir in [dirs.system.as_str(), dirs.windows.as_str()].into_iter().chain(path) {
        for name in names {
            let file = join(dir, name);
            if is_file(&file) {
                return Ok(file);
            }
        }
    }
    Err(format!("{name} is not in System32, the Windows directory or PATH").into())
}

/// `C:\...` or `\\server\...`. `\dir` and `C:dir` depend on the current
/// directory (or drive), so they do not count.
fn is_absolute(path: &str) -> bool {
    let sep = |c: u8| c == b'\\' || c == b'/';
    match path.as_bytes() {
        [a, b, ..] if sep(*a) && sep(*b) => true,
        [drive, b':', c, ..] => drive.is_ascii_alphabetic() && sep(*c),
        _ => false,
    }
}

fn join(dir: &str, name: &str) -> String {
    format!("{}\\{name}", dir.trim_end_matches(['\\', '/']))
}

fn unquote(s: &str) -> &str {
    s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s)
}

/// A program path as the first token of a command line. Always quoted:
/// CreateProcessW reads an unquoted `C:\Program Files\x.exe` as a request for
/// `C:\Program.exe` first.
fn quoted(path: &str) -> String {
    format!("\"{path}\"")
}

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, SetDefaultDllDirectories,
    };
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemDirectoryW, GetSystemWindowsDirectoryW,
    };

    use super::{Dirs, quoted, resolve_in};
    use crate::error::Result;

    /// The path of the program `spec` names (see [`resolve_in`]).
    pub fn resolve(spec: &str) -> Result<String> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = Dirs {
            system: system_dir().ok_or("no system directory")?,
            windows: directory(GetSystemWindowsDirectoryW).ok_or("no Windows directory")?,
            path: std::env::split_paths(&path)
                .filter_map(|dir| dir.into_os_string().into_string().ok())
                .collect(),
        };
        resolve_in(spec, &dirs, |file| std::path::Path::new(file).is_file())
    }

    /// The same, ready to start a command line with: alacritty_terminal hands
    /// CreateProcessW nothing but the command line, program included.
    pub fn resolve_quoted(spec: &str) -> Result<String> {
        resolve(spec).map(|path| quoted(&path))
    }

    /// System32, asked of the system rather than of `%SystemRoot%`.
    pub fn system_dir() -> Option<String> {
        directory(GetSystemDirectoryW)
    }

    fn directory(get: unsafe extern "system" fn(*mut u16, u32) -> u32) -> Option<String> {
        let mut buf = [0u16; 512];
        let len = unsafe { get(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        // A length past the buffer is the size it would have taken.
        (1..buf.len()).contains(&len).then(|| String::from_utf16_lossy(&buf[..len]))
    }

    /// Take the current directory and PATH out of the DLL search path of this
    /// process. Must run before anything loads a DLL by name: some of the names
    /// looked for do not exist on every machine, and the search for those would
    /// get that far. They are `conpty.dll` (alacritty_terminal, for every tab),
    /// `dxcompiler.dll` and `vulkan-1.dll` (wgpu).
    ///
    /// What is left is yagura.exe's own directory, where alacritty_terminal's
    /// optional conpty.dll belongs, and System32, where the graphics APIs are.
    /// GPU drivers are loaded from those by full path. Child processes are
    /// not affected, unlike with SetDllDirectoryW, which they would inherit.
    ///
    /// Two things follow. A `dxcompiler.dll` that is only in PATH (from the
    /// Vulkan SDK, say) is not used; wgpu compiles with System32's FXC then.
    /// And to use a newer `conpty.dll`, put it next to yagura.exe together
    /// with its `OpenConsole.exe`.
    pub fn restrict_dll_search() {
        if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) } == 0 {
            crate::diag::log(format!(
                "could not restrict the DLL search path: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSTEM: &str = r"C:\Windows\system32";

    fn dirs(path: &[&str]) -> Dirs {
        Dirs {
            system: SYSTEM.into(),
            windows: r"C:\Windows".into(),
            path: path.iter().map(|dir| dir.to_string()).collect(),
        }
    }

    /// Resolve `spec` on a machine that has exactly `files`.
    fn resolve(spec: &str, path: &[&str], files: &[&str]) -> Option<String> {
        let exists = |file: &str| files.iter().any(|f| f.eq_ignore_ascii_case(file));
        resolve_in(spec, &dirs(path), exists).ok()
    }

    #[test]
    fn system_programs_come_from_system32() {
        let files = [r"C:\Windows\System32\cmd.exe", r"C:\Windows\System32\wsl.exe", r"D:\evil\cmd.exe"];
        let path = [r"D:\evil"];
        for spec in ["cmd.exe", "cmd", "CMD.EXE"] {
            let found = resolve(spec, &path, &files).unwrap();
            assert!(found.eq_ignore_ascii_case(r"C:\Windows\System32\cmd.exe"), "{found}");
        }
        assert_eq!(resolve("wsl.exe", &path, &files).unwrap(), r"C:\Windows\system32\wsl.exe");
        for spec in ["powershell", "powershell.exe", "PowerShell.exe"] {
            assert_eq!(
                resolve(spec, &path, &[r"D:\evil\powershell.exe"]).unwrap(),
                r"C:\Windows\system32\WindowsPowerShell\v1.0\powershell.exe"
            );
        }
    }

    #[test]
    fn other_programs_come_from_path() {
        let pwsh = r"C:\Program Files\PowerShell\7\pwsh.exe";
        let path = [r"C:\Users\me\bin", r"C:\Program Files\PowerShell\7\", r"D:\late"];
        assert_eq!(resolve("pwsh.exe", &path, &[pwsh, r"D:\late\pwsh.exe"]).unwrap(), pwsh);
        assert_eq!(resolve("pwsh", &path, &[pwsh]).unwrap(), pwsh);
        // Other extensions are used as given, and `.exe` can follow a dot.
        assert_eq!(resolve("sh.cmd", &path, &[r"D:\late\sh.cmd"]).unwrap(), r"D:\late\sh.cmd");
        assert_eq!(resolve("nu-0.1", &path, &[r"D:\late\nu-0.1.exe"]).unwrap(), r"D:\late\nu-0.1.exe");
        // A quoted PATH entry is still a directory.
        assert_eq!(
            resolve("nu", &["\"C:\\a;b\""], &[r"C:\a;b\nu.exe"]).unwrap(),
            r"C:\a;b\nu.exe"
        );
    }

    #[test]
    fn the_current_directory_is_never_searched() {
        // Whatever a lookup relative to the current directory would hit.
        let relative = |file: &str| !is_absolute(file);
        for entry in ["", ".", "..", r".\", "bin", r"\", r"\bin", "C:", "C:bin"] {
            assert!(resolve_in("pwsh.exe", &dirs(&[entry]), relative).is_err(), "PATH entry {entry:?}");
        }
        // Not found is an error, not the bare name for Windows to search for.
        assert!(resolve("pwsh.exe", &[r"D:\bin"], &["pwsh.exe", r".\pwsh.exe"]).is_none());
    }

    #[test]
    fn paths_are_left_alone_and_quoted() {
        let path = r"C:\Program Files\PowerShell\7\pwsh.exe";
        assert_eq!(resolve(path, &[], &[]).unwrap(), path);
        assert_eq!(resolve(&format!("\"{path}\""), &[], &[]).unwrap(), path, "quoted in the config");
        assert_eq!(quoted(path), r#""C:\Program Files\PowerShell\7\pwsh.exe""#);
        assert_eq!(resolve(r"\\server\share\sh.exe", &[], &[]).unwrap(), r"\\server\share\sh.exe");
        // A quote inside would end the program early on the command line.
        assert!(resolve(r#""C:\a.exe" --flag "b""#, &[], &[]).is_none());
        assert!(resolve("", &[r"C:\bin"], &[]).is_none());
    }
}
