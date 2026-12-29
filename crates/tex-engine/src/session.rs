//! Repeated runs of one document while its files change.
//!
//! A [`Session`] keeps snapshots of the engine: one after each page and one after
//! a certain amount of work. When a file changes, the next run starts from the
//! last snapshot that has not read beyond the first difference. Files that the
//! document writes and reads again, such as `.aux` files, are treated in the same
//! way: a run is repeated until they do not change any more. Between two runs the
//! session makes the bibliographies and indexes that the document has asked for.
//!
//! A run also ends early: when it reaches a state from which the last complete run
//! went on in the same way, it takes over the rest. See [`crate::tail`].

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use crate::bibliography::Bibliographies;
use crate::constants::SPOTLESS;
use crate::host::{FileKind, Host, HostFile, ReadRecord, plain_name};
use crate::indexes::Indexes;
use crate::origin::OriginTable;
use crate::snapshot::Snapshot;
use crate::state::{Config, Engine, Halt};
use crate::tail;
use crate::tailfont::has_numbers_of;

type Files = Arc<Mutex<BTreeMap<String, Arc<[u8]>>>>;

/// Gives the files that the last run wrote precedence over those of the host.
struct WithWrittenFiles {
    host: Box<dyn Host + Send>,
    written: Files,
}

impl Host for WithWrittenFiles {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let plain = plain_name(name);
        let written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(data) = written.get(plain) {
            return Some(HostFile {
                path: plain.into(),
                data: data.clone(),
            });
        }
        drop(written);
        self.host.read(name, kind)
    }

    #[cfg(feature = "opentype")]
    fn find_font(
        &mut self,
        place: &tex_opentype::FontPlace,
        size: i32,
    ) -> Option<tex_opentype::FoundFont> {
        self.host.find_font(place, size)
    }

    fn modified(&mut self, name: &str) -> Option<i64> {
        self.host.modified(name)
    }

    fn elapsed_ticks(&mut self) -> Option<u64> {
        self.host.elapsed_ticks()
    }

    fn cancelled(&mut self) -> bool {
        self.host.cancelled()
    }
}

#[derive(Debug, Clone)]
pub struct SessionOptions {
    /// Commands of the main loop, macro calls included, between two snapshots.
    pub commands: u32,
    /// Snapshots to keep. If there are more, every other old one is dropped.
    pub snapshots: usize,
    /// Runs until the written files must have settled.
    pub passes: usize,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            commands: 1 << 16,
            snapshots: 256,
            passes: 5,
        }
    }
}

/// One run of the document, or of its changed part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    /// Pages taken over from earlier runs.
    pub reused_pages: usize,
    /// Pages of the document after this run.
    pub pages: usize,
    /// True if the run started from a snapshot.
    pub resumed: bool,
    /// Later pages that were taken over from the last complete run.
    pub kept_pages: usize,
    /// Why the last comparison with that run failed.
    pub mismatch: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    pub passes: Vec<Pass>,
    /// False if the written files still changed in the last pass.
    pub settled: bool,
    /// The host stopped the run. The session stays usable.
    pub cancelled: bool,
    /// `history` of the last run: 0 without errors, 1 with warnings, 2 with errors.
    pub history: i32,
}

pub struct Session {
    engine: Box<Engine>,
    first_line: String,
    options: SessionOptions,
    written: Files,
    /// Files that a run has written when there were none, and no run has written again.
    /// True if the last complete run has left the file alone.
    written_once: BTreeMap<String, bool>,
    bibliographies: Bibliographies,
    indexes: Indexes,
    /// The engine before the first line of the document.
    start: Snapshot,
    /// In the order in which the run reached them.
    snapshots: Vec<Snapshot>,
    /// So many of the first snapshots belong to the last complete run.
    complete: usize,
    /// The snapshots of that run after those.
    tail: Vec<Snapshot>,
    /// The end of that run.
    end: Option<Snapshot>,
}

impl Session {
    /// `format` is the contents of a format file and `first_line` what a user would
    /// type, usually the name of the main file. The engine needs a native stack of
    /// at least 64 MiB, so call this and `run` on a thread that has one.
    pub fn new(
        mut config: Config,
        format: Option<&[u8]>,
        host: Box<dyn Host + Send>,
        first_line: &str,
        options: SessionOptions,
    ) -> Result<Self, String> {
        config.stop_after_pages = true;
        config.stop_after_commands = options.commands;
        config.defer_pdf = true;
        let written = Files::default();
        let host: Box<dyn Host + Send> = Box::new(WithWrittenFiles {
            host,
            written: written.clone(),
        });
        let mut engine = match format {
            Some(data) => Engine::from_format(config, Some(host), data)?,
            None => Engine::initex(config, Some(host)),
        };
        let start = engine.snapshot();
        Ok(Self {
            engine,
            first_line: first_line.to_owned(),
            options,
            written,
            written_once: BTreeMap::new(),
            bibliographies: Bibliographies::default(),
            indexes: Indexes::default(),
            start,
            snapshots: Vec::new(),
            complete: 0,
            tail: Vec::new(),
            end: None,
        })
    }

    /// The engine after the last run, with the pages in `pdf.pages`.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    /// Gives a file that is not on disk to the document, as if an earlier run had
    /// written it: the `.bbl` file of a bibliography program, for example.
    pub fn provide(&mut self, name: &str, data: Arc<[u8]>) {
        self.written_once.remove(name);
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        written.insert(name.to_owned(), data);
    }

    pub(crate) fn bibliographies(&self) -> &Bibliographies {
        &self.bibliographies
    }

    /// The styles and databases of the bibliographies, and whether they were there.
    pub fn bibliography_sources(&self) -> impl Iterator<Item = (&str, FileKind, bool)> {
        self.bibliographies.sources()
    }

    pub(crate) fn indexes(&self) -> &Indexes {
        &self.indexes
    }

    /// The index styles requested outside the job, including missing ones.
    pub fn index_sources(&self) -> impl Iterator<Item = (&str, FileKind, bool)> {
        self.indexes.sources()
    }

    /// True if the last run has asked for the program Biber, which a session can not
    /// replace. Its result is for [`Self::provide`].
    pub fn needs_biber(&self) -> bool {
        let mut written = self.engine.outputs.keys();
        written.any(|name| tex_bibtex::uses_biber(&[name]))
    }

    /// Typesets the document again with the present contents of its files.
    /// `on_page` is called after each new page.
    pub fn run(&mut self, on_page: &mut dyn FnMut(&Engine)) -> Outcome {
        self.drop_leftovers();
        let mut outcome = Outcome::default();
        while outcome.passes.len() < self.options.passes.max(1) {
            let (pass, result) = self.pass(on_page);
            outcome.passes.push(pass);
            outcome.history = self.engine.history;
            if result == Err(Halt::Cancelled) {
                outcome.cancelled = true;
                break;
            }
            // Make TeX's outputs available to both tools before checking convergence.
            let changed = [self.keep_written_files(), self.make_auxiliary_files()];
            if changed == [false, false] {
                outcome.settled = true;
                break;
            }
        }
        outcome
    }

