//! Process introspection for native Windows shells (the non-WSL half of the
//! Windows build). ConPTY has no foreground process group, and Windows
//! exposes another process's cwd and command line nowhere but its PEB, so a
//! background poller walks each shell's children and reads their PEB every
//! 300ms into a cache that `procinfo` reads synchronously — the same shape as
//! the WSL sidecar in `wsl.rs`, and equally invisible to the rest of the app.

use std::path::PathBuf;

/// What the poller records about one foreground process.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcRecord {
    /// Full image path; callers take the basename.
    pub name: String,
    pub cwd: Option<PathBuf>,
    pub argv: Vec<String>,
}

/// The shell's running job: its newest direct child, which is what a unix
/// shell would put in the pty's foreground process group. Descending deeper
/// would follow the job's own helpers (`rg`, `git`, ...) and make tab titles
/// and agent detection flicker while an agent shells out. `created` gives a
/// process's start time, or None if it is already gone; a "child" older than
/// the shell is a recycled pid pointing at a dead parent.
fn foreground_of(procs: &[(u32, u32)], shell: u32, created: impl Fn(u32) -> Option<u64>) -> u32 {
    let shell_started = created(shell);
    let mut best: Option<(u64, u32)> = None;
    for &(pid, ppid) in procs {
        if ppid != shell || pid == shell {
            continue;
        }
        let Some(started) = created(pid) else { continue };
        if shell_started.is_some_and(|s| started < s) {
            continue;
        }
        if best.is_none_or(|b| (started, pid) > b) {
            best = Some((started, pid));
        }
    }
    best.map_or(shell, |(_, pid)| pid)
}

