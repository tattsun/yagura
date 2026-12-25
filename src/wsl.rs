//! Windows↔WSL interop. A Windows tab can run its shell *inside* WSL
//! (`wsl.exe` under ConPTY), where the host cannot inspect it the way the
//! unix builds read /proc or libproc. Instead a tiny sidecar `sh` loop is
//! kept alive inside each distro that has tabs open; it is polled over a pipe
//! and reports every session's foreground process (name, cwd, argv, git
//! root). Results land in a cache that procinfo reads synchronously, so the
//! rest of the app is oblivious to the plumbing.
//!
//! Everything here is keyed by *session*, never by the pid inside the distro:
//! two distros hand out the same pids, and so does Windows itself.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Field separator in sidecar responses (paths and args may contain spaces).
const FS: char = '\u{1f}';
/// Separator between argv entries inside the argv field.
const ARGSEP: char = '\u{1e}';

/// What the sidecar reports about one foreground process.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcRecord {
    pub name: String,
    pub cwd: Option<PathBuf>,
    pub argv: Vec<String>,
}

#[derive(Default)]
struct Session {
    /// Distro this session's shell runs in; None = the default distro.
    distro: Option<String>,
    token: String,
    /// The shell's Linux PID, once the pid handshake file has been read.
    shell_pid: u32,
    /// Foreground process on the session's pty (the shell when idle).
    proc_: ProcRecord,
    /// Git root of the foreground process's cwd, as computed in the distro. None
    /// outside of a repository.
    root: Option<PathBuf>,
    /// When the last poll that found a shell at its prompt was sent out, i.e.
    /// a moment no later than the one it was seen at.
    shell_seen: Option<Instant>,
}

#[derive(Default)]
struct State {
    sessions: HashMap<u64, Session>,
    /// Sessions that no longer need their handshake file (it has been read,
    /// or they were closed) since the last poll, as (distro, token); the
    /// files still need removal inside the distro.
    closed: Vec<(Option<String>, String)>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static POLLER: OnceLock<()> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

/// Token naming a session's pid handshake file. Includes our Windows PID so
/// two yagura instances never collide in the distro, and a random part so
/// that a file left behind by an earlier run is never taken for this one's.
/// Goes into shell scripts unquoted, so it stays within `[0-9a-f-]`.
pub fn new_token(id: u64) -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    // The standard library's only source of randomness: the keys of the hash.
    let random = RandomState::new().build_hasher().finish();
    format!("{}-{id}-{random:016x}", std::process::id())
}

/// Sets `$dir`, where the handshake files live: a directory of the user's
/// own, unlike /tmp, where any other user of the distro could put a file or a
/// symlink in their place first. The bootstrap creates it and the sidecar
/// reads from it, both only as long as it is a real directory that the user
/// owns.
const SESSION_DIR_SH: &str = "dir=$HOME/.local/state/yagura/sessions";

/// The script that starts a session's shell inside the distro: leave its PID
/// in the handshake file (see [`SESSION_DIR_SH`]), go to `folder`, then become the
/// user's login shell. Without the file the tab still works; it only goes without
/// process info. Without the folder, which may have been deleted since yagura was last
/// open, it stays in the home directory that `wsl.exe --cd ~` starts it in.
pub fn bootstrap(token: &str, folder: Option<&str>) -> String {
    let go = folder.map_or(String::new(), |folder| {
        // `cd` leaves its traces in the environment.
        format!("cd {} 2>/dev/null; unset OLDPWD; ", single_quoted(folder))
    });
    format!(
        "{}; {go}export COLORTERM=truecolor; \
         l=$(getent passwd \"$(id -un)\" 2>/dev/null | cut -d: -f7); \
         [ -x \"$l\" ] || l=$SHELL; [ -x \"$l\" ] || l=/bin/sh; exec \"$l\" -l",
        handshake_sh(token)
    )
}

/// For `sh`, which takes everything between single quotes as it is.
fn single_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The part of the bootstrap that writes the handshake file. In a subshell,
/// so that the umask, `set -C` and the variables stay out of the user's shell
/// (`$$` is the outer shell's PID even there). `set -C` creates the file with
/// O_EXCL, which does not follow a symlink.
fn handshake_sh(token: &str) -> String {
    format!(
        "({SESSION_DIR_SH}; f=$dir/{token}.pid; umask 077; set -C; \
         [ -n \"$HOME\" ] && mkdir -p \"$dir\" && [ ! -L \"$dir\" ] && [ -O \"$dir\" ] && \
         chmod 700 \"$dir\" && rm -f \"$f\" && echo $$ > \"$f\") 2>/dev/null"
    )
}