    fn pass(&mut self, on_page: &mut dyn FnMut(&Engine)) -> (Pass, Result<(), Halt>) {
        if self.engine.origins.is_worn_out() {
            self.engine.origins = OriginTable::default();
            self.snapshots.clear();
            self.tail.clear();
            (self.complete, self.end) = (0, None);
        }
        let mut files = self.last_usable_snapshot();
        let resumed = !self.snapshots.is_empty();
        let mut result = match self.snapshots.last() {
            Some(snapshot) => {
                self.engine.restore(snapshot);
                self.engine.take_new_contents(&files);
                Ok(true)
            }
            None => {
                self.engine.restore(&self.start);
                let line = self.first_line.as_bytes().to_vec();
                self.engine.term_in.push_front(line);
                let started = self.engine.start_job();
                self.engine.history = SPOTLESS;
                started
            }
        };
        let reused_pages = self.engine.pdf.pages.len();
        let mut pages = reused_pages;
        let mut pass = Pass {
            reused_pages,
            pages,
            resumed,
            kept_pages: 0,
            mismatch: None,
        };
        if result == Ok(true) {
            result = if resumed {
                self.engine.resume_main_control()
            } else {
                self.engine.main_control()
            }
            .map(|()| true);
            while result.is_ok() && self.engine.stop_requested {
                self.engine.stop_requested = false;
                self.keep_snapshot();
                if self.engine.pdf.pages.len() > pages {
                    pages = self.engine.pdf.pages.len();
                    on_page(&self.engine);
                    let taken_over = self.take_over_the_rest(&mut files);
                    pass.pages = self.engine.pdf.pages.len();
                    pass.kept_pages += pass.pages - pages;
                    pages = pass.pages;
                    match taken_over {
                        Ok(true) => return (pass, Ok(())),
                        Ok(false) => {}
                        Err(difference) => pass.mismatch = Some(difference),
                    }
                }
                result = self.engine.resume_main_control().map(|()| true);
            }
            if result.is_ok() {
                result = self.engine.final_cleanup().map(|()| true);
            }
        }
        let result = result.map(|_| ());
        if result != Err(Halt::Cancelled) {
            self.engine.end_job(result);
            self.end = Some(self.engine.snapshot());
            self.complete = self.snapshots.len();
            self.tail.clear();
        }
        pass.pages = self.engine.pdf.pages.len();
        (pass, result)
    }

    fn keep_snapshot(&mut self) {
        self.snapshots.push(self.engine.snapshot());
        self.thin_out();
    }

    fn thin_out(&mut self) {
        if self.snapshots.len() > self.options.snapshots.max(8) {
            // Edits are most likely near the last ones.
            let old = self.snapshots.len() * 3 / 4;
            let stays = |index: usize| index >= old || index % 2 == 1;
            let mut index = 0;
            self.snapshots.retain(|_| {
                index += 1;
                stays(index - 1)
            });
            self.complete = (0..self.complete).filter(|&index| stays(index)).count();
        }
    }