/// Split a command line the way CommandLineToArgvW does: whitespace separates
/// arguments, double quotes group them, and a backslash is only an escape
/// when it precedes a quote.
fn split_command_line(cmd: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    // An argument is in progress; tracked separately so `""` yields an empty
    // argument rather than nothing.
    let mut open = false;
    let mut quoted = false;
    let mut backslashes = 0usize;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            backslashes += 1;
            continue;
        }
        // Backslashes are literal except in pairs before a quote, and an odd
        // one out escapes that quote.
        let escaped_quote = c == '"' && backslashes % 2 == 1;
        let literal = if c == '"' { backslashes / 2 } else { backslashes };
        cur.extend(std::iter::repeat_n('\\', literal));
        backslashes = 0;
        match c {
            '"' => {
                open = true;
                if escaped_quote {
                    cur.push('"');
                } else if quoted && chars.peek() == Some(&'"') {
                    // A doubled quote inside quotes is a literal quote.
                    chars.next();
                    cur.push('"');
                } else {
                    quoted = !quoted;
                }
            }
            ' ' | '\t' if !quoted => {
                if open {
                    args.push(std::mem::take(&mut cur));
                    open = false;
                }
            }
            _ => {
                cur.push(c);
                open = true;
            }
        }
    }
    cur.extend(std::iter::repeat_n('\\', backslashes));
    if open || !cur.is_empty() {
        args.push(cur);
    }
    args
}

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ, QueryFullProcessImageNameW,
    };

    use super::{ProcRecord, foreground_of, split_command_line};

    // Offsets into the undocumented process block: PEB.ProcessParameters, and
    // within RTL_USER_PROCESS_PARAMETERS the CurrentDirectory.DosPath and
    // CommandLine strings.
    #[cfg(target_pointer_width = "64")]
    const PEB_PARAMS: usize = 0x20;
    #[cfg(target_pointer_width = "32")]
    const PEB_PARAMS: usize = 0x10;
    #[cfg(target_pointer_width = "64")]
    const PARAMS_CWD: usize = 0x38;
    #[cfg(target_pointer_width = "32")]
    const PARAMS_CWD: usize = 0x24;
    #[cfg(target_pointer_width = "64")]
    const PARAMS_CMDLINE: usize = 0x70;
    #[cfg(target_pointer_width = "32")]
    const PARAMS_CMDLINE: usize = 0x40;

    /// Mirrors ntdll's PROCESS_BASIC_INFORMATION; only the PEB address is used.
    #[repr(C)]
    struct BasicInformation {
        exit_status: i32,
        peb_base_address: usize,
        affinity_mask: usize,
        base_priority: i32,
        unique_process_id: usize,
        inherited_from_unique_process_id: usize,
    }

    /// What the last poll found under a shell.
    struct Shell {
        /// The foreground pid: the shell's own when it is idle.
        foreground: u32,
        /// When the last poll that found the shell idle began, i.e. a moment
        /// no later than the one it was seen at.
        idle_at: Option<Instant>,
    }

    #[derive(Default)]
    struct State {
        /// Shell pid -> what is going on under it.
        shells: HashMap<u32, Shell>,
        /// Foreground pid -> what it is.
        procs: HashMap<u32, ProcRecord>,
        /// Every pid -> that of its parent.
        parents: HashMap<u32, u32>,
    }

    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    static POLLER: OnceLock<()> = OnceLock::new();

    fn state() -> &'static Mutex<State> {
        STATE.get_or_init(|| Mutex::new(State::default()))
    }

    /// Register a spawned shell and start the poller on first use. A pid of 0
    /// means ConPTY never reported one; such a tab simply has no process info
    /// rather than inheriting the children of the system idle process.
    pub fn register_shell(pid: u32) {
        if pid == 0 {
            return;
        }
        let shell = Shell { foreground: pid, idle_at: None };
        state().lock().unwrap().shells.insert(pid, shell);
        POLLER.get_or_init(|| {
            std::thread::spawn(poller);
        });
    }

    pub fn unregister_shell(pid: u32) {
        state().lock().unwrap().shells.remove(&pid);
    }

    /// Foreground pid under the given shell, from the last poll. Falls back to
    /// the shell itself, which is also what an idle shell reports.
    pub fn foreground_pid(shell: u32) -> u32 {
        state().lock().unwrap().shells.get(&shell).map_or(shell, |s| s.foreground)
    }

    /// When the given shell was last known to have nothing running under it.
    pub fn shell_seen(shell: u32) -> Option<Instant> {
        state().lock().unwrap().shells.get(&shell).and_then(|s| s.idle_at)
    }

    pub fn proc_of(pid: u32) -> Option<ProcRecord> {
        state().lock().unwrap().procs.get(&pid).cloned()
    }

    /// None if there is no such process, or not yet.
    pub fn parent_of(pid: u32) -> Option<u32> {
        state().lock().unwrap().parents.get(&pid).copied()
    }

    fn poller() {
        loop {
            let shells: Vec<u32> = state().lock().unwrap().shells.keys().copied().collect();
            if shells.is_empty() {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            let asked = Instant::now();
            let snapshot = snapshot();
            let mut fg = HashMap::new();
            let mut procs: HashMap<u32, ProcRecord> = HashMap::new();
            for shell in shells {
                let pid = foreground_of(&snapshot, shell, created_at);
                fg.insert(shell, pid);
                procs.entry(pid).or_insert_with(|| record(pid));
            }
            {
                let mut st = state().lock().unwrap();
                for (shell, pid) in fg {
                    if let Some(slot) = st.shells.get_mut(&shell) {
                        slot.foreground = pid;
                        if pid == shell {
                            slot.idle_at = Some(asked);
                        }
                    }
                }
                st.procs = procs;
                st.parents = snapshot.into_iter().collect();
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// Owned process/snapshot handle.
    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Handle> {
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then_some(Handle(handle))
    }

    /// Every live process as (pid, parent pid).
    pub(super) fn snapshot() -> Vec<(u32, u32)> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let snap = Handle(snap);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut out = Vec::new();
        let mut more = unsafe { Process32FirstW(snap.0, &mut entry) };
        while more != 0 {
            out.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = unsafe { Process32NextW(snap.0, &mut entry) };
        }
        out
    }

    /// Process creation time as a FILETIME tick count; None if it is gone.
    pub(super) fn created_at(pid: u32) -> Option<u64> {
        let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut created: FILETIME = unsafe { std::mem::zeroed() };
        let mut ignored: [FILETIME; 3] = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            GetProcessTimes(
                handle.0,
                &mut created,
                &mut ignored[0],
                &mut ignored[1],
                &mut ignored[2],
            )
        };
        if ok == 0 {
            return None;
        }
        Some((created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64)
    }

    pub(super) fn record(pid: u32) -> ProcRecord {
        let Some(handle) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ) else {
            return ProcRecord::default();
        };
        let name = image_path(&handle).unwrap_or_default();
        let (cwd, argv) = peb_strings(&handle).unwrap_or_default();
        ProcRecord { name, cwd, argv }
    }

    fn image_path(handle: &Handle) -> Option<String> {
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
        };
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }

    /// The process's cwd and argv, out of its PEB.
    fn peb_strings(handle: &Handle) -> Option<(Option<PathBuf>, Vec<String>)> {
        let mut info: BasicInformation = unsafe { std::mem::zeroed() };
        let status = unsafe {
            NtQueryInformationProcess(
                handle.0,
                ProcessBasicInformation,
                (&raw mut info).cast(),
                size_of::<BasicInformation>() as u32,
                std::ptr::null_mut(),
            )
        };
        if status < 0 || info.peb_base_address == 0 {
            return None;
        }
        let params: usize = read(handle, info.peb_base_address + PEB_PARAMS)?;
        let cwd = read_unicode_string(handle, params + PARAMS_CWD).and_then(to_dir);
        let argv = read_unicode_string(handle, params + PARAMS_CMDLINE)
            .map(|cmd| split_command_line(&cmd))
            .unwrap_or_default();
        Some((cwd, argv))
    }

    fn read<T: Copy>(handle: &Handle, addr: usize) -> Option<T> {
        let mut value = std::mem::MaybeUninit::<T>::uninit();
        let ok = unsafe {
            ReadProcessMemory(
                handle.0,
                addr as *const c_void,
                value.as_mut_ptr().cast(),
                size_of::<T>(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then(|| unsafe { value.assume_init() })
    }

    /// UNICODE_STRING is `{ u16 Length; u16 MaximumLength; <pad>; u16* Buffer }`,
    /// with Buffer at one pointer's offset on both 32- and 64-bit.
    fn read_unicode_string(handle: &Handle, addr: usize) -> Option<String> {
        let len: u16 = read(handle, addr)?;
        let buffer: usize = read(handle, addr + size_of::<usize>())?;
        if len == 0 || buffer == 0 {
            return None;
        }
        // Cap at a generous command line; a corrupt length must not allocate wildly.
        let mut wide = vec![0u16; (len as usize / 2).min(16 * 1024)];
        let ok = unsafe {
            ReadProcessMemory(
                handle.0,
                buffer as *const c_void,
                wide.as_mut_ptr().cast(),
                wide.len() * 2,
                std::ptr::null_mut(),
            )
        };
        // Some processes count the terminator in Length; it is not part of
        // the string.
        (ok != 0).then(|| String::from_utf16_lossy(&wide).trim_end_matches('\0').to_string())
    }

    /// The PEB stores the cwd with a trailing separator ("C:\\src\\"); drop it
    /// so paths compare equal to the ones every other lookup produces.
    fn to_dir(path: String) -> Option<PathBuf> {
        if path.is_empty() {
            return None;
        }
        let trimmed = path.trim_end_matches(['\\', '/']);
        // Keep the separator on a drive root: "C:" alone means "current
        // directory on C:", not the root.
        let kept = if trimmed.is_empty() || trimmed.ends_with(':') { &path } else { trimmed };
        Some(PathBuf::from(kept))
    }
}

#[cfg(windows)]
pub use imp::{foreground_pid, parent_of, proc_of, register_shell, shell_seen, unregister_shell};

#[cfg(test)]
mod tests {
    use super::*;

    /// pid -> creation time; anything missing counts as a dead process.
    fn clock(times: &[(u32, u64)]) -> impl Fn(u32) -> Option<u64> + '_ {
        move |pid| times.iter().find(|(p, _)| *p == pid).map(|(_, t)| *t)
    }

    /// For some of these questions, Windows only gives an answer if there is exactly as
    /// much room for it as it needs.
    #[cfg(windows)]
    #[test]
    fn windows_tells_about_a_process() {
        let this = std::process::id();
        assert!(imp::snapshot().iter().any(|(pid, _)| *pid == this));
        assert!(imp::created_at(this).is_some());
        let record = imp::record(this);
        let program = std::env::current_exe().unwrap();
        assert_eq!(std::path::Path::new(&record.name).file_name(), program.file_name());
        assert_eq!(record.cwd, std::env::current_dir().ok());
        assert_eq!(record.argv.len(), std::env::args().count(), "{:?}", record.argv);
    }

    #[test]
    fn idle_shell_is_its_own_foreground() {
        let procs = [(100, 4), (200, 999)];
        assert_eq!(foreground_of(&procs, 100, clock(&[(100, 1)])), 100);
    }

    #[test]
    fn newest_direct_child_wins() {
        // 300 is a grandchild (a helper of the running job) and must not win.
        let procs = [(100, 4), (200, 100), (250, 100), (300, 250)];
        let times = clock(&[(100, 1), (200, 5), (250, 9), (300, 12)]);
        assert_eq!(foreground_of(&procs, 100, times), 250);
    }

    #[test]
    fn children_older_than_the_shell_are_recycled_pids() {
        let procs = [(100, 4), (200, 100)];
        assert_eq!(foreground_of(&procs, 100, clock(&[(100, 50), (200, 7)])), 100);
    }

    #[test]
    fn exited_children_are_skipped() {
        let procs = [(100, 4), (200, 100), (250, 100)];
        // 250 vanished between the snapshot and the time lookup.
        assert_eq!(foreground_of(&procs, 100, clock(&[(100, 1), (200, 5)])), 200);
    }

    #[test]
    fn splits_plain_and_quoted_arguments() {
        assert_eq!(split_command_line("pwsh.exe -NoLogo"), vec!["pwsh.exe", "-NoLogo"]);
        assert_eq!(
            split_command_line("  cmd.exe   /c \t \"C:\\Program Files\\a b.cmd\"  "),
            vec!["cmd.exe", "/c", "C:\\Program Files\\a b.cmd"]
        );
        assert_eq!(split_command_line(""), Vec::<String>::new());
    }

    #[test]
    fn backslashes_only_escape_quotes() {
        assert_eq!(
            split_command_line(r"node C:\Users\me\claude.js"),
            vec!["node", r"C:\Users\me\claude.js"]
        );
        // 2n backslashes + quote: n backslashes, then the quote groups.
        assert_eq!(split_command_line(r#""a\\" b"#), vec![r"a\", "b"]);
        // 2n+1 backslashes + quote: n backslashes and a literal quote.
        assert_eq!(split_command_line(r#"a\\\"b"#), vec![r#"a\"b"#]);
        // A doubled quote inside quotes is a literal quote.
        assert_eq!(split_command_line(r#""a""b""#), vec![r#"a"b"#]);
    }

    #[test]
    fn empty_quotes_are_an_empty_argument() {
        assert_eq!(split_command_line(r#"a "" b"#), vec!["a", "", "b"]);
    }
}
