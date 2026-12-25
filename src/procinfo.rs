//! Process introspection: the shell's live cwd, used for tab titles and for
//! spawning new tabs in the same directory. No shell configuration required.

use std::path::PathBuf;

/// Identifies the process behind a pane. A pid on its own is not enough on
/// Windows: a WSL tab's processes live in the distro's pid namespace, which
/// overlaps both Windows' own and every other distro's, so those panes are
/// named by their sidecar session instead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pid {
    /// A pid of the host OS.
    Local(u32),
    /// A WSL sidecar session.
    #[cfg(windows)]
    Wsl(u64),
}

impl Pid {
    /// The host-OS pid, for the unix lookups that take one. Windows matches
    /// on the variant instead: each one has its own cache to ask.
    #[cfg(unix)]
    fn local(self) -> Option<u32> {
        let Pid::Local(pid) = self;
        Some(pid)
    }
}

#[cfg(target_os = "macos")]
#[allow(non_camel_case_types)]
mod sys {
    use std::os::raw::{c_char, c_int, c_void};

    pub const PROC_PIDVNODEPATHINFO: c_int = 9;
    pub const MAXPATHLEN: usize = 1024;

    // Layouts mirror sys/proc_info.h.
    #[repr(C)]
    pub struct vinfo_stat {
        pub vst_dev: u32,
        pub vst_mode: u16,
        pub vst_nlink: u16,
        pub vst_ino: u64,
        pub vst_uid: u32,
        pub vst_gid: u32,
        pub vst_atime: i64,
        pub vst_atimensec: i64,
        pub vst_mtime: i64,
        pub vst_mtimensec: i64,
        pub vst_ctime: i64,
        pub vst_ctimensec: i64,
        pub vst_birthtime: i64,
        pub vst_birthtimensec: i64,
        pub vst_size: i64,
        pub vst_blocks: i64,
        pub vst_blksize: i32,
        pub vst_flags: u32,
        pub vst_gen: u32,
        pub vst_rdev: u32,
        pub vst_qspare: [i64; 2],
    }

    #[repr(C)]
    pub struct vnode_info {
        pub vi_stat: vinfo_stat,
        pub vi_type: c_int,
        pub vi_pad: c_int,
        pub vi_fsid: [i32; 2],
    }

    #[repr(C)]
    pub struct vnode_info_path {
        pub vip_vi: vnode_info,
        pub vip_path: [c_char; MAXPATHLEN],
    }

    #[repr(C)]
    pub struct proc_vnodepathinfo {
        pub pvi_cdir: vnode_info_path,
        pub pvi_rdir: vnode_info_path,
    }

    unsafe extern "C" {
        pub fn proc_pidinfo(
            pid: c_int,
            flavor: c_int,
            arg: u64,
            buffer: *mut c_void,
            buffersize: c_int,
        ) -> c_int;
    }
}

/// PID of the foreground process group on the PTY (the shell when idle, the
/// running command otherwise). This sidesteps the root-owned `login` wrapper
/// macOS puts between us and the shell. On Windows the equivalent lookup
/// happens inside WSL via the sidecar (see `wsl.rs`).
#[cfg(unix)]
pub fn foreground_pid(master: &std::fs::File) -> Option<u32> {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn tcgetpgrp(fd: std::os::raw::c_int) -> std::os::raw::c_int;
    }
    let pgid = unsafe { tcgetpgrp(master.as_raw_fd()) };
    (pgid > 0).then_some(pgid as u32)
}

/// What a process has to do with another one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kin {
    /// It has ended.
    Gone,
    /// It was started by the other one, or by one that was, and so on: so many steps below.
    /// 0: it is the same.
    Below(u32),
    Elsewhere,
    /// It is one in a distribution of WSL, which only tells about the one in the foreground.
    #[cfg(windows)]
    Unknown,
}

/// What the process with that pid has to do with `other`.
pub fn kin(pid: u32, other: Pid) -> Kin {
    let other = match other {
        Pid::Local(other) => other,
        #[cfg(windows)]
        Pid::Wsl(_) => return Kin::Unknown,
    };
    let mut at = pid;
    for steps in 0..32 {
        let parent = parent_of(at);
        if parent.is_none() && steps == 0 {
            return Kin::Gone;
        }
        if at == other {
            return Kin::Below(steps);
        }
        let Some(parent) = parent else { break };
        at = parent;
    }
    Kin::Elsewhere
}

/// None if there is no such process.
#[cfg(target_os = "macos")]
fn parent_of(pid: u32) -> Option<u32> {
    // struct proc_bsdshortinfo: the pid, the one of the parent, and more.
    const PROC_PIDT_SHORTBSDINFO: std::os::raw::c_int = 13;
    let mut info = [0u32; 16];
    let size = size_of_val(&info) as i32;
    let start = info.as_mut_ptr().cast();
    let got = unsafe { sys::proc_pidinfo(pid as i32, PROC_PIDT_SHORTBSDINFO, 0, start, size) };
    (got == size && info[0] == pid).then_some(info[1])
}

