//! Repeated runs of one document while its files change.
//!
//! A [`Session`] keeps snapshots of the engine: one after each page and one after
//! a certain amount of work. When a file changes, the next run starts from the
//! last snapshot that has not read beyond the first difference. Files that the
//! document writes and reads again, such as `.aux` files, are treated in the same
//! way: a run is repeated until they do not change any more.
//!
//! A run also ends early: when it reaches a state from which the last complete run
//! went on in the same way, it takes over the rest. See [`crate::tail`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use crate::constants::SPOTLESS;
use crate::host::{FileKind, Host, HostFile, ReadRecord};
use crate::origin::OriginTable;
use crate::snapshot::Snapshot;
use crate::state::{Config, Engine, Halt};
use crate::tail;

type Files = Arc<Mutex<BTreeMap<String, Arc<[u8]>>>>;

fn plain_name(name: &str) -> &str {
    name.strip_prefix("./").unwrap_or(name)
}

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

    fn modified(&mut self, name: &str) -> Option<i64> {
        self.host.modified(name)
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
    /// Pages at the end that were taken over from the last complete run.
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
    /// The files that the last complete run has written, and those of earlier runs that
    /// it has not written again.
    last_written: BTreeSet<String>,
    leftovers: BTreeSet<String>,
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
            last_written: BTreeSet::new(),
            leftovers: BTreeSet::new(),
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
        self.last_written.remove(name);
        self.leftovers.remove(name);
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        written.insert(name.to_owned(), data);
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
            if !self.keep_written_files() {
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
                    match self.take_over_the_rest(&mut files) {
                        Ok(true) => {
                            pass.pages = self.engine.pdf.pages.len();
                            pass.kept_pages = pass.pages - pages;
                            return (pass, Ok(()));
                        }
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
    /// this one with it.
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
        let junction = tail::compare(now, before, end, &mut present)?;
        let origins = &mut self.engine.origins;
        for later in self.tail[place + 1..].iter_mut().chain([&mut *end]) {
            junction.carry_over(later, origins, &mut present);
        }
        self.engine.restore(end);
        self.snapshots.extend(self.tail.drain(..).skip(place + 1));
        self.complete = self.snapshots.len();
        self.thin_out();
        Ok(true)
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
            if records.iter().all(|record| {
                let now = files.get(record, host.as_mut());
                record.is_still_valid(now.as_ref())
            }) {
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
        for (name, data) in &self.engine.outputs {
            written.insert(name.clone(), data.clone());
        }
        drop(written);
        let names = self.engine.outputs.keys().cloned().collect();
        let before = std::mem::replace(&mut self.last_written, names);
        self.leftovers.extend(before);
        self.leftovers
            .retain(|name| !self.last_written.contains(name));
        changed
    }

    /// Some documents write a file only if there is none, for example with the
    /// `filecontents` environment of LaTeX. A run that comes to this place again must
    /// not find what an older text has written there.
    fn drop_leftovers(&mut self) {
        if self.leftovers.is_empty() {
            return;
        }
        self.last_usable_snapshot();
        let reads = self.snapshots.last().map_or(&[][..], Snapshot::reads);
        let seen: BTreeSet<&str> = reads
            .iter()
            .map(|record| plain_name(&record.name))
            .collect();
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        self.leftovers.retain(|name| {
            let stays = seen.contains(name.as_str());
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

#[cfg(test)]
mod tests {
    use super::*;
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
        let options = SessionOptions {
            commands: 200,
            snapshots: 30,
            passes: 6,
        };
        let config = Config::default();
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
                    if let crate::pdf::page::PageOp::Rule { origin, .. } = op {
                        let place = engine.origins.resolve(std::mem::take(origin));
                        places.push(place.map(|(file, at)| (file.path.clone(), at)));
                    }
                }
                (ops, places)
            };
            assert_eq!(positions(a, one), positions(b, two), "page {index}: {what}");
        }
        assert_eq!(a.outputs, b.outputs, "files: {what}");
        assert_eq!(a.errors, b.errors, "errors: {what}");
        assert_eq!(a.reads.len(), b.reads.len(), "files read: {what}");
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
}
