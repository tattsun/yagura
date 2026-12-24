//! Diagnostics that have to outlive a console-less GUI build: the Windows exe
//! is a `windows_subsystem = "windows"` app, so stderr goes nowhere there.
//! Each line also goes to `yagura.log` (see [`log_path`]), tagged with the
//! pid since several windows may share the file.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// The log starts over once it grows past this, rather than growing forever.
const MAX_LOG_BYTES: u64 = 1 << 20;

pub fn log(msg: impl std::fmt::Display) {
    let line = format!("{} [yagura {}] {msg}", utc_now(), std::process::id());
    eprintln!("{line}");
    let Some(path) = log_path() else { return };
    let too_big = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES);
    let mut options = OpenOptions::new();
    if too_big {
        options.write(true).truncate(true);
    } else {
        options.append(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    if let Ok(mut file) = options.create(true).open(&path) {
        let _ = writeln!(file, "{line}");
    }
}

/// A directory only this user can write to, so nobody else can plant a
/// symlink at the fixed file name: %TEMP% on Windows (per-user), the user's
/// Logs folder on macOS, and the XDG state dir elsewhere, where the temp dir
/// is the shared /tmp.
fn log_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let dir = std::env::temp_dir();
    #[cfg(target_os = "macos")]
    let dir = PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs");
    #[cfg(not(any(windows, target_os = "macos")))]
    let dir = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?
        .join("yagura");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("yagura.log"))
}

/// Send panic messages to the log too: without a console, a panic would
/// otherwise just make the window vanish without a word.
pub fn log_panics() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log(format!("panic: {info}"));
        default_hook(info);
    }));
}

/// "YYYY-MM-DD HH:MM:SSZ" for the current time, without a date crate.
fn utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    let t = secs % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        t / 3600,
        t / 60 % 60,
        t % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's
/// `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::civil_from_days;

    #[test]
    fn converts_days_to_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(20_088), (2024, 12, 31));
    }
}