#[cfg(all(unix, not(target_os = "macos")))]
fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Its name can have anything in it. Then there is how it is, and the parent.
    let mut rest = stat.rsplit_once(')')?.1.split_ascii_whitespace();
    // One that has ended is a zombie until the parent takes notice.
    rest.next().filter(|how| *how != "Z")?;
    rest.next()?.parse().ok()
}

#[cfg(windows)]
fn parent_of(pid: u32) -> Option<u32> {
    crate::winproc::parent_of(pid)
}

/// Current working directory of the given process.
#[cfg(target_os = "macos")]
pub fn cwd_of(pid: Pid) -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::mem::MaybeUninit;

    let pid = pid.local()?;

    let mut info = MaybeUninit::<sys::proc_vnodepathinfo>::uninit();
    let size = std::mem::size_of::<sys::proc_vnodepathinfo>() as i32;
    let ret = unsafe {
        sys::proc_pidinfo(
            pid as i32,
            sys::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if ret < size {
        return None;
    }
    let info = unsafe { info.assume_init() };
    let path = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr()) };
    let path = path.to_string_lossy();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path.into_owned()))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn cwd_of(pid: Pid) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{}/cwd", pid.local()?)).ok()
}

/// Windows: pids belong to whichever backend hosts the shells, and both
/// serve their answers from a poller cache (see `wsl.rs` and `winproc.rs`).
#[cfg(windows)]
pub fn cwd_of(pid: Pid) -> Option<PathBuf> {
    match pid {
        Pid::Local(pid) => crate::winproc::proc_of(pid)?.cwd,
        Pid::Wsl(session) => crate::wsl::proc_of(session)?.cwd,
    }
}

/// Executable name (basename) of the given process.
#[cfg(target_os = "macos")]
pub fn name_of(pid: Pid) -> Option<String> {
    let pid = pid.local()?;
    unsafe extern "C" {
        fn proc_pidpath(
            pid: std::os::raw::c_int,
            buffer: *mut std::os::raw::c_void,
            buffersize: u32,
        ) -> std::os::raw::c_int;
    }
    let mut buf = [0u8; 4096];
    let ret = unsafe { proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if ret <= 0 {
        return None;
    }
    let path = String::from_utf8_lossy(&buf[..ret as usize]).into_owned();
    PathBuf::from(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn name_of(pid: Pid) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{}/comm", pid.local()?))
        .ok()
        .map(|s| s.trim().to_string())
}

#[cfg(windows)]
pub fn name_of(pid: Pid) -> Option<String> {
    let name = match pid {
        // A native record carries the full image path.
        Pid::Local(pid) => crate::winproc::proc_of(pid)?.name,
        Pid::Wsl(session) => crate::wsl::proc_of(session)?.name,
    };
    let name = basename(&name);
    (!name.is_empty()).then(|| name.to_string())
}

/// argv of the given process, for seeing through interpreters (node/bun/...).
#[cfg(target_os = "macos")]
pub fn argv_of(pid: Pid) -> Option<Vec<String>> {
    let pid = pid.local()?;
    unsafe extern "C" {
        fn sysctl(
            name: *mut std::os::raw::c_int,
            namelen: u32,
            oldp: *mut std::os::raw::c_void,
            oldlenp: *mut usize,
            newp: *mut std::os::raw::c_void,
            newlen: usize,
        ) -> std::os::raw::c_int;
    }
    const CTL_KERN: i32 = 1;
    const KERN_PROCARGS2: i32 = 49;
    let mut mib = [CTL_KERN, KERN_PROCARGS2, pid as i32];
    let mut size: usize = 0;
    let ret = unsafe {
        sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0)
    };
    if ret != 0 || size < 8 {
        return None;
    }
    let mut buf = vec![0u8; size];
    let ret = unsafe {
        sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0)
    };
    if ret != 0 {
        return None;
    }
    buf.truncate(size);

    // Layout: i32 argc, exec_path\0, padding \0s, then argc NUL-terminated args.
    let argc = i32::from_ne_bytes(buf.get(0..4)?.try_into().ok()?) as usize;
    let rest = &buf[4..];
    let exec_end = rest.iter().position(|&b| b == 0)?;
    let mut pos = exec_end;
    while pos < rest.len() && rest[pos] == 0 {
        pos += 1;
    }
    let mut args = Vec::with_capacity(argc.min(32));
    for _ in 0..argc.min(32) {
        let Some(end) = rest[pos..].iter().position(|&b| b == 0) else { break };
        args.push(String::from_utf8_lossy(&rest[pos..pos + end]).into_owned());
        pos += end + 1;
    }
    Some(args)
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn argv_of(pid: Pid) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{}/cmdline", pid.local()?)).ok()?;
    Some(
        raw.split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect(),
    )
}