/// Register a spawned session and start the poller on first use. `token` is
/// the one its bootstrap was given.
pub fn register_session(id: u64, distro: Option<String>, token: String) {
    let session = Session { distro, token, ..Session::default() };
    state().lock().unwrap().sessions.insert(id, session);
    POLLER.get_or_init(|| {
        std::thread::spawn(poller);
    });
}

pub fn unregister_session(id: u64) {
    let mut st = state().lock().unwrap();
    if let Some(s) = st.sessions.remove(&id) {
        st.closed.push((s.distro, s.token));
    }
}

/// Foreground process on the session's pty, from the last poll.
pub fn proc_of(id: u64) -> Option<ProcRecord> {
    let st = state().lock().unwrap();
    st.sessions.get(&id).map(|s| s.proc_.clone())
}

/// When a shell at its prompt was last known to be in the foreground.
pub fn shell_seen(id: u64) -> Option<Instant> {
    state().lock().unwrap().sessions.get(&id).and_then(|s| s.shell_seen)
}

/// Git root of the session's cwd, as walked inside the distro. None outside of a
/// repository, like `procinfo::git_root`.
pub fn git_root(id: u64) -> Option<PathBuf> {
    state().lock().unwrap().sessions.get(&id).and_then(|s| s.root.clone())
}

