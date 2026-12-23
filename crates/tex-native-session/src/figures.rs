//! Figures that xdvipdfmx has converted, for its next runs.
//!
//! xdvipdfmx can keep them itself, but it finds them by their names. A run that is stopped may leave
//! half of one behind, and a draft may be converted at the same time. So each run has its own folder,
//! and only runs that succeed give something back.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

/// Longer than any session, in hours.
pub const LIFE: &str = "87600";

#[derive(Debug, Clone)]
pub struct Converted {
    directory: PathBuf,
}

/// The folder of one run.
pub struct Lent {
    kept: PathBuf,
    folder: tempfile::TempDir,
}

impl Converted {
    /// Keeps figures in a new folder.
    pub fn new(directory: PathBuf) -> io::Result<Self> {
        fs::create_dir(&directory)?;
        Ok(Self { directory })
    }

    /// Figures that a run can use and add to. It converts those again that are newer.
    pub fn lend(&self) -> io::Result<Lent> {
        let folder = tempfile::Builder::new()
            .prefix("converting-")
            .tempdir_in(self.directory.parent().unwrap_or(&self.directory))?;
        copy_files(&self.directory, folder.path())?;
        Ok(Lent {
            kept: self.directory.clone(),
            folder,
        })
    }
}

impl Lent {
    /// Tells xdvipdfmx where they are.
    pub fn show(&self, converter: &mut Command) {
        converter
            .env("TMPDIR", self.folder.path())
            .args(["-I", LIFE]);
    }

    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    pub fn give_back(self) -> io::Result<()> {
        for entry in self.folder.path().read_dir()? {
            let entry = entry?;
            let kept = self.kept.join(entry.file_name());
            let is_new = match (entry.metadata()?.modified(), fs::metadata(&kept)) {
                (Ok(new), Ok(old)) => old.modified()? < new,
                _ => true,
            };
            let made_from_figure = entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(b"dvipdfm-x.");
            if made_from_figure && is_new {
                fs::rename(entry.path(), kept)?;
            }
        }
        Ok(())
    }
}

/// The dates tell whether a figure is newer.
fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
    for entry in from.read_dir()? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let modified = entry.metadata()?.modified()?;
        fs::copy(entry.path(), &target)?;
        let copy = fs::File::options().write(true).open(&target)?;
        copy.set_modified(modified)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_runs_that_succeed_keep_figures() {
        let directory = tempfile::tempdir().unwrap();
        let converted = Converted::new(directory.path().join("figures")).unwrap();
        let names = |path: &Path| path.read_dir().unwrap().count();
        let run = |text: &str| {
            let lent = converted.lend().unwrap();
            let path = lent.folder.path().join("dvipdfm-x.0");
            let earlier = fs::read_to_string(&path).ok();
            fs::write(path, text).unwrap();
            fs::write(lent.folder.path().join("gs_1"), text).unwrap();
            (lent, earlier)
        };
        let (stopped, earlier) = run("half");
        assert_eq!(earlier, None);
        drop(stopped);
        let (lent, earlier) = run("whole");
        assert_eq!(earlier, None);
        lent.give_back().unwrap();
        assert_eq!(run("").1.as_deref(), Some("whole"));
        assert_eq!(names(&converted.directory), 1);
        assert_eq!(names(directory.path()), 1);
    }
}