#[cfg(windows)]
pub fn argv_of(pid: Pid) -> Option<Vec<String>> {
    let argv = match pid {
        Pid::Local(pid) => crate::winproc::proc_of(pid)?.argv,
        Pid::Wsl(session) => crate::wsl::proc_of(session)?.argv,
    };
    (!argv.is_empty()).then_some(argv)
}

/// Program name behind a path or an argv entry. On Windows the separator is
/// a backslash and the extension is noise, both in a tab title and when
/// matching agents (npm installs its CLIs as `claude.cmd` shims).
pub fn basename(s: &str) -> &str {
    let name = s.rsplit('/').next().unwrap_or(s);
    #[cfg(windows)]
    let name = strip_exe_suffix(name.rsplit('\\').next().unwrap_or(name));
    name
}

#[cfg(windows)]
fn strip_exe_suffix(name: &str) -> &str {
    for ext in [".exe", ".cmd", ".bat", ".com", ".ps1"] {
        let Some(stem) = name.len().checked_sub(ext.len()).filter(|&n| n > 0) else { continue };
        if name[stem..].eq_ignore_ascii_case(ext) {
            return &name[..stem];
        }
    }
    name
}

/// Shells that count as an "idle" foreground (not worth titling a tab after).
#[cfg(not(windows))]
pub const SHELLS: &[&str] = &["zsh", "bash", "fish", "sh", "dash", "nu", "pwsh", "login"];
/// Native Windows shells join the list; WSL tabs never report them.
#[cfg(windows)]
pub const SHELLS: &[&str] =
    &["zsh", "bash", "fish", "sh", "dash", "nu", "pwsh", "login", "powershell", "cmd"];

/// The script a shell was started to run (`bash deploy.sh`); None when it is
/// interactive or was handed its commands by a flag (`-c`).
fn shell_script<'a>(shell: &str, argv: &'a [String]) -> Option<&'a str> {
    // cmd's flags start with a slash, and what they run it wraps (WRAPPERS).
    if shell == "cmd" {
        return None;
    }
    let script = argv.get(1).filter(|arg| !arg.starts_with('-'))?;
    Some(basename(script)).filter(|name| !name.is_empty())
}

/// Whether a process is a shell at its prompt, as opposed to one running a
/// script or a command line it was handed. `bash -c vim` leaves vim in the
/// shell's process group, under a leader that would otherwise pass for a
/// shell waiting at its prompt, and that would hand the mouse back from vim.
pub fn is_idle_shell(name: &str, argv: &[String]) -> bool {
    SHELLS.contains(&name) && shell_script(name, argv).is_none() && !runs_command(name, argv)
}

/// Whether a POSIX-style shell was handed a command line: `-c`, alone or in
/// a cluster (`bash -lc ...`), or fish's and nu's long spellings. PowerShell
/// stays out of it: `-NoExit -Command` still ends at a prompt.
fn runs_command(shell: &str, argv: &[String]) -> bool {
    if matches!(shell, "pwsh" | "powershell" | "cmd" | "login") {
        return false;
    }
    argv.iter().skip(1).take_while(|arg| arg.starts_with('-')).any(|arg| {
        match arg.strip_prefix("--") {
            Some(long) => matches!(long.split('=').next(), Some("command" | "commands")),
            None => arg[1..].chars().all(|c| c.is_ascii_alphabetic()) && arg.contains('c'),
        }
    })
}

/// Whether the given process is a shell at its prompt. (The Windows pollers
/// make this call as they sample, see `TermSession::shell_seen`.)
#[cfg(unix)]
pub fn at_prompt(pid: Pid) -> bool {
    name_of(pid).is_some_and(|name| is_idle_shell(&name, &argv_of(pid).unwrap_or_default()))
}

/// Name of the program running in the foreground, for tab titles: None when
/// a bare shell is in the foreground. Sees through interpreter wrappers so
/// `node /path/to/claude` reports "claude", not "node".
pub fn foreground_program(pid: Pid) -> Option<String> {
    let name = name_of(pid)?;
    // The wrapper check comes first: cmd is both a shell and, on Windows, how
    // PowerShell runs a `.cmd` shim, and only its argv tells the two apart.
    if WRAPPERS.contains(&name.as_str()) {
        if let Some(program) = wrapped_program(pid) {
            return Some(program);
        }
    }
    if SHELLS.contains(&name.as_str()) {
        return shell_script(&name, &argv_of(pid)?).map(String::from);
    }
    Some(name)
}

