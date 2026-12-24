//! The few things that differ between operating systems.

use std::{
    io,
    process::{Child, Command},
    time::SystemTime,
};

use camino::{Utf8Path, Utf8PathBuf};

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

/// Engines for WebAssembly know only absolute paths with forward slashes, and TeX
/// separates the paths in a list by colons. There `C:\\texlive` is `/drive-c/texlive`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn to_guest(path: &Utf8Path) -> String {
    if !cfg!(windows) {
        return path.to_string();
    }
    drive_to_guest(path.as_str())
}

/// The path on this system that an engine for WebAssembly means.
pub fn to_host(path: &str) -> Utf8PathBuf {
    if !cfg!(windows) {
        return path.into();
    }
    drive_to_host(path).into()
}

/// The path without its drive. Engines for WebAssembly understand it, and also programs that run in
/// a folder on the same drive.
pub fn without_drive(path: &Utf8Path) -> String {
    if !cfg!(windows) {
        return path.to_string();
    }
    let path = drive_to_guest(path.as_str());
    match path.split_at_checked(DRIVE.len() + 1) {
        Some((drive, rest)) if drive.starts_with(DRIVE) => rest.to_owned(),
        _ => path,
    }
}

/// `path` with the drive of `root` if it has none. Both have the form that engines for WebAssembly use.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn with_drive_of(root: &str, path: String) -> String {
    match root.split_at_checked(DRIVE.len() + 1) {
        Some((drive, _)) if drive.starts_with(DRIVE) && !path.starts_with(DRIVE) => {
            format!("{drive}{path}")
        }
        _ => path,
    }
}

const DRIVE: &str = "/drive-";

fn drive_to_guest(path: &str) -> String {
    let path = path.replace('\\', "/");
    match path.split_once(':') {
        Some((drive, rest)) if drive.len() == 1 => {
            format!("{DRIVE}{}{rest}", drive.to_ascii_lowercase())
        }
        _ => path,
    }
}

fn drive_to_host(path: &str) -> String {
    let Some((drive, rest)) = path
        .strip_prefix(DRIVE)
        .and_then(|path| path.split_at_checked(1))
    else {
        return path.to_owned();
    };
    let rest = if rest.is_empty() { "/" } else { rest };
    format!("{}:{rest}", drive.to_ascii_uppercase())
}

#[cfg(unix)]
pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};

/// Stops a process, and the programs that it has started if it leads a group.
#[cfg(unix)]
pub fn kill(pid: i32) {
    if let Some(pid) = rustix::process::Pid::from_raw(pid) {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
}

/// Starts `command` so that [`stop`] also reaches the programs that it starts.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    command.spawn()
}

pub fn stop(child: &mut Child) {
    #[cfg(unix)]
    kill(child.id() as i32);
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .output();
    let _ = child.kill();
    let _ = child.wait();
}

/// Memory of a process on Linux in bytes: all of it with shared pages split between
/// their users, and the part that nobody shares.
#[cfg(unix)]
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

/// The size of the main memory in bytes, if the system tells.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn main_memory() -> Option<u64> {
    let summary = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = summary
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kilobytes = line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?;
    Some(kilobytes * 1024)
}

/// The size of the main memory in bytes, if the system tells.
#[cfg(target_os = "macos")]
pub fn main_memory() -> Option<u64> {
    let (mut bytes, mut length) = (0u64, size_of::<u64>());
    // SAFETY: the name ends with a zero, and the result has the size that is passed with it.
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && bytes > 0).then_some(bytes)
}

/// The size of the main memory in bytes, if the system tells.
#[cfg(windows)]
pub fn main_memory() -> Option<u64> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetPhysicallyInstalledSystemMemory(kilobytes: *mut u64) -> i32;
    }
    let mut kilobytes = 0;
    // SAFETY: the function writes one number to a live value.
    let known = unsafe { GetPhysicallyInstalledSystemMemory(&mut kilobytes) } != 0;
    (known && kilobytes > 0).then_some(kilobytes * 1024)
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

    #[test]
    fn drives_are_folders_for_the_engine() {
        assert_eq!(drive_to_guest(r"C:\texlive\2026"), "/drive-c/texlive/2026");
        assert_eq!(drive_to_host("/drive-c/texlive/2026"), "C:/texlive/2026");
        assert_eq!(drive_to_host("/drive-c"), "C:/");
        assert_eq!(drive_to_host("/tmp"), "/tmp");
        assert_eq!(drive_to_host("/drive-"), "/drive-");
    }

    #[test]
    fn paths_without_a_drive_are_on_that_of_the_project() {
        let on_drive = |path: &str| with_drive_of("/drive-d/project", path.to_owned());
        assert_eq!(on_drive("/pictures/1.pdf"), "/drive-d/pictures/1.pdf");
        assert_eq!(on_drive("/drive-c/a.sty"), "/drive-c/a.sty");
        assert_eq!(with_drive_of("/project", "/a.pdf".into()), "/a.pdf");
        let path = if cfg!(windows) {
            r"D:\pictures\1.pdf"
        } else {
            "/pictures/1.pdf"
        };
        assert_eq!(without_drive(path.into()), "/pictures/1.pdf");
    }

    #[test]
    fn the_main_memory_is_known() {
        assert!(main_memory().is_some_and(|bytes| bytes > 1 << 28));
    }
}
