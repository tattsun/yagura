//! Downloads the files of a release, with the `curl` that macOS and Windows come
//! with. That is the same code on both, it uses the certificates of the system, and
//! what a server sends is taken apart in another process than yagura.
//!
//! GitHub sees an address and which file is asked for, and nothing that tells one
//! yagura from another: no version, no system, no cookie.
//!
//! Nothing that somebody has set up for their own `curl` counts here, except for a
//! proxy, without which there may be no way out: `curl` neither reads its
//! configuration file nor gets any other variable of the environment. And the
//! addresses are not a setting. Whoever could change one could keep a new version from
//! somebody, though not bring in a wrong one: that is up to the signature.

use std::ffi::OsString;
use std::io::{self, Read};
use std::process::{Command, Stdio};

use super::Failure;

/// What `curl` ends with if there is more than `--max-filesize`.
const TOO_LARGE: i32 = 63;

/// Where the releases are.
pub struct Server {
    pub releases: String,
    /// The only protocol that is used, also when the server refers to another address.
    pub protocol: &'static str,
}

impl Server {
    pub fn github() -> Self {
        Self {
            releases: "https://github.com/tattsun/yagura/releases".into(),
            protocol: "https",
        }
    }

    /// `/latest/` leads to the latest release, so nobody has to ask for its version
    /// first. This is not the API of GitHub, which only answers so many times an hour.
    pub fn list(&self) -> String {
        format!("{}/latest/download/yagura-update.txt", self.releases)
    }

    pub fn file(&self, version: super::Version, name: &str) -> String {
        format!("{}/download/v{version}/{name}", self.releases)
    }

    /// Hands on what is at `url`, piece by piece, for at most `limit` bytes and
    /// `seconds`. If this fails, what has come so far is of no use.
    pub fn fetch(
        &self,
        url: &str,
        limit: u64,
        seconds: u32,
        take: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(), Failure> {
        let curl = self.curl(url, limit, seconds, |name| std::env::var_os(name));
        let mut curl = curl.ok_or(Failure::Network)?.spawn().map_err(|_| Failure::Network)?;
        let result = hand_on(curl.stdout.take().unwrap(), limit, take);
        if result.is_err() {
            let _ = curl.kill();
        }
        let status = curl.wait().map_err(|_| Failure::Network)?;
        result?;
        match status.code() {
            Some(0) => Ok(()),
            Some(TOO_LARGE) => Err(Failure::Damaged),
            _ => Err(Failure::Network),
        }
    }

    /// The command that does it, with what it needs from the environment of yagura.
    pub fn curl(
        &self,
        url: &str,
        limit: u64,
        seconds: u32,
        variable: impl Fn(&str) -> Option<OsString>,
    ) -> Option<Command> {
        let mut curl = system_curl()?;
        // Has to be the first one: no configuration file.
        curl.arg("--disable");
        curl.args(["--silent", "--fail", "--globoff", "--tlsv1.2", "--user-agent", "yagura"]);
        let protocol = format!("={}", self.protocol);
        curl.args(["--proto", &protocol, "--proto-redir", &protocol]);
        curl.args(["--location", "--max-redirs", "3", "--connect-timeout", "20"]);
        curl.args(["--max-time", &seconds.to_string(), "--max-filesize", &limit.to_string()]);
        curl.args(["--url", url]);
        for name in ["https_proxy", "all_proxy", "no_proxy"] {
            for name in [name.to_string(), name.to_uppercase()] {
                if let Some(value) = variable(&name) {
                    curl.env(name, value);
                }
            }
        }
        curl.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        Some(curl)
    }
}

/// Counts for itself: an older `curl` lets everything through if the server does not say
/// how much there is.
pub fn hand_on(
    mut from: impl Read,
    limit: u64,
    mut take: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<(), Failure> {
    let mut buffer = [0; 1 << 16];
    let mut left = limit;
    loop {
        match from.read(&mut buffer).map_err(|_| Failure::Network)? {
            0 => return Ok(()),
            len if len as u64 > left => return Err(Failure::Damaged),
            len => {
                left -= len as u64;
                take(&buffer[..len])?;
            }
        }
    }
}

/// Never the one that is found in PATH, and without the environment of yagura.
#[cfg(not(windows))]
fn system_curl() -> Option<Command> {
    let mut curl = Command::new("/usr/bin/curl");
    curl.env_clear().current_dir("/");
    Some(curl)
}

#[cfg(windows)]
fn system_curl() -> Option<Command> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let system = std::path::PathBuf::from(crate::winpath::system_dir()?);
    let mut curl = Command::new(system.join("curl.exe"));
    // Without this one there is no network.
    curl.env_clear().env("SystemRoot", system.parent()?);
    curl.current_dir(system).creation_flags(CREATE_NO_WINDOW);
    Some(curl)
}