/// Programs that only exist to launch another one; the real name is in argv.
#[cfg(not(windows))]
const WRAPPERS: &[&str] = &["node", "bun", "deno", "python", "python3", "ruby", "perl"];
/// Windows adds cmd, which is what runs npm's `.cmd` shims.
#[cfg(windows)]
const WRAPPERS: &[&str] = &["node", "bun", "deno", "python", "python3", "ruby", "perl", "cmd"];

/// The program a wrapper was asked to run: its first non-flag argument.
fn wrapped_program(pid: Pid) -> Option<String> {
    let argv = argv_of(pid)?;
    argv.iter()
        .skip(1)
        .take(3)
        .filter(|arg| !is_flag(pid, arg))
        .map(|arg| basename(arg))
        .find(|base| !base.is_empty())
        .map(String::from)
}

#[cfg(not(windows))]
fn is_flag(_pid: Pid, arg: &str) -> bool {
    arg.starts_with('-')
}

/// Windows tools also take `/c`-style flags — but not inside WSL, where a
/// leading slash is just the start of an absolute path.
#[cfg(windows)]
fn is_flag(pid: Pid, arg: &str) -> bool {
    arg.starts_with('-') || (matches!(pid, Pid::Local(_)) && arg.starts_with('/'))
}

/// If the process is (or is running) one of the given agent CLIs, return the
/// matched agent name. Sees through interpreter wrappers by scanning the
/// leading argv entries (e.g. `node /path/to/claude`).
pub fn agent_of(pid: Pid, agents: &[String]) -> Option<String> {
    if let Some(name) = name_of(pid) {
        if agents.iter().any(|a| a == &name) {
            return Some(name);
        }
    }
    let argv = argv_of(pid)?;
    for arg in argv.iter().take(4) {
        let base = basename(arg);
        if let Some(hit) = agents.iter().find(|a| a.as_str() == base) {
            return Some(hit.clone());
        }
    }
    None
}

/// The root of the Git repository a directory is in: the nearest one with a
/// `.git`, from the directory itself up.
pub fn git_root(pid: Pid, path: &std::path::Path) -> Option<PathBuf> {
    // A WSL cwd is a Linux path, invisible to the Windows host; the sidecar
    // walks for `.git` inside the distro and its answer is cached.
    #[cfg(windows)]
    if let Pid::Wsl(session) = pid {
        return crate::wsl::git_root(session);
    }
    #[cfg(not(windows))]
    let _ = pid;
    path.ancestors().find(|dir| dir.join(".git").exists()).map(PathBuf::from)
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn a_shell_running_a_script_or_command_is_not_idle() {
        let argv = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert!(super::is_idle_shell("bash", &argv(&["-bash"])));
        assert!(super::is_idle_shell("bash", &argv(&["/bin/bash", "-l"])));
        assert!(super::is_idle_shell("bash", &argv(&["bash", "--rcfile", "/tmp/rc"])));
        assert!(super::is_idle_shell("bash", &argv(&["bash", "-C"])));
        assert!(!super::is_idle_shell("sh", &argv(&["sh", "-c", "sleep 1"])));
        assert!(!super::is_idle_shell("bash", &argv(&["bash", "-lc", "vim"])));
        assert!(!super::is_idle_shell("fish", &argv(&["fish", "--command=vim"])));
        assert!(super::is_idle_shell("bash", &[]));
        assert!(!super::is_idle_shell("bash", &argv(&["bash", "./bin/deploy.sh", "-v"])));
        assert!(!super::is_idle_shell("make", &argv(&["make"])));
        let script = argv(&["bash", "./bin/deploy.sh", "-v"]);
        assert_eq!(super::shell_script("bash", &script), Some("deploy.sh"));
    }

    fn me() -> super::Pid {
        super::Pid::Local(std::process::id())
    }

    #[test]
    fn cwd_of_self_matches_current_dir() {
        let cwd = super::cwd_of(me()).expect("cwd lookup");
        assert_eq!(cwd, std::env::current_dir().unwrap());
    }

    #[test]
    fn name_and_argv_of_self() {
        let name = super::name_of(me()).expect("name lookup");
        assert!(!name.is_empty());
        let argv = super::argv_of(me()).expect("argv lookup");
        assert!(!argv.is_empty());
        // argv[0] should mention the test binary.
        assert!(argv[0].contains("yagura"), "argv[0] = {}", argv[0]);
    }

    #[test]
    fn agent_of_matches_by_name() {
        let name = super::name_of(me()).unwrap();
        let agents = vec![name.clone()];
        assert_eq!(super::agent_of(me(), &agents), Some(name));
        assert_eq!(super::agent_of(me(), &["nonexistent".into()]), None);
    }

    #[test]
    fn finds_the_root_of_a_repository() {
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(super::git_root(me(), &cwd.join("src")), Some(cwd));
        assert_eq!(super::git_root(me(), std::path::Path::new("/no/such/place")), None);
    }
}
