//! The few things that differ between operating systems.

use std::time::SystemTime;

use camino::Utf8PathBuf;

/// The moment `now` as if the local time zone were UTC, in seconds. TeX prints
/// `SOURCE_DATE_EPOCH` in UTC, so this makes `\today` the user's day.
pub fn local_seconds(now: SystemTime) -> u64 {
    let now = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let time = now as libc::time_t;
    // SAFETY: both pointers refer to live values of the right type, and an
    // all-zero `tm` is valid.
    let local = unsafe {
        let mut local = std::mem::zeroed::<libc::tm>();
        #[cfg(windows)]
        let known = libc::localtime_s(&mut local, &time) == 0;
        #[cfg(not(windows))]
        let known = !libc::localtime_r(&time, &mut local).is_null();
        if !known {
            return now;
        }
        local
    };
    // Days since 1970 of a date whose year starts in March.
    let month = i64::from(local.tm_mon) + 1;
    let year = i64::from(local.tm_year) + 1900 - i64::from(month <= 2);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + i64::from(local.tm_mday) - 1;
    let days =
        year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + day_of_year
            - 719_468;
    let seconds =
        i64::from(local.tm_hour) * 3600 + i64::from(local.tm_min) * 60 + i64::from(local.tm_sec);
    u64::try_from(days * 86_400 + seconds).unwrap_or(now)
}

/// Windows returns absolute paths in a form that other programs do not accept.
pub fn plain(path: Utf8PathBuf) -> Utf8PathBuf {
    match path.as_str().strip_prefix(r"\\?\") {
        Some(rest) if cfg!(windows) && rest.as_bytes().get(1) == Some(&b':') => rest.into(),
        _ => path,
    }
}

/// Paths in reports are shown to people and compared by the viewer, so they have
/// forward slashes everywhere.
pub fn slashes(path: Utf8PathBuf) -> Utf8PathBuf {
    if cfg!(windows) {
        path.as_str().replace('\\', "/").into()
    } else {
        path
    }
}

#[cfg(unix)]
pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};

#[cfg(unix)]
pub fn kill(pid: i32) {
    if let Some(pid) = rustix::process::Pid::from_raw(pid) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
}

/// Memory of a process in bytes: all of it with shared pages split between
/// their users, and the part that nobody shares.
pub fn memory(pid: i32) -> Option<(u64, u64)> {
    let summary = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    let field = |name: &str| {
        summary
            .lines()
            .find_map(|line| {
                line.strip_prefix(name)?
                    .strip_suffix("kB")?
                    .trim()
                    .parse()
                    .ok()
            })
            .map(|kilobytes: u64| kilobytes * 1024)
    };
    let private = field("Private_Clean:")? + field("Private_Dirty:")?;
    Some((field("Pss:")?, private))
}

/// The size of the main memory, if the system tells.
pub fn main_memory() -> Option<u64> {
    let summary = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = summary
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kilobytes = line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?;
    Some(kilobytes * 1024)
}

#[cfg(not(unix))]
pub use without_checkpoints::{Stream, kill};

/// Engines only connect where they can be checkpointed.
#[cfg(not(unix))]
mod without_checkpoints {
    use std::{
        io::{Error, ErrorKind, Read, Result, Write},
        time::Duration,
    };

    pub struct Stream(());

    impl Stream {
        pub fn set_read_timeout(&self, _timeout: Option<Duration>) -> Result<()> {
            Err(Error::from(ErrorKind::Unsupported))
        }

        pub fn connect(_path: impl AsRef<std::path::Path>) -> Result<Self> {
            Err(Error::from(ErrorKind::Unsupported))
        }

        pub fn try_clone(&self) -> Result<Self> {
            Err(Error::from(ErrorKind::Unsupported))
        }

        pub fn shutdown(&self, _how: std::net::Shutdown) -> Result<()> {
            Ok(())
        }
    }

    impl Read for Stream {
        fn read(&mut self, _buffer: &mut [u8]) -> Result<usize> {
            Err(Error::from(ErrorKind::Unsupported))
        }
    }

    impl Write for Stream {
        fn write(&mut self, _buffer: &[u8]) -> Result<usize> {
            Err(Error::from(ErrorKind::Unsupported))
        }

        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    pub fn kill(_pid: i32) {}
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn local_time_is_within_a_day_of_utc() {
        for days in [0, 58, 59, 60, 365, 789, 11_016, 20_000, 20_800] {
            let now = Duration::from_secs(days * 86_400 + 45_296);
            let local = local_seconds(SystemTime::UNIX_EPOCH + now);
            let offset = local.abs_diff(now.as_secs());
            assert!(offset <= 14 * 3600, "{offset} seconds on day {days}");
            assert_eq!(offset % 900, 0, "time zones differ by quarters of an hour");
        }
    }
}
