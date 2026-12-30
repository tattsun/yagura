//! The shells a tab can run. On unix there is exactly one — the user's login
//! shell — so the list is a formality. On Windows a tab runs either inside a
//! WSL distro or as a native shell (PowerShell, cmd, ...), and both kinds can
//! be open side by side, so the list is a set of named profiles: the first is
//! what Cmd/Ctrl+Shift+T opens, and the picker offers the rest.

//!
//! The list changes with the settings file while tabs are open, so a pane keeps
//! the profile it was started with rather than a place in the list.

use std::sync::{Arc, Mutex};

use crate::config::ShellCfg;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// Label shown in the picker.
    pub name: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The user's login shell, as alacritty starts it.
    #[cfg(unix)]
    Login,
    /// Inside a WSL distro; None means the default one.
    #[cfg(any(windows, test))]
    Wsl { distro: Option<String> },
    /// A native Windows shell under ConPTY. `program` is a path or a bare
    /// name; `winpath` finds the latter when the shell is started.
    #[cfg(any(windows, test))]
    Native { program: String, args: Vec<String> },
}

/// The filesystem a profile's paths name. Native shells all share the host's,
/// but every WSL distro has its own: `/home/me` in two distros are two
/// different directories that only happen to be spelled alike.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fs {
    Host,
    /// A WSL distro, by its name lowercased (WSL ignores case in it); None is
    /// the default distro.
    #[cfg(any(windows, test))]
    Wsl(Option<String>),
}

impl Profile {
    pub fn fs(&self) -> Fs {
        match &self.kind {
            #[cfg(any(windows, test))]
            Kind::Wsl { distro } => Fs::Wsl(distro.as_ref().map(|d| d.to_lowercase())),
            #[allow(unreachable_patterns)]
            _ => Fs::Host,
        }
    }

    /// How to find this one again in the list of a later yagura. None if there is only one
    /// kind of shell.
    pub fn mark(&self) -> Option<Mark> {
        match &self.kind {
            #[cfg(unix)]
            Kind::Login => None,
            #[cfg(any(windows, test))]
            Kind::Wsl { distro } => {
                Some(Mark { name: self.name.clone(), program: None, distro: distro.clone() })
            }
            #[cfg(any(windows, test))]
            Kind::Native { program, .. } => {
                Some(Mark { name: self.name.clone(), program: Some(program.clone()), distro: None })
            }
        }
    }

    /// The program of a native shell.
    fn program(&self) -> Option<&str> {
        match &self.kind {
            #[cfg(any(windows, test))]
            Kind::Native { program, .. } => Some(program),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }
}

/// What a [`Profile`] is written down as. It only says which one of the list it was, so
/// nothing is started that is not in there. Its arguments are left out: they may be
/// nobody else's business.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub name: String,
    /// None for WSL.
    pub program: Option<String>,
    pub distro: Option<String>,
}

pub type Profiles = Arc<[Arc<Profile>]>;

/// None until the first `init`.
static PROFILES: Mutex<Option<Profiles>> = Mutex::new(None);

/// Makes the list anew, before the first session spawns and after each change
/// to the settings. What is installed is looked up on disk (all of PATH) and in
/// the registry, so for a change this runs on the thread that watches the file.
pub fn init(cfg: &ShellCfg, wsl_distro: Option<&str>) {
    let profiles = resolve(cfg, wsl_distro).into_iter().map(Arc::new).collect();
    *PROFILES.lock().unwrap() = Some(profiles);
}

/// The list as it is now. Never empty.
pub fn profiles() -> Profiles {
    PROFILES.lock().unwrap().clone().expect("the list is made at startup")
}

/// The profile a plain "new tab" opens.
pub fn default_profile() -> Arc<Profile> {
    profiles()[0].clone()
}

/// What a split of a pane that runs `profile` starts: the entry that profile
/// has in the list by now.
pub fn current(profile: &Arc<Profile>) -> Arc<Profile> {
    find(&profiles(), profile)
}