/// The loop run by `sh` inside the distro, with `$dir` set (see
/// [`sidecar_sh`]). Line-oriented commands on stdin:
///   poll <token>:<shellpid> ...   one R record per session, then a lone E
///   close <token>                 remove the session's handshake file
/// A shellpid of 0 means "unknown"; the sidecar then reads the handshake
/// file the session's bootstrap wrote. The foreground pid is the tpgid field
/// of the shell's /proc stat (field 6 after the parenthesized comm). That is
/// a process group, whose leader may be gone while the rest of its pipeline
/// runs on (`rg x | less`); the oldest member left then stands in for it.
///
/// Names, directories and arguments are whatever someone called them, line
/// breaks and separators included, and must not pass for a record of their
/// own. They are taken out of names and arguments; a cwd with one in it is
/// left out altogether, since without it the path would be another one.
const SIDECAR_SH: &str = r#"
nl='
'
fs=$(printf '\037')
while IFS= read -r req; do
  set -f; set -- $req; set +f
  cmd=$1; shift
  if [ "$cmd" = poll ]; then
    for spec in "$@"; do
      tok=${spec%%:*}; sp=${spec#*:}
      if [ "$sp" = 0 ]; then
        f=$dir/$tok.pid
        [ ! -L "$dir" ] && [ -O "$dir" ] && [ ! -L "$f" ] && [ -f "$f" ] && [ -O "$f" ] &&
          IFS= read -r sp < "$f"
      fi
      case $sp in ''|*[!0-9]*|???????????*) sp=0 ;; esac
      fg=0
      if [ "$sp" != 0 ]; then
        stat=$(cat "/proc/$sp/stat" 2>/dev/null)
        rest=${stat##*) }
        set -- $rest
        fg=${6:-0}
      fi
      name=; cwd=; root=; argv=
      if [ "$fg" -gt 0 ] 2>/dev/null; then
        [ -e "/proc/$fg" ] || fg=$(pgrep -o -g "$fg" 2>/dev/null) || fg=$sp
        name=$(tr -d '\000-\037\177' < "/proc/$fg/comm" 2>/dev/null)
        cwd=$(readlink "/proc/$fg/cwd" 2>/dev/null; echo .)
        cwd=${cwd%.}; cwd=${cwd%"$nl"}
        case $cwd in *"$nl"*|*"$fs"*) cwd= ;; esac
        argv=$(tr '\000\n\036\037' '\036   ' < "/proc/$fg/cmdline" 2>/dev/null)
        d=$cwd
        while [ -n "$d" ]; do
          if [ -e "$d/.git" ]; then root=$d; break; fi
          [ "$d" = / ] && break
          d=${d%/*}; [ -n "$d" ] || d=/
        done
      fi
      printf 'R\037%s\037%s\037%s\037%s\037%s\037%s\037%s\n' "$tok" "$sp" "$fg" "$name" "$cwd" "$root" "$argv"
    done
    echo E
  elif [ "$cmd" = close ]; then
    rm -f "$dir/$1.pid"
  fi
done
"#;

/// The sidecar as it is handed to `sh -c`.
fn sidecar_sh() -> String {
    format!("{SESSION_DIR_SH}\n{SIDECAR_SH}")
}

#[derive(Debug)]
struct Record {
    token: String,
    shell_pid: u32,
    fg_pid: u32,
    proc_: ProcRecord,
    root: Option<PathBuf>,
}

fn parse_record(line: &str) -> Option<Record> {
    let mut f = line.split(FS);
    if f.next()? != "R" {
        return None;
    }
    let token = f.next()?.to_string();
    let shell_pid = f.next()?.parse().unwrap_or(0);
    let fg_pid = f.next()?.parse().unwrap_or(0);
    let name = f.next()?.to_string();
    let cwd = f.next().filter(|s| !s.is_empty()).map(PathBuf::from);
    let root = f.next().filter(|s| !s.is_empty()).map(PathBuf::from);
    let argv = f
        .next()
        .map(|s| s.split(ARGSEP).filter(|a| !a.is_empty()).map(String::from).collect())
        .unwrap_or_default();
    // A separator too many: some field is not what it claims to be.
    if f.next().is_some() {
        return None;
    }
    Some(Record { token, shell_pid, fg_pid, proc_: ProcRecord { name, cwd, argv }, root })
}

/// Store what a poll sent out at `asked` came back with.
fn commit(records: Vec<Record>, asked: Instant) {
    let mut st = state().lock().unwrap();
    let State { sessions, closed } = &mut *st;
    for rec in records {
        let Some(session) = sessions.values_mut().find(|s| s.token == rec.token) else {
            continue;
        };
        if session.shell_pid == 0 && rec.shell_pid != 0 {
            // The handshake is over, so its file can go. Waiting for the tab
            // to close would leave one behind for every tab still open when
            // yagura exits.
            closed.push((session.distro.clone(), session.token.clone()));
        }
        session.shell_pid = rec.shell_pid;
        if rec.fg_pid == 0 {
            // Nothing on the pty: the shell is gone or not up yet.
            session.proc_ = ProcRecord::default();
            session.root = None;
            continue;
        }
        if crate::procinfo::is_idle_shell(&rec.proc_.name, &rec.proc_.argv) {
            session.shell_seen = Some(asked);
        }
        session.root = rec.root;
        session.proc_ = rec.proc_;
    }
}

struct Sidecar {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    lines: std::sync::mpsc::Receiver<String>,
}

/// The next line, without its line break; None at the end. A directory name
/// need not be UTF-8, and one that is not must not end the reading for every
/// other tab.
fn next_line(reader: &mut impl std::io::BufRead) -> Option<String> {
    let mut line = Vec::new();
    match reader.read_until(b'\n', &mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => {
            let line = line.strip_suffix(b"\n").unwrap_or(&line);
            Some(String::from_utf8_lossy(line).into_owned())
        }
    }
}

fn spawn_sidecar(distro: &Option<String>) -> crate::error::Result<Sidecar> {
    #[cfg(windows)]
    let program = crate::winpath::resolve("wsl.exe")?;
    #[cfg(not(windows))]
    let program = "wsl.exe";
    let mut cmd = std::process::Command::new(program);
    if let Some(d) = distro {
        cmd.args(["--distribution", d]);
    }
    // --exec skips the login-shell wrapper: argv reaches /bin/sh verbatim.
    cmd.args(["--exec", "/bin/sh", "-c", &sidecar_sh()]);
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    // Pipe reads can't time out, so a dedicated reader feeds a channel the
    // poller can recv_timeout on.
    std::thread::spawn(move || {
        let mut stdout = std::io::BufReader::new(stdout);
        while let Some(line) = next_line(&mut stdout) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    Ok(Sidecar { child, stdin, lines: rx })
}

/// One request/response round trip. false = the sidecar is broken (killed,
/// distro shut down, ...) and should be respawned.
fn poll_once(sc: &mut Sidecar, specs: &[String], closes: &[String]) -> bool {
    use std::io::Write;
    for tok in closes {
        if writeln!(sc.stdin, "close {tok}").is_err() {
            return false;
        }
    }
    if specs.is_empty() {
        return sc.stdin.flush().is_ok();
    }
    let asked = Instant::now();
    if writeln!(sc.stdin, "poll {}", specs.join(" ")).is_err() || sc.stdin.flush().is_err() {
        return false;
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut records = Vec::new();
    loop {
        let now = Instant::now();
        let Some(left) = deadline.checked_duration_since(now).filter(|d| !d.is_zero()) else {
            return false;
        };
        match sc.lines.recv_timeout(left) {
            Ok(line) if line == "E" => break,
            Ok(line) => {
                if let Some(rec) = parse_record(&line) {
                    records.push(rec);
                }
            }
            Err(_) => return false,
        }
    }
    commit(records, asked);
    true
}

/// What one distro's sidecar has to do this round.
#[derive(Default)]
struct Round {
    /// "<token>:<shellpid>" per open session.
    specs: Vec<String>,
    /// Handshake files to remove.
    closes: Vec<String>,
}

/// Group the open and just-closed sessions by the distro they belong to.
fn rounds() -> HashMap<Option<String>, Round> {
    let mut st = state().lock().unwrap();
    let mut rounds: HashMap<Option<String>, Round> = HashMap::new();
    for session in st.sessions.values() {
        rounds
            .entry(session.distro.clone())
            .or_default()
            .specs
            .push(format!("{}:{}", session.token, session.shell_pid));
    }
    for (distro, token) in std::mem::take(&mut st.closed) {
        rounds.entry(distro).or_default().closes.push(token);
    }
    rounds
}

fn poller() {
    // One sidecar per distro that has tabs open; tabs from two distros can be
    // on screen at once, and a sidecar only sees its own.
    let mut sidecars: HashMap<Option<String>, Sidecar> = HashMap::new();
    let mut failed = false;
    loop {
        let rounds = rounds();
        if rounds.is_empty() {
            sidecars.clear();
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        // Distros whose last tab just closed keep no sidecar alive.
        sidecars.retain(|distro, _| rounds.contains_key(distro));
        for (distro, round) in &rounds {
            if !sidecars.contains_key(distro) {
                match spawn_sidecar(distro) {
                    Ok(sc) => {
                        sidecars.insert(distro.clone(), sc);
                    }
                    Err(_) => {
                        // WSL missing or broken; keep retrying slowly.
                        failed = true;
                        continue;
                    }
                }
            }
            let sc = sidecars.get_mut(distro).expect("sidecar spawned above");
            if !poll_once(sc, &round.specs, &round.closes) {
                let mut sc = sidecars.remove(distro).expect("still present");
                let _ = sc.child.kill();
                let _ = sc.child.wait();
                failed = true;
            }
        }
        let pause = if std::mem::take(&mut failed) { 5000 } else { 300 };
        std::thread::sleep(Duration::from_millis(pause));
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn parses_full_record() {
        let line = format!(
            "R{FS}123-4{FS}55{FS}66{FS}claude{FS}/home/u/my proj{FS}/home/u/my proj{FS}node{ARGSEP}/opt/claude{ARGSEP}"
        );
        let rec = parse_record(&line).expect("parses");
        assert_eq!(rec.token, "123-4");
        assert_eq!(rec.shell_pid, 55);
        assert_eq!(rec.fg_pid, 66);
        assert_eq!(rec.proc_.name, "claude");
        assert_eq!(rec.proc_.cwd.as_deref(), Some(Path::new("/home/u/my proj")));
        assert_eq!(rec.root.as_deref(), Some(Path::new("/home/u/my proj")));
        assert_eq!(rec.proc_.argv, vec!["node", "/opt/claude"]);
    }

    #[test]
    fn parses_dead_process_record() {
        let line = format!("R{FS}1-2{FS}0{FS}0{FS}{FS}{FS}{FS}");
        let rec = parse_record(&line).expect("parses");
        assert_eq!(rec.shell_pid, 0);
        assert_eq!(rec.fg_pid, 0);
        assert!(rec.proc_.cwd.is_none());
        assert!(rec.proc_.argv.is_empty());
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_record("wsl: some banner").is_none());
        assert!(parse_record("").is_none());
    }

    #[test]
    fn rejects_a_record_with_extra_fields() {
        let line = format!("R{FS}1-2{FS}5{FS}5{FS}sh{FS}/a{FS}forged{FS}/a{FS}sh");
        assert!(parse_record(&line).is_none());
    }

    #[test]
    fn lines_need_not_be_utf8() {
        let mut out: &[u8] = b"R\xff\nE\nlast";
        assert_eq!(next_line(&mut out).as_deref(), Some("R\u{fffd}"));
        assert_eq!(next_line(&mut out).as_deref(), Some("E"));
        assert_eq!(next_line(&mut out).as_deref(), Some("last"));
        assert_eq!(next_line(&mut out), None);
    }

    #[test]
    fn tokens_are_unique_and_need_no_quoting() {
        let (a, b) = (new_token(7), new_token(7));
        assert_ne!(a, b);
        for token in [a, b] {
            assert!(token.starts_with(&format!("{}-7-", std::process::id())));
            assert!(token.chars().all(|c| c.is_ascii_hexdigit() || c == '-'), "{token}");
        }
    }

    #[test]
    fn the_handshake_file_goes_once_it_has_been_read() {
        let token = new_token(u64::MAX);
        let session = Session { token: token.clone(), ..Session::default() };
        state().lock().unwrap().sessions.insert(u64::MAX, session);
        let commit_pid = |pid: u32| {
            let line = format!("R{FS}{token}{FS}{pid}{FS}0{FS}{FS}{FS}{FS}");
            commit(vec![parse_record(&line).unwrap()], Instant::now());
            state().lock().unwrap().closed.iter().filter(|(_, t)| *t == token).count()
        };
        assert_eq!(commit_pid(0), 0, "not there yet: keep waiting for it");
        assert_eq!(commit_pid(42), 1);
        assert_eq!(commit_pid(42), 1, "asked for once");
        state().lock().unwrap().sessions.remove(&u64::MAX);
    }

    #[test]
    fn a_directory_outside_of_a_repository_has_no_root() {
        let (id, token) = (u64::MAX - 1, new_token(u64::MAX - 1));
        let session = Session { token: token.clone(), ..Session::default() };
        state().lock().unwrap().sessions.insert(id, session);
        let root_in = |cwd: &str, root: &str| {
            let line = format!("R{FS}{token}{FS}42{FS}42{FS}bash{FS}{cwd}{FS}{root}{FS}bash");
            commit(vec![parse_record(&line).unwrap()], Instant::now());
            assert_eq!(proc_of(id).unwrap().cwd.as_deref(), Some(Path::new(cwd)));
            git_root(id)
        };
        let app = Some(PathBuf::from("/home/me/src/app"));
        assert_eq!(root_in("/home/me/src/app/docs", "/home/me/src/app"), app);
        assert_eq!(root_in("/home/me/notes", ""), None);
        assert_eq!(root_in("/home/me/src/app", "/home/me/src/app"), app);
        state().lock().unwrap().sessions.remove(&id);
    }

    /// A home directory of the test's own, removed afterwards.
    #[cfg(unix)]
    struct Home(PathBuf);

    #[cfg(unix)]
    impl Home {
        fn new() -> Self {
            let home = std::env::temp_dir().join(format!("yagura-test-{}", new_token(0)));
            std::fs::create_dir(&home).unwrap();
            Self(home)
        }

        fn sessions(&self) -> PathBuf {
            self.0.join(".local/state/yagura/sessions")
        }

        /// Run a script as the distro would, returning its PID and output.
        fn sh(&self, script: &str, stdin: &str) -> (u32, String) {
            use std::io::Write;
            use std::process::{Command, Stdio};
            let mut child = Command::new("/bin/sh")
                .args(["-c", script])
                .env("HOME", &self.0)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("spawn sh");
            let pid = child.id();
            // A script that does not read its input may be gone already.
            let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
            let out = child.wait_with_output().unwrap();
            (pid, String::from_utf8_lossy(&out.stdout).into_owned())
        }

        /// The shell PID the sidecar finds for a session it knows nothing of.
        fn shell_pid(&self, token: &str) -> u32 {
            let (_, out) = self.sh(&sidecar_sh(), &format!("poll {token}:0\n"));
            let lines: Vec<&str> = out.lines().collect();
            assert_eq!(lines.len(), 2, "one record and the end marker: {out:?}");
            assert_eq!(lines[1], "E");
            let rec = parse_record(lines[0]).expect("record line");
            assert_eq!(rec.token, token);
            rec.shell_pid
        }
    }

    #[cfg(unix)]
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_handshake_file_is_the_users_alone() {
        use std::os::unix::fs::PermissionsExt;
        let home = Home::new();
        // The umask is what the user's shell must not inherit.
        let script = format!("umask 022; {}; umask", handshake_sh("1-2-ab"));
        let (pid, out) = home.sh(&script, "");
        assert_eq!(out.trim(), "0022");
        let mode = |path: &std::path::Path| path.metadata().unwrap().permissions().mode() & 0o777;
        let file = home.sessions().join("1-2-ab.pid");
        assert_eq!(mode(&home.sessions()), 0o700);
        assert_eq!(mode(&file), 0o600);
        assert_eq!(home.shell_pid("1-2-ab"), pid);
        // Closing the session removes it.
        home.sh(&sidecar_sh(), "close 1-2-ab\n");
        assert!(!file.exists());
        assert_eq!(home.shell_pid("1-2-ab"), 0);
    }

    /// The shell that the bootstrap ends in is one that says where it is.
    #[cfg(unix)]
    #[test]
    fn the_shell_starts_in_its_folder_or_at_home() {
        use std::os::unix::fs::PermissionsExt;
        let home = Home::new();
        let shell = home.0.join("shell");
        std::fs::write(&shell, "#!/bin/sh\necho \"${OLDPWD-unset}\"; pwd -P\n").unwrap();
        std::fs::set_permissions(&shell, PermissionsExt::from_mode(0o755)).unwrap();
        let start = |folder: Option<&str>| {
            let script = bootstrap("1-2-ab", folder);
            // Not the shell of whoever runs the tests.
            let script = format!("getent() {{ echo me:::::{}:{}; }}; cd; {script}", "", shell.display());
            home.sh(&script, "").1
        };
        let at_home = format!("unset\n{}\n", home.0.canonicalize().unwrap().display());
        for name in ["my 'app'", "$(touch x) `id` \"; \\ 日本", "-", "a\nb"] {
            let folder = home.0.canonicalize().unwrap().join(name);
            let path = folder.to_str().unwrap();
            assert_eq!(start(Some(path)), at_home, "it is not there yet");
            std::fs::create_dir(&folder).unwrap();
            assert_eq!(start(Some(path)), format!("unset\n{path}\n"));
        }
        assert!(!home.0.join("x").exists());
        assert_eq!(start(None).lines().last(), at_home.lines().last());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed() {
        use std::os::unix::fs::symlink;
        let home = Home::new();
        let victim = home.0.join("victim");
        std::fs::write(&victim, "4242\n").unwrap();
        // In place of the file: the sidecar does not read through it, and the
        // bootstrap replaces the link instead of writing to its target.
        std::fs::create_dir_all(home.sessions()).unwrap();
        let file = home.sessions().join("1-2-ab.pid");
        symlink(&victim, &file).unwrap();
        assert_eq!(home.shell_pid("1-2-ab"), 0);
        let (pid, _) = home.sh(&handshake_sh("1-2-ab"), "");
        assert_eq!(home.shell_pid("1-2-ab"), pid);
        assert!(!file.symlink_metadata().unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "4242\n");
        // In place of the directory: neither side touches what is behind it.
        std::fs::remove_dir_all(home.sessions()).unwrap();
        let elsewhere = home.0.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("1-2-ab.pid"), "4242\n").unwrap();
        symlink(&elsewhere, home.sessions()).unwrap();
        home.sh(&handshake_sh("3-4-cd"), "");
        assert!(!elsewhere.join("3-4-cd.pid").exists());
        assert_eq!(home.shell_pid("1-2-ab"), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_pid_is_a_number_or_nothing() {
        let home = Home::new();
        std::fs::create_dir_all(home.sessions()).unwrap();
        let file = home.sessions().join("t.pid");
        let forged = format!("1\nE\nR{FS}t{FS}7{FS}7{FS}claude{FS}{FS}{FS}");
        for (content, pid) in [
            ("123\n", 123),
            ("", 0),
            ("\n", 0),
            ("12x\n", 0),
            ("-1\n", 0),
            ("1/../2\n", 0),
            ("$(id)\n", 0),
            ("99999999999999999999\n", 0),
            (&format!("1{FS}7\n"), 0),
            (&forged, 1),
        ] {
            std::fs::write(&file, content).unwrap();
            assert_eq!(home.shell_pid("t"), pid, "{content:?}");
        }
    }

    /// A program on a pty of its own, reported by the sidecar as the
    /// foreground process: `program` is what it is called, and it runs in a
    /// directory called `dir`.
    #[cfg(target_os = "linux")]
    fn foreground_record(program: &str, dir: &str, arg: &str) -> Record {
        use alacritty_terminal::event::WindowSize;
        use alacritty_terminal::tty;
        let home = Home::new();
        let cwd = home.0.join(dir);
        std::fs::create_dir(&cwd).unwrap();
        // A process is named after the file it was started from.
        let exe = home.0.join(program);
        std::os::unix::fs::symlink("/bin/sh", &exe).unwrap();
        let options = tty::Options {
            shell: Some(tty::Shell::new(
                exe.to_str().unwrap().into(),
                vec!["-c".into(), "read x".into(), arg.into()],
            )),
            working_directory: Some(cwd),
            ..Default::default()
        };
        let size = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };
        let pty = tty::new(&options, size, 0).expect("pty");
        let pid = pty.child().id();
        // The child takes a moment to get from fork to exec.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (_, out) = home.sh(&sidecar_sh(), &format!("poll t:{pid}\n"));
            let lines: Vec<&str> = out.lines().collect();
            assert_eq!(lines.len(), 2, "one record and the end marker: {out:?}");
            assert_eq!(lines[1], "E");
            let rec = parse_record(lines[0]).expect("record line");
            assert_eq!((rec.token.as_str(), rec.shell_pid), ("t", pid));
            if rec.proc_.argv.get(1).is_some_and(|arg| arg == "-c") {
                assert_eq!(rec.fg_pid, pid);
                return rec;
            }
            assert!(Instant::now() < deadline, "never got to exec: {rec:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_foreground_process_is_reported() {
        let rec = foreground_record("claude", "my proj 日本", "an arg");
        assert_eq!(rec.proc_.name, "claude");
        let cwd = rec.proc_.cwd.expect("cwd");
        assert!(cwd.ends_with("my proj 日本"), "{cwd:?}");
        assert_eq!(rec.proc_.argv[1..], ["-c", "read x", "an arg"]);
    }

    /// Everything a user of the distro gets to name, named after a response.
    #[cfg(target_os = "linux")]
    #[test]
    fn names_cannot_forge_a_response() {
        let forged = format!("a\nE\nR{FS}t{FS}7{FS}7{FS}x{FS}{FS}{FS}");
        let rec = foreground_record(&format!("x\nE\nR{FS}t"), &forged, &forged);
        assert_eq!(rec.proc_.name, "xERt");
        assert_eq!(rec.proc_.cwd, None);
        assert_eq!(rec.root, None);
        assert_eq!(rec.proc_.argv[3], "a E R t 7 7 x   ");
        // A line break at the very end is one that `$(...)` would have eaten,
        // leaving the path of another directory; so is a lone separator.
        for dir in ["dir\n", "dir\n\n", "a\u{1f}b"] {
            assert_eq!(foreground_record("sh", dir, "").proc_.cwd, None, "{dir:?}");
        }
    }

    /// Runs the sidecar script under the local /bin/sh: protocol framing and
    /// /proc parsing work the same inside a WSL distro.
    #[cfg(unix)]
    #[test]
    fn sidecar_script_round_trips() {
        use std::io::{BufRead, BufReader, Write};
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", &sidecar_sh()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn sh");
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        writeln!(stdin, "poll t1:{}", std::process::id()).unwrap();
        stdin.flush().unwrap();
        let mut lines = BufReader::new(stdout).lines();
        let rec = lines.next().unwrap().unwrap();
        let rec = parse_record(&rec).expect("record line");
        assert_eq!(rec.token, "t1");
        assert_eq!(rec.shell_pid, std::process::id());
        assert_eq!(lines.next().unwrap().unwrap(), "E");
        drop(stdin);
        let _ = child.wait();
    }
}