    /// Compares the last snapshot, taken after a new page, with that of the last
    /// complete run after the same page. If the rest of the run would be the same, ends
    /// this one with it and returns true. If only some more pages would be, goes to the
    /// end of the last one.
    fn take_over_the_rest(&mut self, files: &mut NewContents) -> Result<bool, &'static str> {
        let (Some(now), Some(end)) = (self.snapshots.last(), &mut self.end) else {
            return Ok(false);
        };
        let pages = now.page_count();
        let place = self.tail.partition_point(|old| old.page_count() < pages);
        let Some(before) = self.tail.get(place).filter(|old| old.page_count() == pages) else {
            return Ok(false);
        };
        let Some(host) = self.engine.host.0.as_mut() else {
            return Ok(false);
        };
        let mut present = |record: &ReadRecord| files.get(record, host.as_mut());
        let later = &self.tail[place + 1..];
        let mut junction = tail::compare(now, before, later, end, &mut present)?;
        let whole = junction.is_whole();
        let after = place + 1 + junction.usable();
        if !whole && self.tail[after - 1].page_count() == pages {
            return Err("file read soon");
        }
        let origins = &mut self.engine.origins;
        let renumbers = junction.renumbers_fonts();
        let mut first = place + 1;
        if renumbers {
            // The next comparison needs states with the same numbers, so the earlier run
            // takes over at once.
            self.snapshots.pop();
            first = place;
        }
        let mut taken: Vec<Snapshot> = self.tail.drain(..after).skip(first).collect();
        for later in &mut taken {
            junction.carry_over(later, origins, &mut present);
        }
        if whole {
            junction.carry_over(end, origins, &mut present);
        }
        let last = if whole { Some(&*end) } else { taken.last() };
        if let Some(last) = last {
            if renumbers {
                self.snapshots.retain(|state| has_numbers_of(state, last));
            }
            self.engine.restore(last);
        }
        self.snapshots.append(&mut taken);
        if whole {
            self.complete = self.snapshots.len();
        } else if renumbers {
            self.tail.clear();
            (self.complete, self.end) = (0, None);
        }
        self.thin_out();
        Ok(whole)
    }

    /// Drops the snapshots that have read something that is different now. Returns
    /// the present contents of the files that the remaining ones have read.
    fn last_usable_snapshot(&mut self) -> NewContents {
        let mut files = NewContents::default();
        let Some(host) = self.engine.host.0.as_mut() else {
            return files;
        };
        // A later snapshot has read at least as much as an earlier one.
        let (mut low, mut high) = (0, self.snapshots.len());
        while low < high {
            let middle = (low + high) / 2;
            let records = self.snapshots[middle].reads();
            // Reads of an external clock cannot be replayed on the next pass.
            if !self.snapshots[middle].rest.pdf.timer.external
                && records.iter().all(|record| {
                    let now = files.get(record, host.as_mut());
                    record.is_still_valid(now.as_ref())
                })
            {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let mut dropped = self.snapshots.split_off(low);
        if low < self.complete {
            dropped.truncate(self.complete - low);
            dropped.append(&mut self.tail);
            self.tail = dropped;
            self.complete = low;
        }
        files
    }

    /// Makes the files of this run visible to the next one. True if the document
    /// has read one of them with other contents.
    fn keep_written_files(&mut self) -> bool {
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = false;
        for record in &self.engine.reads {
            if let Some(data) = self.engine.outputs.get(plain_name(&record.name)) {
                changed |= !record.is_still_valid(Some(data));
            }
        }
        for left_alone in self.written_once.values_mut() {
            *left_alone = true;
        }
        for (name, data) in &self.engine.outputs {
            match written.insert(name.clone(), data.clone()) {
                None => self.written_once.insert(name.clone(), false),
                Some(_) => self.written_once.remove(name),
            };
        }
        changed
    }

    /// Runs BibTeX and MakeIndex. True if the document has read another result.
    fn make_auxiliary_files(&mut self) -> bool {
        let Some(host) = self.engine.host.0.as_mut() else {
            return false;
        };
        let asked: Vec<&str> = self.engine.reads.iter().map(|read| &*read.name).collect();
        let written: Vec<&str> = self.engine.outputs.keys().map(String::as_str).collect();
        let files = &self.written;
        let mut is_own = |name: &str, host: &mut dyn Host| {
            let lock = || files.lock().unwrap_or_else(PoisonError::into_inner);
            let made = lock().remove(name);
            let found = host.read(name, FileKind::Tex).is_some();
            if let Some(made) = made {
                lock().insert(name.to_owned(), made);
            }
            found
        };
        let bibliographies = &mut self.bibliographies;
        let mut changes = bibliographies.update(&asked, &written, host.as_mut(), &mut is_own);
        changes.extend(self.indexes.update(
            &asked,
            &self.engine.outputs,
            &self.engine.log_file,
            host.as_mut(),
        ));
        let mut changed = false;
        for (name, data) in changes {
            let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
            match data {
                Some(data) => written.insert(name.clone(), data),
                None => written.remove(&name),
            };
            drop(written);
            let now = host.read(&name, FileKind::Tex).map(|file| file.data);
            let mut reads = self.engine.reads.iter();
            changed |= reads.any(|record| {
                plain_name(&record.name) == name && !record.is_still_valid(now.as_ref())
            });
        }
        changed
    }

    /// Some documents write a file only if there is none, for example with the
    /// `filecontents` environment of LaTeX. A run that comes to this place again must
    /// not find what an older text has written there. Other files are written by every
    /// run, and stay when one does not do so because of `\nofiles` or `\includeonly`.
    fn drop_leftovers(&mut self) {
        if !self.written_once.values().any(|&left_alone| left_alone) {
            return;
        }
        self.last_usable_snapshot();
        let reads = self.snapshots.last().map_or(&[][..], Snapshot::reads);
        let seen: HashSet<&str> = reads
            .iter()
            .map(|record| plain_name(&record.name))
            .collect();
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        self.written_once.retain(|name, left_alone| {
            let stays = !*left_alone || seen.contains(name.as_str());
            if !stays {
                written.remove(name);
            }
            stays
        });
    }
}

/// Present contents of the files that a run has asked for.
#[derive(Default)]
struct NewContents(BTreeMap<(String, FileKind), Option<Arc<[u8]>>>);

impl NewContents {
    fn get(&mut self, record: &ReadRecord, host: &mut dyn Host) -> Option<Arc<[u8]>> {
        let key = (record.name.clone(), record.kind);
        self.0
            .entry(key)
            .or_insert_with(|| host.read(&record.name, record.kind).map(|file| file.data))
            .clone()
    }
}

impl Engine {
    /// Replaces the contents of all files that were read. What the engine has seen of
    /// them must be the same.
    fn take_new_contents(&mut self, files: &NewContents) {
        let mut reads = std::mem::take(&mut self.reads);
        for (index, record) in reads.iter_mut().enumerate() {
            let key = (record.name.clone(), record.kind);
            let (Some(Some(new)), Some(old)) = (files.0.get(&key), &record.data) else {
                continue;
            };
            if Arc::ptr_eq(new, old) {
                continue;
            }
            for file in self
                .input_file
                .iter_mut()
                .chain(self.read_file.iter_mut())
                .flatten()
            {
                if file.record == Some(index) {
                    file.data = new.clone();
                    if file.org_base != 0 {
                        file.org_base = self.origins.open(&file.path, new);
                    }
                }
            }
            record.data = Some(new.clone());
        }
        self.reads = reads;
    }
}

#[cfg(all(test, feature = "opentype"))]
#[path = "../../tex-opentype/tests/support/font.rs"]
mod test_font;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{ERROR_MESSAGE_ISSUED, WARNING_ISSUED};
    use crate::random::Random;

    #[derive(Clone, Default)]
    struct Shared {
        files: Files,
        reads_until_cancel: Arc<Mutex<Option<u32>>>,
    }

    impl Shared {
        fn set(&self, name: &str, text: &str) {
            let mut files = self.files.lock().unwrap();
            files.insert(name.to_owned(), Arc::from(text.as_bytes()));
        }
    }

    impl Host for Shared {
        fn read(&mut self, name: &str, _: FileKind) -> Option<HostFile> {
            let data = self.files.lock().unwrap().get(name)?.clone();
            let path = name.into();
            Some(HostFile { path, data })
        }

        fn cancelled(&mut self) -> bool {
            let mut left = self.reads_until_cancel.lock().unwrap();
            match left.as_mut() {
                Some(0) => true,
                Some(left) => {
                    *left -= 1;
                    false
                }
                None => false,
            }
        }
    }

    /// Paragraphs of bars, page numbers from an auxiliary file, a part in a file of
    /// its own.
    const SETUP: &str = r"\catcode`\{=1 \catcode`\}=2 \catcode`\#=6 \pdfoutput=1
\vsize=50pt \hsize=100pt \maxdepth=2pt \topskip=5pt \parfillskip=0pt plus 1fil
\baselineskip=6pt \hbadness=10000 \vbadness=10000 \pretolerance=10000 \pdfhorigin=0pt \pdfvorigin=0pt
\newlinechar=`\^^J \output={\global\advance\count0 by 1 \shipout\box255 }
\def\bars #1 {\count1=#1 \loop}
\def\loop{\ifnum\count1>0 \vrule height 4pt width \count1 sp\hskip 3pt plus 1pt minus 1pt
  \advance\count1 by -1 \expandafter\loop\fi}
\def\label#1{\write1{\def\string\page#1{\the\count0}}}
\def\ref#1{\csname page#1\endcsname}
\openin2=main.aux \ifeof2 \else \closein2 \input main.aux \fi
\immediate\openout1=main.aux
\def\page#1{\vrule width #1pt}
";

    fn document(paragraphs: &[u32]) -> String {
        let mut text = SETUP.to_owned();
        for (index, bars) in paragraphs.iter().enumerate() {
            text += &format!(
                "\\bars {bars} \\label{{{}}}\n\n",
                char::from(b'a' + (index % 26) as u8)
            );
            if index % 5 == 2 {
                text += "\\setbox1=\\hbox{\\ref{z}}\\hrule width \\wd1 \\relax\n";
            }
            if index == 7 {
                text += "\\input part \n";
            }
        }
        text + "\\vfill\\eject\\immediate\\closeout1 \\end\n"
    }

    fn session(host: &Shared) -> Session {
        session_with_width(host, Config::default().max_print_line)
    }

    fn session_with_width(host: &Shared, max_print_line: i32) -> Session {
        let options = SessionOptions {
            commands: 200,
            snapshots: 30,
            passes: 6,
        };
        let config = Config {
            max_print_line,
            ..Config::default()
        };
        Session::new(config, None, Box::new(host.clone()), "main.tex", options).unwrap()
    }

    /// Runs need a larger stack than the test thread has.
    fn with_stack(test: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(test)
            .unwrap()
            .join()
            .unwrap();
    }

    fn assert_same(session: &Session, clean: &Session, what: &str) {
        let (a, b) = (session.engine(), clean.engine());
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        assert_eq!(text(&a.log_file), text(&b.log_file), "transcript: {what}");
        assert_eq!(a.pdf.pages.len(), b.pdf.pages.len(), "pages: {what}");
        for (index, (one, two)) in a.pdf.pages.iter().zip(b.pdf.pages.iter()).enumerate() {
            let positions = |engine: &Engine, page: &crate::pdf::page::Page| {
                let mut ops = page.ops.clone();
                let mut places = Vec::new();
                for op in &mut ops {
                    use crate::pdf::page::PageOp;
                    if let PageOp::Rule { origin, .. } | PageOp::Object { origin, .. } = op {
                        let place = engine.origins.resolve(std::mem::take(origin));
                        places.push(place.map(|(file, at)| (file.path.clone(), at)));
                    }
                }
                (ops, places)
            };
            assert_eq!(positions(a, one), positions(b, two), "page {index}: {what}");
            assert_eq!(
                one.annotations, two.annotations,
                "links of page {index}: {what}"
            );
        }
        assert_eq!(a.outputs, b.outputs, "files: {what}");
        assert_eq!(a.errors, b.errors, "errors: {what}");
        assert_eq!(a.history, b.history, "history: {what}");
        assert_eq!(a.reads.len(), b.reads.len(), "files read: {what}");
    }

    #[test]
    fn edits_of_utf8_commands_keep_the_byte_positions_of_later_pages() {
        with_stack(|| {
            let host = Shared::default();
            let start = || {
                let config = Config {
                    program: crate::Program::XeTex,
                    ..Config::default()
                };
                let options = SessionOptions {
                    commands: 8,
                    snapshots: 30,
                    passes: 2,
                };
                Session::new(config, None, Box::new(host.clone()), "main.tex", options).unwrap()
            };
            let text = |middle: &str| {
                let mut source = String::from(
                    "\\catcode123=1 \\catcode125=2 \\def\\한{3}\\def\\é{5}\\def\\文{7}\n",
                );
                for n in 0..12 {
                    let control = if n == 6 { middle } else { "한" };
                    source += &format!(
                        "\\shipout\\hbox{{\\vrule width \\{control} pt height 1pt}}% 😀\n"
                    );
                }
                source + "\\end\n"
            };
            host.set("main.tex", &text("한"));
            let mut running = start();
            running.run(&mut |_| {});
            assert_eq!(running.engine().pdf.pages.len(), 12);
            assert_eq!(running.engine().history, SPOTLESS);
            for changed in ["é", "文", "한"] {
                host.set("main.tex", &text(changed));
                let result = running.run(&mut |_| {});
                assert!(result.passes[0].reused_pages > 0);
                let mut clean = start();
                clean.run(&mut |_| {});
                assert_same(&running, &clean, changed);
            }
        });
    }

    #[test]
    fn an_edited_document_equals_a_clean_run() {
        with_stack(|| {
            let host = Shared::default();
            let mut random = Random::new(7);
            let mut number = |below: i32| random.uniform(below).unsigned_abs();
            let mut paragraphs: Vec<u32> = (0..60).map(|_| 5 + number(70)).collect();
            host.set("main.tex", &document(&paragraphs));
            host.set("part.tex", "\\bars 30 \n\n");
            let mut session = session(&host);
            assert!(session.run(&mut |_| {}).settled);
            assert!(session.engine().pdf.pages.len() > 10);
            let (mut reused, mut kept) = (0, 0);
            for step in 0..40 {
                let at = number(paragraphs.len() as i32) as usize;
                let what = match number(5) {
                    0 => {
                        paragraphs.insert(at, 5 + number(70));
                        "insert"
                    }
                    1 if paragraphs.len() > 30 => {
                        paragraphs.remove(at);
                        "remove"
                    }
                    2 => {
                        host.set("part.tex", &format!("\\bars {} \n\n", 5 + number(70)));
                        "part"
                    }
                    3 => "nothing",
                    _ => {
                        paragraphs[at] = 5 + number(70);
                        "change"
                    }
                };
                host.set("main.tex", &document(&paragraphs));
                let outcome = session.run(&mut |_| {});
                reused += outcome.passes[0].reused_pages;
                kept += outcome.passes[0].kept_pages;
                let mut clean = super::tests::session(&host);
                clean.run(&mut |_| {});
                assert_same(&session, &clean, &format!("step {step}, {what} {at}"));
            }
            assert!(reused > 100, "only {reused} pages were reused");
            assert!(kept > 50, "only {kept} pages were kept");
        });
    }

    /// Words in fonts that lines may expand. Some paragraphs load a font, change one or
    /// keep one in a macro.
    fn words(paragraphs: &[u32]) -> String {
        let mut text = r"\catcode`\{=1 \catcode`\}=2 \catcode`\#=6 \pdfoutput=1 \pdfadjustspacing=2
\vsize=80pt \hsize=90pt \maxdepth=2pt \topskip=10pt \parfillskip=0pt plus 1fil
\baselineskip=12pt \hbadness=10000 \vbadness=10000 \pretolerance=10000
\hfuzz=100pt \vfuzz=100pt
\output={\global\advance\count0 by 1 \shipout\box255 }
\def\load#1 #2 {\global\expandafter\font\csname#1#2\endcsname=#1 at #2pt
  \expandafter\pdffontexpand\csname#1#2\endcsname 40 30 2 autoexpand}
\load cmr10 10 \csname cmr1010\endcsname
"
        .to_owned();
        for (index, &seed) in paragraphs.iter().enumerate() {
            text += match index {
                20 => "\\load cmr10 12 \\csname cmr1012\\endcsname\n",
                24 => "\\xdef\\old{\\the\\font}\\csname cmr1010\\endcsname\n",
                30 => "\\fontdimen2\\csname cmr1012\\endcsname=5pt \\old\n",
                40 => "\\setbox1=\\hbox to 91pt{\\old some words in a box}\n",
                45 => "\\csname cmr1010\\endcsname\\copy1 \n",
                _ => "",
            };
            let mut random = Random::new(seed as i32);
            for _ in 0..15 {
                for _ in 0..=random.uniform(8).unsigned_abs() {
                    text.push(char::from(b'a' + random.uniform(26).unsigned_abs() as u8));
                }
                text.push(' ');
            }
            text += "\n\n";
            if index % 3 == 2 {
                text += "\\vfill\\penalty-10000 \n";
            }
        }
        text + "\\vfill\\penalty-10000 \\end\n"
    }

    #[test]
    fn the_end_is_kept_when_a_line_needs_other_fonts() {
        fn session(host: &Shared) -> Session {
            let options = SessionOptions {
                commands: 100,
                snapshots: 30,
                passes: 1,
            };
            let config = Config {
                max_print_line: 100_000,
                ..Config::default()
            };
            Session::new(config, None, Box::new(host.clone()), "main.tex", options).unwrap()
        }
        fn digests(session: &mut Session) -> Vec<String> {
            let engine = session.engine_mut();
            let all: Vec<usize> = (0..engine.pdf.pages.len()).collect();
            engine.page_digests(&all)
        }
        with_stack(|| {
            let host = Shared::default();
            let assets = concat!(env!("CARGO_MANIFEST_DIR"), "/../tex-fonts/assets/classic");
            let metrics = std::fs::read(format!("{assets}/tfm/cmr10.tfm")).unwrap();
            let mut files = host.files.lock().unwrap();
            files.insert("cmr10.tfm".to_owned(), metrics.into());
            drop(files);
            let mut random = Random::new(5);
            let mut number = |below: i32| random.uniform(below).unsigned_abs();
            let mut paragraphs: Vec<u32> = (0..60).map(|_| number(1000)).collect();
            host.set("main.tex", &words(&paragraphs));
            let mut edited = session(&host);
            edited.run(&mut |_| {});
            assert_eq!(edited.engine().errors, []);
            let (mut kept, mut other_fonts, mut reasons) = (0, 0, Vec::new());
            for step in 0..40 {
                let at = number(paragraphs.len() as i32) as usize;
                paragraphs[at] = number(1000);
                host.set("main.tex", &words(&paragraphs));
                let fonts = edited.engine().font_ptr;
                let outcome = edited.run(&mut |_| {});
                kept += outcome.passes[0].kept_pages;
                reasons.extend(outcome.passes[0].mismatch);
                other_fonts += usize::from(edited.engine().font_ptr != fonts);
                let mut clean = session(&host);
                clean.run(&mut |_| {});
                let what = format!("step {step}, paragraph {at}");
                assert_eq!(digests(&mut edited), digests(&mut clean), "{what}");
                let text = |session: &Session| {
                    String::from_utf8_lossy(&session.engine().log_file).into_owned()
                };
                assert_eq!(text(&edited), text(&clean), "{what}");
            }
            assert!(
                other_fonts > 9,
                "only {other_fonts} edits changed the fonts"
            );
            assert!(kept > 600, "only {kept} pages were kept: {reasons:?}");
        });
    }

    #[test]
    fn a_local_font_copy_can_keep_later_pages() {
        fn document(edit: &str, last: &str) -> String {
            let pages = "\\shipout\\hbox{Later}\n".repeat(8);
            format!(
                "\\catcode`\\{{=1 \\catcode`\\}}=2 \\pdfoutput=1\n\
                 \\font\\F=cmr10 \\F \\shipout\\hbox{{First}}\n\
                 \\shipout\\hbox{{{edit}Edited}}\n{pages}{last}\n{pages}\\end\n"
            )
        }
        fn compare(edited: &mut Session, clean: &mut Session) {
            assert_same(edited, clean, "local font copy");
            let pages = (0..clean.engine().pdf.pages.len()).collect::<Vec<_>>();
            assert_eq!(
                edited.engine_mut().page_digests(&pages),
                clean.engine_mut().page_digests(&pages)
            );
            let (a, b) = (edited.engine(), clean.engine());
            for (one, two) in a.pdf.pages.iter().zip(b.pdf.pages.iter()) {
                assert_eq!(a.source_runs(one, &|_| true), b.source_runs(two, &|_| true));
            }
            assert_eq!((a.font_ptr, a.fmem_ptr), (b.font_ptr, b.fmem_ptr));
            let id = crate::constants::FONT_ID_BASE + a.font_ptr;
            assert_eq!(a.eqtb.get(id), b.eqtb.get(id));
            assert_eq!(a.hash.get(id), b.hash.get(id));
        }
        with_stack(|| {
            let host = Shared::default();
            let data = include_bytes!("../../tex-fonts/assets/classic/tfm/cmr10.tfm");
            host.files
                .lock()
                .unwrap()
                .insert("cmr10.tfm".into(), Arc::from(&data[..]));
            let copy = "\\pdfcopyfont\\Q=\\F \\Q ";
            for (edit, last, keeps) in [
                (copy, "", true),
                ("\\global\\pdfcopyfont\\Q=\\F \\Q ", "", false),
                ("\\font\\Q=cmr10 at 12pt \\Q ", "", false),
                (copy, "\\font\\Z=cmr10 at 12pt", false),
                (copy, "\\fontdimen12\\F=5pt", false),
                (copy, "\\tracingstats=1", false),
            ] {
                host.set("main.tex", &document("", last));
                let mut edited = session(&host);
                edited.run(&mut |_| {});
                assert!(edited.engine().errors.is_empty());
                host.set("main.tex", &document(edit, last));
                let outcome = edited.run(&mut |_| {});
                let pass = &outcome.passes[0];
                // The input stack still contains the edited line at the second shipout.
                assert_eq!(
                    pass.kept_pages,
                    if keeps { 15 } else { 0 },
                    "{edit} {last}: {pass:?}"
                );
                let mut clean = session(&host);
                clean.run(&mut |_| {});
                compare(&mut edited, &mut clean);
                if keeps {
                    assert!(edited.engine().errors.is_empty());
                    // Resume in the kept tail. The extra font and its metrics must still exist.
                    host.set("main.tex", &document(edit, "\\shipout\\hbox{Changed}"));
                    let outcome = edited.run(&mut |_| {});
                    assert!(outcome.passes[0].reused_pages > 2);
                    let mut clean = session(&host);
                    clean.run(&mut |_| {});
                    compare(&mut edited, &mut clean);
                }
            }
        });
    }

    #[test]
    fn the_end_is_kept_after_the_first_and_the_last_error() {
        with_stack(|| {
            let host = Shared::default();
            let document = |typed: &str, later: &str| {
                let pages = "\\bars 30 \n\n".repeat(60);
                format!("{SETUP}{pages}{typed}\\bars 20 \n\n{pages}{later}{pages}\\end\n")
            };
            let warning = "{\\setbox1=\\hbox to 1pt{\\vrule width 3pt}}";
            host.set("main.tex", &document("", ""));
            let mut edited = session_with_width(&host, 100_000);
            assert_eq!(edited.run(&mut |_| {}).history, SPOTLESS);
            for (typed, later, history) in [
                ("\\a", "", ERROR_MESSAGE_ISSUED),
                ("\\ab", "", ERROR_MESSAGE_ISSUED),
                ("", "", SPOTLESS),
                (warning, "", WARNING_ISSUED),
                ("\\a", "", ERROR_MESSAGE_ISSUED),
                ("\\a", warning, ERROR_MESSAGE_ISSUED),
                ("", warning, WARNING_ISSUED),
                ("", "\\a", ERROR_MESSAGE_ISSUED),
                (warning, "\\a", ERROR_MESSAGE_ISSUED),
                ("", "\\a", ERROR_MESSAGE_ISSUED),
                ("", "", SPOTLESS),
            ] {
                host.set("main.tex", &document(typed, later));
                let outcome = edited.run(&mut |_| {});
                assert_eq!(outcome.history, history, "{typed} {later}");
                let kept = outcome.passes[0].kept_pages;
                assert!(kept > 0, "{typed} {later}: {:?}", outcome.passes);
                let mut clean = session_with_width(&host, 100_000);
                clean.run(&mut |_| {});
                assert_same(&edited, &clean, &format!("{typed} {later}"));
            }
        });
    }

    #[test]
    fn the_end_is_kept_when_links_are_added_or_removed() {
        with_stack(|| {
            let host = Shared::default();
            let link = "\\noindent\\pdfstartlink goto name{x}\\bars 30 \\pdfendlink\n\n";
            let plain = "\\noindent\\bars 30 \n\n";
            let ask = "\\immediate\\write1{This was link \\the\\pdflastlink.}\n";
            let document = |typed: &str, later: &str| {
                let page = format!("{plain}{link}").repeat(8);
                let end = "\\pdfdest name{x} fit \\bars 9 \n\n\\end\n";
                format!("{SETUP}{page}{typed}{plain}{later}{page}{page}{end}")
            };
            host.set("main.tex", &document(plain, ""));
            let mut edited = session_with_width(&host, 100_000);
            edited.run(&mut |_| {});
            for (typed, later, is_kept) in [
                (link, "", true),
                (
                    &link.replace("30", "10 \\pdfendlink\\pdfstartlink goto name{x}\\bars 20"),
                    "",
                    true,
                ),
                (plain, "", true),
                // Without an earlier question the page of the link is not numbered yet.
                (plain, ask, false),
                (link, ask, false),
                (&format!("{link}{ask}"), ask, false),
                (&format!("{plain}{ask}"), ask, false),
                (&format!("{}{ask}", plain.replace("30", "31")), ask, true),
                (&format!("{plain}{ask}"), "", false),
                (plain, "", false),
                (link, "", true),
            ] {
                host.set("main.tex", &document(typed, later));
                let outcome = edited.run(&mut |_| {});
                if is_kept {
                    let kept = outcome.passes[0].kept_pages;
                    assert!(kept > 0, "{typed} {later}: {:?}", outcome.passes);
                }
                let mut clean = session_with_width(&host, 100_000);
                clean.run(&mut |_| {});
                assert_same(&edited, &clean, &format!("{typed} {later}"));
            }
        });
    }

    #[test]
    fn later_pages_are_kept_until_a_changed_file_of_the_job_is_read() {
        /// Each paragraph writes its second number into a file that the end of the
        /// document reads. Others write a file and read it at once, or twice.
        fn document(paragraphs: &[[u32; 2]]) -> String {
            let mut text = format!("{SETUP}\\immediate\\openout3=notes.tmp ");
            for (index, [bars, note]) in paragraphs.iter().enumerate() {
                text +=
                    &format!("\\immediate\\write3{{\\noexpand\\bars {note} }}\\bars {bars} \n\n");
                text += &match index % 20 {
                    7 | 14 => format!(
                        "\\immediate\\openout4=one.tmp \\immediate\\write4{{\\noexpand\\bars {note} }}\
                         \\immediate\\closeout4 \\input one.tmp \n\n"
                    ),
                    17 => "\\input one.tmp \n\n".to_owned(),
                    _ => String::new(),
                };
            }
            text + "\\immediate\\closeout3 \\input notes.tmp \n\n\\bars 9 \n\n\\end\n"
        }
        with_stack(|| {
            let host = Shared::default();
            let mut random = Random::new(3);
            let mut number = |below: i32| random.uniform(below).unsigned_abs();
            let mut paragraphs: Vec<[u32; 2]> = (0..60).map(|_| [40, 5 + number(70)]).collect();
            host.set("main.tex", &document(&paragraphs));
            let mut edited = session(&host);
            edited.run(&mut |_| {});
            // How often pages were kept after a change of the page and of the file.
            let mut kept = [0, 0];
            for step in 0..30 {
                let at = number(paragraphs.len() as i32) as usize;
                let part = usize::from(number(3) > 0);
                paragraphs[at][part] = [30 + number(20), 5 + number(70)][part];
                host.set("main.tex", &document(&paragraphs));
                let outcome = edited.run(&mut |_| {});
                kept[part] += u32::from(outcome.passes[0].kept_pages > 0);
                let mut clean = session(&host);
                clean.run(&mut |_| {});
                assert_same(&edited, &clean, &format!("step {step}, {at}"));
            }
            assert!(kept[0] > 5 && kept[1] > 5, "{kept:?}");
        });
    }

    /// Lines that need their number in different ways.
    fn line_with_number(kind: u32) -> &'static str {
        match kind {
            0 => "\\immediate\\write-1{This is line \\the\\inputlineno, says \\where.}",
            1 => "\\edef\\where{line \\the\\inputlineno}\\bars 4 ",
            2 => "\\setbox1=\\hbox to 3pt{\\bars 6 }",
            3 => "\\unknown \\bars 12 ",
            4 => "\\hbadness=0 \\bars 40 ",
            5 => "\\edef\\deep{\\where; \\noexpand\\deep}\\immediate\\write16{\\where}",
            6 => "\\begingroup \\def\\x{1}",
            7 => "\\ifnum0<1 \\bars 9 ",
            8 => "\\input part ",
            9 => "\\edef\\here{\\the\\inputlineno}\\ifx\\here\\where \\else\\bars 3 \\fi",
            10 => "\\uccode`1=`2 \\uppercase\\expandafter{\\where}",
            _ => "\\hrule width \\inputlineno sp",
        }
    }

    #[test]
    fn the_end_is_kept_when_lines_are_added_or_removed() {
        fn document(lines: &[String]) -> String {
            let setup = r"\newlinechar=`\^^J \def\where{nowhere}\hfuzz=0pt ";
            format!("{SETUP}{setup}\n{}\n\\end\n", lines.join("\n"))
        }
        with_stack(|| {
            let host = Shared::default();
            let mut random = Random::new(3);
            let mut number = |below: i32| random.uniform(below).unsigned_abs();
            let mut new_line = |kinds: i32| match number(12) {
                0 => String::new(),
                1 => "% nothing".to_owned(),
                2..=4 => line_with_number(number(kinds)).to_owned(),
                _ => format!("\\bars {} \n", 5 + number(70)),
            };
            let page_end = "\n\\vfill\\penalty-10000 ";
            let mut lines: Vec<String> = (0..120)
                .map(|index| match index % 6 {
                    5 => page_end.to_owned(),
                    _ => new_line(9),
                })
                .collect();
            host.set("main.tex", &document(&lines));
            let part = "\\bars 30 \n\n\\immediate\\write-1{Part, line \\the\\inputlineno}";
            host.set("part.tex", &format!("{part}\\begingroup\n"));
            for width in [79, 100_000] {
                let mut edited = session_with_width(&host, width);
                edited.run(&mut |_| {});
                assert!(edited.engine().pdf.pages.len() > 15);
                let (mut kept, mut reasons) = (0, Vec::new());
                for step in 0..16 {
                    let at = (step * 7919 + 31) % lines.len();
                    match step % 4 {
                        0 => lines.insert(at, new_line(if step % 7 == 0 { 12 } else { 6 })),
                        1 => lines
                            .splice(at..at, [new_line(6), new_line(6)])
                            .for_each(drop),
                        2 => lines[at] = new_line(6),
                        _ => lines
                            .drain(at..(at + 1 + step % 3).min(lines.len()))
                            .for_each(drop),
                    }
                    host.set("main.tex", &document(&lines));
                    let outcome = edited.run(&mut |_| {});
                    kept += outcome.passes[0].kept_pages;
                    reasons.extend(outcome.passes[0].mismatch);
                    let mut clean = session_with_width(&host, width);
                    clean.run(&mut |_| {});
                    let what = format!("width {width}, step {step} at {at}");
                    assert_same(&edited, &clean, &what);
                    let (a, b) = (edited.engine(), clean.engine());
                    assert_eq!(a.log_lines, b.log_lines, "{what}");
                }
                assert!(kept > 60, "only {kept} pages were kept: {reasons:?}");
            }
        });
    }

    #[test]
    fn the_end_is_not_kept_before_a_second_change() {
        with_stack(|| {
            let host = Shared::default();
            host.set("part.tex", "");
            let mut paragraphs = vec![40; 60];
            host.set("main.tex", &document(&paragraphs));
            let mut session = session(&host);
            session.run(&mut |_| {});
            // The snapshots before the first change have still the older contents of the
            // file, which come back with the second one.
            for changes in [&[(50, 60)][..], &[(10, 45), (50, 40)]] {
                for &(at, bars) in changes {
                    paragraphs[at] = bars;
                }
                host.set("main.tex", &document(&paragraphs));
                session.run(&mut |_| {});
                let mut clean = super::tests::session(&host);
                clean.run(&mut |_| {});
                assert_same(&session, &clean, &format!("{changes:?}"));
            }
        });
    }

    #[test]
    fn a_changed_logical_timer_can_carry_over_a_tail_without_reads() {
        with_stack(|| {
            for reads_timer in [false, true] {
                let host = Shared::default();
                let source = |first: &str| {
                    let last = if reads_timer {
                        r"\count10=\pdfelapsedtime"
                    } else {
                        ""
                    };
                    format!(
                        r"\catcode123=1 \catcode125=2 \pdfoutput=1 \count20={first} \count20=0
\shipout\hbox{{}} \shipout\hbox{{}} \shipout\hbox{{}} {last} \shipout\hbox{{}} \end"
                    )
                };
                host.set("main.tex", &source("0"));
                let mut run = session(&host);
                assert_eq!(run.run(&mut |_| {}).history, SPOTLESS);
                host.set("main.tex", &source(r"\pdfelapsedtime"));
                let outcome = run.run(&mut |_| {});
                assert_eq!(outcome.history, SPOTLESS);
                if reads_timer {
                    assert_eq!(run.engine.count(10), 1);
                } else {
                    assert!(outcome.passes[0].kept_pages > 0, "{outcome:?}");
                }
                let next = run.engine.pdf_quantity(crate::extcodes::ELAPSED_TIME_CODE);
                assert_eq!(next, if reads_timer { 2 } else { 1 });
            }
        });
    }

    #[cfg(feature = "opentype")]
    #[test]
    fn sessions_resolve_font_families_and_track_the_selected_file() {
        use crate::texmf::{NativeHost, Texmf};

        with_stack(|| {
            let root = tempfile::tempdir().unwrap();
            let tree = root.path().join("texmf");
            let fonts = tree.join("fonts/truetype/test");
            std::fs::create_dir_all(&fonts).unwrap();
            std::fs::write(fonts.join("triangle.ttf"), test_font::font_data()).unwrap();
            let host = NativeHost::new(root.path(), Arc::new(Texmf::open([tree])));
            let config = Config {
                program: crate::Program::XeTex,
                ini: true,
                ..Config::default()
            };
            let mut session = Session::new(
                config,
                None,
                Box::new(host),
                "main.tex",
                SessionOptions::default(),
            )
            .unwrap();
            for (size, width) in [(10, 458752), (12, 550502)] {
                let source = format!(
                    r#"\font\F="Triangle" at {size}pt \count10=\number\fontcharwd\F 65 \end"#
                );
                std::fs::write(root.path().join("main.tex"), source).unwrap();
                let outcome = session.run(&mut |_| {});
                let engine = session.engine();
                assert_eq!(
                    outcome.history,
                    SPOTLESS,
                    "{}",
                    String::from_utf8_lossy(&engine.log_file)
                );
                assert_eq!(engine.count(10), width);
                assert!(engine.reads.iter().any(|read| {
                    read.kind == FileKind::TrueType && read.name.ends_with("triangle.ttf")
                }));
            }
        });
    }

    #[test]
    fn a_host_timer_is_read_again_on_the_next_pass() {
        struct Clock(Shared, u64);
        impl Host for Clock {
            fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
                self.0.read(name, kind)
            }

            fn elapsed_ticks(&mut self) -> Option<u64> {
                self.1 += 123;
                Some(self.1)
            }
        }
        with_stack(|| {
            let files = Shared::default();
            files.set(
                "main.tex",
                concat!(
                    r"\catcode123=1 \catcode125=2 \pdfoutput=1 \shipout\hbox{} ",
                    r"\count10=\pdfelapsedtime \shipout\hbox{\vrule width\count10 sp height1pt}\end"
                ),
            );
            let mut run = Session::new(
                Config::default(),
                None,
                Box::new(Clock(files, 0)),
                "main.tex",
                SessionOptions::default(),
            )
            .unwrap();
            assert_eq!(run.run(&mut |_| {}).history, SPOTLESS);
            assert_eq!(run.engine.count(10), 123);
            let repeat = run.run(&mut |_| {});
            assert_eq!(repeat.history, SPOTLESS);
            assert_eq!(repeat.passes[0].reused_pages, 1);
            assert_eq!(run.engine.count(10), 246);
        });
    }

    #[test]
    fn a_brace_in_skipped_text_does_not_end_the_reuse() {
        with_stack(|| {
            let host = Shared::default();
            let text = document(&[40; 60]);
            host.set("main.tex", &text);
            host.set("part.tex", "");
            let mut session = session(&host);
            session.run(&mut |_| {});
            let edited = text.replacen("\\label{b}", "\\iffalse{\\fi\\label{b}", 1);
            assert_ne!(text, edited);
            host.set("main.tex", &edited);
            let outcome = session.run(&mut |_| {});
            assert!(outcome.passes[0].kept_pages > 5, "{outcome:?}");
            let mut clean = super::tests::session(&host);
            clean.run(&mut |_| {});
            assert_same(&session, &clean, "brace");
        });
    }

    #[test]
    fn kept_pages_take_the_new_gamma_of_an_image() {
        with_stack(|| {
            let host = Shared::default();
            host.set("part.tex", "");
            let mut picture = std::io::Cursor::new(Vec::new());
            image::GrayImage::new(2, 2)
                .write_to(&mut picture, image::ImageFormat::Png)
                .unwrap();
            let picture = picture.into_inner().into();
            host.files.lock().unwrap().insert("a.png".into(), picture);
            let text = |gamma: u32| {
                let shipped = format!(
                    "\\label{{a}}\n\n{{\\pdfgamma={gamma}\n\\pdfimageapplygamma=1 \\pdfximage{{a.png}}\
                     \\shipout\\hbox{{\\pdfrefximage\\pdflastximage}}}}\n\n"
                );
                document(&[40; 30]).replacen("\\label{a}\n\n", &shipped, 1)
            };
            host.set("main.tex", &text(1000));
            let mut session = session(&host);
            session.run(&mut |_| {});
            host.set("main.tex", &text(2200));
            let outcome = session.run(&mut |_| {});
            assert!(outcome.passes[0].kept_pages > 3, "{outcome:?}");
            let mut clean = super::tests::session(&host);
            clean.run(&mut |_| {});
            assert_same(&session, &clean, "gamma");
            let gamma = |session: &Session| {
                let mut objects = session.engine().pdf.objects.iter();
                objects.find_map(|object| match object {
                    crate::pdfstate::Object::Image(image) => Some(image.gamma),
                    _ => None,
                })
            };
            assert_eq!(gamma(&session), Some(Some((2200, 2200))));
            assert_eq!(gamma(&session), gamma(&clean));
        });
    }

    #[test]
    fn a_new_file_ends_the_reuse_where_it_was_missing() {
        with_stack(|| {
            let host = Shared::default();
            let probe =
                "\\openin3=extra.tex \\ifeof3 \\bars 9 \\else \\closein3 \\input extra \\fi\n\n";
            let text = document(&[40; 30]).replacen("\\input part ", probe, 1);
            host.set("main.tex", &text);
            let mut session = session(&host);
            session.run(&mut |_| {});
            host.set("extra.tex", "\\bars 80 \n\n");
            let outcome = session.run(&mut |_| {});
            assert!(outcome.passes[0].reused_pages > 0);
            let mut clean = super::tests::session(&host);
            clean.run(&mut |_| {});
            assert_same(&session, &clean, "new file");
        });
    }

    #[test]
    fn a_file_that_is_written_only_once_follows_the_text() {
        with_stack(|| {
            let host = Shared::default();
            let text = |first: u32, bars: u32, last: u32| {
                let once = format!(
                    "\\openin3=once.tex \\ifeof3 \\immediate\\openout3=once.tex \\immediate\\write3{{\
                     \\bars {bars} }}\\immediate\\closeout3 \\else \\closein3 \\fi \\input once\n\n"
                )
                .replace("{\\bars", "{\\string\\bars");
                let mut paragraphs = [40; 30];
                (paragraphs[0], paragraphs[29]) = (first, last);
                document(&paragraphs).replacen("\\input part ", &once, 1)
            };
            host.set("main.tex", &text(40, 50, 40));
            let mut session = session(&host);
            assert!(session.run(&mut |_| {}).settled);
            for (first, bars, last) in [(40, 70, 40), (40, 70, 41), (42, 70, 41)] {
                host.set("main.tex", &text(first, bars, last));
                let outcome = session.run(&mut |_| {});
                assert!(outcome.settled);
                // An edit after the file does not write it again.
                assert_eq!(outcome.passes.len() == 1, (first, last) == (40, 41));
                let mut clean = super::tests::session(&host);
                clean.run(&mut |_| {});
                assert_same(&session, &clean, &format!("{first} {bars} {last}"));
            }
        });
    }

    #[test]
    fn a_run_that_only_reads_its_files_keeps_them() {
        with_stack(|| {
            let host = Shared::default();
            let text = document(&[40; 30]);
            host.set("main.tex", &text);
            let mut session = session(&host);
            session.run(&mut |_| {});
            // Like `\nofiles`.
            let text = text
                .replace("\\immediate\\openout1=main.aux", "")
                .replace("\\write1", "\\toks9=");
            for bars in 1..4 {
                host.set("main.tex", &format!("\\count2={bars}\n{text}"));
                session.run(&mut |_| {});
                let reads = &session.engine().reads;
                let aux = reads.iter().find(|record| record.name == "main.aux");
                assert!(aux.is_some_and(|record| record.data.is_some()), "{bars}");
            }
        });
    }

    #[test]
    fn errors_are_recorded_with_their_place() {
        with_stack(|| {
            let host = Shared::default();
            host.set(
                "main.tex",
                "\\catcode`\\{=1 \\catcode`\\}=2\n\\input part \\end\n",
            );
            host.set("part.tex", "\\relax\n\\hbox{\\nothing here}\n");
            let mut session = session(&host);
            let outcome = session.run(&mut |_| {});
            assert_eq!(outcome.history, 2);
            let errors = &session.engine().errors;
            assert_eq!(errors[0].message, "Undefined control sequence");
            assert!(errors[0].context.starts_with("l.2 \\hbox{\\nothing"));
            assert_eq!(
                (errors[0].file.as_deref(), errors[0].line),
                (Some("part.tex"), 2)
            );
            host.set("part.tex", "\\relax\n");
            session.run(&mut |_| {});
            assert!(session.engine().errors.is_empty());
        });
    }

    #[test]
    fn an_unattended_run_goes_on_without_a_person() {
        with_stack(|| {
            let host = Shared::default();
            let document = document(&[10; 20]);
            let (start, _) = document.split_once("\\vfill\\eject\\immediate").unwrap();
            let question =
                "\\immediate\\write16{More?}\\read16 to \\answer \\input missing \\hrule\n";
            host.set("main.tex", &format!("{start}{question}"));
            host.set("part.tex", "");
            let config = Config {
                unattended: true,
                closing_line: "\\vfill\\end".to_owned(),
                ..Config::default()
            };
            let options = SessionOptions::default();
            let host = Box::new(host);
            let mut session = Session::new(config, None, host, "main.tex", options).unwrap();
            for _ in 0..2 {
                let outcome = session.run(&mut |_| {});
                assert_eq!((outcome.settled, outcome.history), (true, 2));
                let messages: Vec<&str> = session
                    .engine()
                    .errors
                    .iter()
                    .map(|error| &*error.message)
                    .collect();
                let expected = [
                    "No answer to: More?",
                    "I can't find file `missing'",
                    "The main file has no end",
                ];
                assert_eq!(messages, expected);
                let pages = session.engine().pdf.pages.len();
                assert!(pages > 2, "{pages}");
            }
        });
    }

    #[test]
    fn a_cancelled_run_leaves_a_usable_session() {
        with_stack(|| {
            let host = Shared::default();
            host.set("part.tex", "");
            let mut paragraphs = vec![40; 60];
            host.set("main.tex", &document(&paragraphs));
            let mut session = session(&host);
            for complete in [false, true] {
                for polls in 0..3 {
                    paragraphs[20] += 1;
                    host.set("main.tex", &document(&paragraphs));
                    *host.reads_until_cancel.lock().unwrap() = Some(polls);
                    assert!(session.run(&mut |_| {}).cancelled, "after {polls} polls");
                }
                *host.reads_until_cancel.lock().unwrap() = None;
                let outcome = session.run(&mut |_| {});
                assert!(outcome.settled);
                // The end of the last complete run is still there.
                let kept = outcome.passes[0].kept_pages > 0;
                assert_eq!(kept, complete, "{:?}", outcome.passes);
            }
            let mut clean = super::tests::session(&host);
            clean.run(&mut |_| {});
            assert_same(&session, &clean, "after cancelled runs");
        });
    }

    /// Bars instead of titles: `\bars` makes them visible in the digest of a page.
    const STYLE: &str = "ENTRY {title}{}{} FUNCTION {book} {\"\\bars \" title * write$ newline$} \
        READ ITERATE {call.type$}\n";

    fn cites(keys: &[&str]) -> String {
        let mut request = r"\immediate\write1{\string\citation{KEYS}}\immediate\write1{\string\bibdata{refs}}\immediate\write1{\string\bibstyle{bars}}"
            .replace("KEYS", &keys.join(","));
        request += "\\openin3=main.bbl \\ifeof3 \\else \\closein3 \\input main.bbl \\fi\n\n";
        let ignored =
            "\\def\\citation#1{}\\def\\bibdata#1{}\\def\\bibstyle#1{}\n\\openin2=main.aux";
        document(&[40; 30])
            .replacen("\\openin2=main.aux", ignored, 1)
            .replacen("\\input part ", &request, 1)
    }

    #[test]
    fn index_pages_follow_edits_and_a_finished_index_returns_without_entries() {
        with_stack(|| {
            let host = Shared::default();
            let mut edited = session(&host);
            let finished = r"\hrule width 7pt";
            host.set("main.ind", finished);
            for page in [1, 2, 1, 0] {
                let mut text = SETUP.to_owned();
                for _ in 0..page {
                    text.push_str("\\hrule width 1pt\\vfill\\penalty-10000\n");
                }
                if page != 0 {
                    text.push_str(
                        r"\immediate\openout3=main.idx
\immediate\write3{\string\indexentry{record}{\the\count0}}
\immediate\closeout3
",
                    );
                }
                text.push_str(
                    r"\begingroup
\def\begin#1{}\def\end#1{}\def\item #1, #2{\hrule width #2pt}
\input main.ind
\endgroup\vfill\penalty-10000\end",
                );
                host.set("main.tex", &text);
                let result = edited.run(&mut |_| {});
                assert!(result.settled);
                assert_eq!(edited.engine().errors, []);
                let read = edited
                    .engine()
                    .reads
                    .iter()
                    .find(|r| r.name == "main.ind")
                    .unwrap();
                let index = std::str::from_utf8(read.data.as_ref().unwrap()).unwrap();
                if page == 0 {
                    assert_eq!(index, finished);
                } else {
                    assert!(index.contains(&format!("\\item record, {page}")), "{index}");
                }
                let mut clean = session(&host);
                assert!(clean.run(&mut |_| {}).settled);
                assert_same(&edited, &clean, "index page");
                assert_eq!(edited.run(&mut |_| {}).passes.len(), 1);
            }
        });
    }

    #[test]
    fn glossary_styles_can_be_written_by_tex_and_nomenclature_styles_can_appear() {
        with_stack(|| {
            let host = Shared::default();
            let text = r#"\catcode 123=1 \catcode 125=2 \catcode 64=11
\immediate\openout1=main.aux
\immediate\write1{\string\@newglossary{abbrev}{alg}{acr}{acn}}
\immediate\write1{\string\@istfilename{main.ist}}
\immediate\write1{\string\@glsorder{letter}}
\immediate\closeout1
\immediate\openout1=main.ist
\immediate\write1{delim_0 " : "}
\immediate\closeout1
\immediate\openout1=main.acn
\immediate\write1{\string\indexentry{ABC}{1}}
\immediate\closeout1
\immediate\openout1=main.nlo
\immediate\write1{\string\indexentry{XYZ}{2}}
\immediate\closeout1
\openin1=main.acr \closein1
\openin1=main.nls \closein1
\end"#;
            host.set("main.tex", text);
            host.set("main.ist", "bad style");
            let mut session = session(&host);
            let check = |session: &mut Session, expected: Option<&str>| {
                assert!(session.run(&mut |_| {}).settled);
                assert_eq!(session.engine().errors, []);
                let written = session.written.lock().unwrap();
                assert!(
                    std::str::from_utf8(&written["main.acr"])
                        .unwrap()
                        .contains("ABC : 1")
                );
                assert_eq!(
                    session.index_sources().collect::<Vec<_>>(),
                    [("nomencl.ist", FileKind::IndexStyle, expected.is_some())]
                );
                match expected {
                    Some(s) => assert!(
                        std::str::from_utf8(&written["main.nls"])
                            .unwrap()
                            .contains(s)
                    ),
                    None => assert!(!written.contains_key("main.nls")),
                }
            };
            check(&mut session, None);
            assert!(
                session
                    .messages("main.tex")
                    .iter()
                    .any(|message| message.text.starts_with("MakeIndex: ")
                        && message.text.contains("nomencl.ist"))
            );
            host.set("nomencl.ist", "delim_0 \" / \"\n");
            check(&mut session, Some("XYZ / 2"));
            assert!(session.messages("main.tex").is_empty());
            host.set("nomencl.ist", "delim_0 \" + \"\nunknown value\n");
            check(&mut session, Some("XYZ + 2"));
            let messages = session.messages("main.tex");
            assert_eq!(messages[0].file.as_deref(), Some("nomencl.ist"));
            assert_eq!(messages[0].line, Some(2));
            host.files.lock().unwrap().remove("nomencl.ist");
            check(&mut session, None);
        });
    }

    fn bibliography(session: &Session) -> Option<String> {
        let mut reads = session.engine().reads.iter();
        let record = reads.find(|record| record.name == "main.bbl")?;
        let data = record.data.as_ref()?;
        Some(String::from_utf8_lossy(data).into_owned())
    }

    #[test]
    fn a_bibliography_follows_the_citations_and_the_database() {
        with_stack(|| {
            let host = Shared::default();
            let database =
                |bars: u32| format!("@book{{a, title={{{bars}}}}}\n@book{{b, title={{30}}}}\n");
            host.set("main.tex", &cites(&["a"]));
            host.set("bars.bst", STYLE);
            host.set("refs.bib", &database(20));
            let mut session = session(&host);
            let mut steps = vec![(cites(&["a"]), 20, "\\bars 20\n")];
            steps.push((cites(&["a", "b"]), 20, "\\bars 20\n\\bars 30\n"));
            steps.push((cites(&["a", "b"]), 25, "\\bars 25\n\\bars 30\n"));
            steps.push((cites(&["a", "b"]) + "\n", 25, "\\bars 25\n\\bars 30\n"));
            for (text, bars, expected) in steps {
                host.set("main.tex", &text);
                host.set("refs.bib", &database(bars));
                assert!(session.run(&mut |_| {}).settled);
                assert_eq!(bibliography(&session).as_deref(), Some(expected));
                let mut clean = super::tests::session(&host);
                clean.run(&mut |_| {});
                assert_same(&session, &clean, expected);
            }
            let messages = |session: &Session| -> Vec<String> {
                let all = session.messages("main.tex").into_iter();
                all.filter_map(|message| Some(message.text.strip_prefix("BibTeX: ")?.to_owned()))
                    .collect()
            };
            assert_eq!(messages(&session), [""; 0]);
            let sources: Vec<_> = session.bibliography_sources().collect();
            assert!(sources.contains(&("refs.bib", FileKind::Bib, true)));

            host.set("main.tex", &cites(&["a", "c"]));
            session.run(&mut |_| {});
            let expected = "I didn't find a database entry for \"c\"";
            assert_eq!(messages(&session), [expected]);
        });
    }

    #[test]
    fn a_finished_bibliography_stays_without_its_sources() {
        with_stack(|| {
            let host = Shared::default();
            host.set("main.tex", &cites(&["a"]));
            host.set("main.bbl", "\\bars 70\n");
            host.set("bars.bst", STYLE);
            let mut session = session(&host);
            let mut check = |expected: &str| {
                assert!(session.run(&mut |_| {}).settled);
                assert_eq!(bibliography(&session).as_deref(), Some(expected));
            };
            check("\\bars 70\n");
            host.set("refs.bib", "@book{a, title={20}}\n");
            check("\\bars 20\n");
            host.files.lock().unwrap().remove("refs.bib");
            check("\\bars 70\n");
        });
    }
}