/// The same shell under another name, or with other arguments, is still the
/// same entry. If there is none any more, `profile` stands for itself: anything
/// else would be a different shell, perhaps on another file system.
fn find(list: &[Arc<Profile>], profile: &Arc<Profile>) -> Arc<Profile> {
    let mut edited = list.iter().filter(|p| {
        p.name == profile.name && p.program().is_some() && p.program() == profile.program()
    });
    list.iter()
        .find(|p| *p == profile)
        .or_else(|| list.iter().find(|p| p.kind == profile.kind))
        // Two that share a name and a program: no telling which one it was.
        .or_else(|| edited.next().filter(|_| edited.next().is_none()))
        .unwrap_or(profile)
        .clone()
}

/// The shell that was written down as `mark`, if it is still in the list.
pub fn marked(mark: &Mark) -> Option<Arc<Profile>> {
    find_marked(&profiles(), mark)
}

fn find_marked(list: &[Arc<Profile>], mark: &Mark) -> Option<Arc<Profile>> {
    let same = |profile: &&Arc<Profile>| {
        profile.mark().is_some_and(|other| {
            let distro = |mark: &Mark| mark.distro.as_ref().map(|distro| distro.to_lowercase());
            other.program == mark.program && distro(&other) == distro(mark)
        })
    };
    if let Some(profile) = list.iter().filter(same).find(|profile| profile.name == mark.name) {
        return Some(profile.clone());
    }
    // It has got another name. Of two that only differ in their arguments, there is no
    // telling which one it was.
    let mut all = list.iter().filter(same);
    let first = all.next()?;
    all.all(|other| other.kind == first.kind).then(|| first.clone())
}

#[cfg(not(windows))]
fn resolve(_cfg: &ShellCfg, _wsl_distro: Option<&str>) -> Vec<Profile> {
    vec![Profile { name: "shell".into(), kind: Kind::Login }]
}

#[cfg(windows)]
fn resolve(cfg: &ShellCfg, wsl_distro: Option<&str>) -> Vec<Profile> {
    let mut profiles = configured(cfg);
    if profiles.is_empty() {
        profiles = detect(wsl_distro);
    }
    // Something has to be spawnable, and every Windows has powershell.exe.
    if profiles.is_empty() {
        profiles.push(native("powershell", None, None, None));
    }
    profiles
}

#[cfg(any(windows, test))]
fn configured(cfg: &ShellCfg) -> Vec<Profile> {
    cfg.profiles
        .iter()
        .map(|p| {
            if p.program.eq_ignore_ascii_case("wsl") {
                wsl(p.distro.clone(), p.name.clone())
            } else {
                native(&p.program, p.args.clone(), p.name.clone(), p.sync_cwd)
            }
        })
        .collect()
}

#[cfg(any(windows, test))]
fn wsl(distro: Option<String>, name: Option<String>) -> Profile {
    let name = name.or_else(|| distro.clone()).unwrap_or_else(|| "WSL".into());
    Profile { name, kind: Kind::Wsl { distro } }
}

#[cfg(any(windows, test))]
fn native(
    spec: &str,
    args: Option<Vec<String>>,
    name: Option<String>,
    sync_cwd: Option<bool>,
) -> Profile {
    let program = program_path(spec);
    let mut args = args.unwrap_or_else(|| default_args(&program));
    if is_powershell(&program) && sync_cwd != Some(false) {
        // Must come last: everything after -EncodedCommand is the script.
        args.push("-NoExit".into());
        args.push("-EncodedCommand".into());
        args.push(base64(&utf16le(POWERSHELL_SYNC_CWD)));
    }
    let name = name.unwrap_or_else(|| display_name(&program));
    Profile { name, kind: Kind::Native { program, args } }
}

/// PowerShell keeps `$PWD` to itself: `Set-Location` does not move the
/// process's own working directory, which is all yagura can read from the
/// outside — so a tab would sit on its startup directory forever. Wrapping
/// `prompt` (rather than replacing whatever the user's profile installed)
/// keeps the two in step, and works on Windows PowerShell 5.1 as well as 7.
#[cfg(any(windows, test))]
const POWERSHELL_SYNC_CWD: &str = "\
    if (-not $global:__yaguraPrompt -and $function:prompt) { \
        $global:__yaguraPrompt = $function:prompt; \
        function global:prompt { \
            if ($PWD.Provider.Name -eq 'FileSystem') { \
                [Environment]::CurrentDirectory = $PWD.ProviderPath \
            }; \
            & $global:__yaguraPrompt \
        } \
    }";

#[cfg(any(windows, test))]
fn is_powershell(program: &str) -> bool {
    let name = exe_name(program);
    name.starts_with("powershell") || name.starts_with("pwsh")
}

/// PowerShell reads -EncodedCommand as base64 of UTF-16LE, which sidesteps
/// its own quoting rules entirely: the script travels as one bare token.
#[cfg(any(windows, test))]
fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[cfg(any(windows, test))]
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = u32::from(chunk[0]) << 16
            | u32::from(chunk.get(1).copied().unwrap_or(0)) << 8
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(bits >> (18 - i * 6) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Expand the shorthand names into executables.
#[cfg(any(windows, test))]
fn program_path(spec: &str) -> String {
    match spec.to_ascii_lowercase().as_str() {
        "powershell" => "powershell.exe".into(),
        "pwsh" => "pwsh.exe".into(),
        "cmd" => "cmd.exe".into(),
        _ => spec.into(),
    }
}

#[cfg(any(windows, test))]
fn exe_name(program: &str) -> String {
    program.trim_matches('"').rsplit(['\\', '/']).next().unwrap_or(program).to_ascii_lowercase()
}

/// PowerShell greets every new tab with a banner unless told not to.
#[cfg(any(windows, test))]
fn default_args(program: &str) -> Vec<String> {
    if is_powershell(program) { vec!["-NoLogo".into()] } else { Vec::new() }
}

#[cfg(any(windows, test))]
fn display_name(program: &str) -> String {
    match exe_name(program).as_str() {
        "pwsh.exe" => "PowerShell".into(),
        "powershell.exe" => "Windows PowerShell".into(),
        "cmd.exe" => "Command Prompt".into(),
        other => other.strip_suffix(".exe").unwrap_or(other).into(),
    }
}

/// What this machine can offer when the config says nothing: every installed
/// WSL distro (the default one first), then the PowerShell it has, then cmd.
#[cfg(windows)]
fn detect(wsl_distro: Option<&str>) -> Vec<Profile> {
    let mut profiles = Vec::new();
    if wsl::launcher_exists() {
        let distros = wsl::installed_distros();
        // An explicit `[wsl] distro` is the one the user asked for.
        if let Some(name) = wsl_distro {
            profiles.push(wsl(Some(name.to_string()), None));
        }
        for name in distros {
            if wsl_distro.is_some_and(|d| d.eq_ignore_ascii_case(&name)) {
                continue;
            }
            profiles.push(wsl(Some(name), None));
        }
    }
    if crate::winpath::resolve("pwsh.exe").is_ok() {
        profiles.push(native("pwsh", None, None, None));
    }
    profiles.push(native("powershell", None, None, None));
    profiles.push(native("cmd", None, None, None));
    profiles
}

/// The distribution of WSL that a shell runs in if its profile does not say.
#[cfg(windows)]
pub fn default_distro() -> Option<String> {
    wsl::default_distro()
}

/// A text from the part of the registry that belongs to the user.
#[cfg(windows)]
pub fn user_registry_string(key: &str, name: &str) -> Option<String> {
    wsl::reg_string(key, name)
}

/// Reading WSL's own registry keys is instant, unlike asking `wsl.exe -l`,
/// which starts the VM just to answer.
#[cfg(windows)]
mod wsl {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };

    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    /// A distro's `State` once it has finished installing.
    const STATE_INSTALLED: u32 = 1;

    pub fn launcher_exists() -> bool {
        crate::winpath::resolve("wsl.exe").is_ok()
    }

    /// Names of the installed distros, the default one first.
    pub fn installed_distros() -> Vec<String> {
        let default = reg_string(LXSS, "DefaultDistribution");
        let mut names = Vec::new();
        for guid in subkeys(LXSS) {
            let key = format!("{LXSS}\\{guid}");
            if reg_dword(&key, "State") != Some(STATE_INSTALLED) {
                continue;
            }
            let Some(name) = reg_string(&key, "DistributionName") else { continue };
            if default.as_deref() == Some(guid.as_str()) {
                names.insert(0, name);
            } else {
                names.push(name);
            }
        }
        names
    }

    pub fn default_distro() -> Option<String> {
        let guid = reg_string(LXSS, "DefaultDistribution")?;
        reg_string(&format!("{LXSS}\\{guid}"), "DistributionName")
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn subkeys(path: &str) -> Vec<String> {
        let mut key: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, KEY_READ, &mut key)
        };
        if rc != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut out = Vec::new();
        // Key names are capped at 255 characters plus the terminator.
        let mut name = [0u16; 256];
        for index in 0.. {
            let mut len = name.len() as u32;
            let rc = unsafe {
                RegEnumKeyExW(
                    key,
                    index,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if rc != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        unsafe { RegCloseKey(key) };
        out
    }

    pub fn reg_string(path: &str, value: &str) -> Option<String> {
        let (path, value) = (wide(path), wide(value));
        let mut bytes: u32 = 0;
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if rc != ERROR_SUCCESS || bytes < 2 {
            return None;
        }
        let mut buf = vec![0u16; bytes as usize / 2 + 1];
        let mut bytes = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        // The returned size counts the terminator.
        let chars = (bytes as usize / 2).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..chars]))
    }

    fn reg_dword(path: &str, value: &str) -> Option<u32> {
        let (path, value) = (wide(path), wide(value));
        let mut data: u32 = 0;
        let mut bytes = size_of::<u32>() as u32;
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut data).cast(),
                &mut bytes,
            )
        };
        (rc == ERROR_SUCCESS).then_some(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProfileCfg;

    #[test]
    fn a_shell_is_found_again_in_the_list_of_a_later_yagura() {
        let native = |name: &str, program: &str, args: &[&str]| {
            let args = args.iter().map(|arg| arg.to_string()).collect();
            Arc::new(Profile { name: name.into(), kind: Kind::Native { program: program.into(), args } })
        };
        let wsl = |name: &str, distro: Option<&str>| {
            Arc::new(Profile { name: name.into(), kind: Kind::Wsl { distro: distro.map(Into::into) } })
        };
        let list = [
            wsl("Ubuntu", Some("Ubuntu")),
            native("PS7", "pwsh.exe", &["-NoLogo"]),
            native("PS7 plain", "pwsh.exe", &["-NoProfile"]),
            native("cmd", "cmd.exe", &[]),
            wsl("WSL", None),
        ];
        for profile in &list {
            assert_eq!(find_marked(&list, &profile.mark().unwrap()).as_ref(), Some(profile));
        }
        let found = |profile: Arc<Profile>| find_marked(&list, &profile.mark().unwrap());
        // Other arguments, another name, or the distro spelled in another way.
        assert_eq!(found(native("PS7", "pwsh.exe", &["-x"])).as_ref(), Some(&list[1]));
        assert_eq!(found(native("Prompt", "cmd.exe", &[])).as_ref(), Some(&list[3]));
        assert_eq!(found(wsl("Work", Some("ubuntu"))).as_ref(), Some(&list[0]));
        // Which of the two that was, nobody knows. And nothing is started that is not in
        // the list.
        assert_eq!(found(native("PS", "pwsh.exe", &[])), None);
        assert_eq!(found(native("PS7", r"C:\evil.exe", &[])), None);
        assert_eq!(found(wsl("Debian", Some("Debian"))), None);
        assert_eq!(found(native("Ubuntu", "ubuntu.exe", &[])), None);
        // On unix there is only one, and nothing to write down.
        #[cfg(unix)]
        assert_eq!(Profile { name: "shell".into(), kind: Kind::Login }.mark(), None);
    }

    fn cfg(profiles: Vec<ProfileCfg>) -> ShellCfg {
        ShellCfg { profiles }
    }

    fn entry(program: &str) -> ProfileCfg {
        ProfileCfg {
            name: None,
            program: program.into(),
            args: None,
            distro: None,
            sync_cwd: Some(false),
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_offers_the_login_shell() {
        let profiles = resolve(&ShellCfg::default(), None);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].kind, Kind::Login);
    }

    /// Whatever happens to the list, a split runs the shell of its pane.
    #[test]
    fn a_pane_keeps_its_shell_when_the_list_changes() {
        let list = |entries: Vec<ProfileCfg>| -> Vec<Arc<Profile>> {
            configured(&cfg(entries)).into_iter().map(Arc::new).collect()
        };
        let named = |name: &str, program: &str, args: &[&str]| ProfileCfg {
            name: Some(name.into()),
            args: Some(args.iter().map(|arg| arg.to_string()).collect()),
            ..entry(program)
        };
        let ubuntu = || ProfileCfg { distro: Some("Ubuntu".into()), ..entry("wsl") };
        let debian = || ProfileCfg { distro: Some("Debian".into()), ..entry("wsl") };
        let old = list(vec![ubuntu(), debian(), named("PS7", "pwsh", &["-NoLogo"]), entry("cmd")]);
        let [ubuntu_pane, debian_pane, ps7_pane, cmd_pane] = &old[..] else { panic!() };

        // Reordered.
        let new = list(vec![entry("cmd"), named("PS7", "pwsh", &["-NoLogo"]), debian(), ubuntu()]);
        for pane in &old {
            assert_eq!(find(&new, pane), *pane);
        }
        // Renamed, given other arguments, removed.
        let new = list(vec![
            ProfileCfg { name: Some("Work".into()), ..ubuntu() },
            named("PS7", "pwsh", &["-NoProfile"]),
        ]);
        assert_eq!(find(&new, ubuntu_pane), new[0]);
        assert_eq!(find(&new, ps7_pane), new[1]);
        assert_eq!(find(&new, debian_pane), *debian_pane);
        assert_eq!(find(&new, cmd_pane), *cmd_pane);
        // The name went to another shell, or to two of them.
        for new in [
            list(vec![named("PS7", "cmd", &[]), ProfileCfg { name: Some("PS7".into()), ..debian() }]),
            list(vec![named("PS7", "pwsh", &["-a"]), named("PS7", "pwsh", &["-b"])]),
        ] {
            assert_eq!(find(&new, ps7_pane), *ps7_pane);
        }
        let new = list(vec![ProfileCfg { name: Some("Ubuntu".into()), ..debian() }]);
        assert_eq!(find(&new, ubuntu_pane), *ubuntu_pane);
    }

    #[test]
    fn wsl_and_native_profiles_coexist() {
        let profiles = configured(&cfg(vec![
            ProfileCfg {
                name: None,
                program: "wsl".into(),
                args: None,
                distro: Some("Ubuntu".into()),
                sync_cwd: None,
            },
            entry("pwsh"),
        ]));
        assert_eq!(profiles[0].name, "Ubuntu");
        assert_eq!(profiles[0].kind, Kind::Wsl { distro: Some("Ubuntu".into()) });
        assert_eq!(profiles[1].name, "PowerShell");
        assert_eq!(
            profiles[1].kind,
            Kind::Native { program: "pwsh.exe".into(), args: vec!["-NoLogo".into()] }
        );
    }

    #[test]
    fn each_distro_is_its_own_filesystem() {
        let distro = |name: &str| ProfileCfg {
            name: None,
            program: "wsl".into(),
            args: None,
            distro: Some(name.into()),
            sync_cwd: None,
        };
        let profiles = configured(&cfg(vec![
            distro("Ubuntu"),
            distro("ubuntu"),
            distro("Debian"),
            entry("pwsh"),
            entry("cmd"),
        ]));
        let fs: Vec<Fs> = profiles.iter().map(Profile::fs).collect();
        assert_eq!(fs[0], fs[1], "distro names are case-insensitive");
        assert_ne!(fs[0], fs[2]);
        assert_ne!(fs[0], fs[3]);
        assert_eq!(fs[3], fs[4], "native shells share the host's");
        assert_eq!(fs[3], Fs::Host);
    }

    #[test]
    fn a_bare_wsl_entry_means_the_default_distro() {
        let profiles = configured(&cfg(vec![entry("WSL")]));
        assert_eq!(profiles[0].name, "WSL");
        assert_eq!(profiles[0].kind, Kind::Wsl { distro: None });
    }

    #[test]
    fn names_args_and_paths_can_be_overridden() {
        let profiles = configured(&cfg(vec![ProfileCfg {
            name: Some("PS7".into()),
            program: r"C:\Program Files\PowerShell\7\pwsh.exe".into(),
            args: Some(vec!["-NoProfile".into()]),
            distro: None,
            sync_cwd: Some(false),
        }]));
        assert_eq!(profiles[0].name, "PS7");
        assert_eq!(
            profiles[0].kind,
            Kind::Native {
                program: r"C:\Program Files\PowerShell\7\pwsh.exe".into(),
                args: vec!["-NoProfile".into()],
            }
        );
    }

    /// -EncodedCommand travels as one bare token, so PowerShell's own quoting
    /// rules never get a chance to mangle the bootstrap.
    #[test]
    fn powershell_gets_a_cwd_sync_bootstrap() {
        let profiles = configured(&cfg(vec![ProfileCfg {
            name: None,
            program: "pwsh".into(),
            args: None,
            distro: None,
            sync_cwd: None,
        }]));
        let Kind::Native { args, .. } = &profiles[0].kind else { panic!("native profile") };
        assert_eq!(args[..3], ["-NoLogo", "-NoExit", "-EncodedCommand"]);
        assert_eq!(args.len(), 4);
        assert!(!args[3].contains([' ', '"', '\'']), "must need no escaping: {}", args[3]);
        assert_eq!(base64(&utf16le("cd")), "YwBkAA==");
    }

    #[test]
    fn cmd_and_opted_out_shells_are_left_alone() {
        let profiles = configured(&cfg(vec![entry("cmd"), entry("pwsh")]));
        assert_eq!(profiles[0].kind, Kind::Native { program: "cmd.exe".into(), args: Vec::new() });
        assert_eq!(
            profiles[1].kind,
            Kind::Native { program: "pwsh.exe".into(), args: vec!["-NoLogo".into()] }
        );
    }

    #[test]
    fn base64_pads_every_chunk_length() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn explicitly_empty_args_are_kept() {
        let profiles = configured(&cfg(vec![ProfileCfg {
            name: None,
            program: "cmd".into(),
            args: Some(Vec::new()),
            distro: None,
            sync_cwd: None,
        }]));
        assert_eq!(profiles[0].name, "Command Prompt");
        assert_eq!(profiles[0].kind, Kind::Native { program: "cmd.exe".into(), args: Vec::new() });
    }
}
