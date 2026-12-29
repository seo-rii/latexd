//! Which part of the input made which part of a page.

use std::sync::Arc;

use crate::pdf::page::{Page, PageOp, PageRect};
use crate::state::Engine;

/// Characters next to each other on one line whose sources are next to each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRun {
    /// The name of the file as the host gave it.
    pub file: Arc<str>,
    /// Bytes `start..end` of the file.
    pub start: u32,
    pub end: u32,
    pub rect: PageRect,
}

/// Bytes that a run may skip: commands, comments and line ends in a paragraph.
const MAX_GAP: u32 = 80;

impl Engine {
    /// The runs of a page in the order in which they were set. `wanted` selects
    /// files, for example those of the project.
    pub fn source_runs(&self, page: &Page, wanted: &dyn Fn(&str) -> bool) -> Vec<SourceRun> {
        let mut runs = Vec::new();
        let mut open: Option<(SourceRun, i32)> = None;
        for op in &page.ops {
            let (rect, origin, v) = match op {
                #[cfg(feature = "opentype")]
                PageOp::Native(run) => {
                    let ends = run.cluster_ends();
                    let positions = run
                        .word
                        .text
                        .char_indices()
                        .map(|(at, _)| at)
                        .collect::<Vec<_>>();
                    for glyph in run.word.glyphs.iter() {
                        let start = glyph.cluster as usize;
                        let Some(&end) = ends.get(&start) else {
                            continue;
                        };
                        let metrics = run.font.glyph(glyph.id);
                        let h = run.h.saturating_add(glyph.x);
                        let v = run.v.saturating_add(glyph.y);
                        let rect = PageRect {
                            left: h.saturating_add(metrics.left.min(0)),
                            top: v.saturating_sub(metrics.height),
                            right: h
                                .saturating_add(metrics.width)
                                .saturating_sub(metrics.right.min(0)),
                            bottom: v.saturating_add(metrics.depth),
                        };
                        // A ligature can map several source characters to one glyph.
                        let first = positions.partition_point(|&k| k < start);
                        // An explicit glyph has one command origin and no source scalar.
                        let last = if run.word.text.is_empty() {
                            1
                        } else {
                            positions.partition_point(|&k| k < end)
                        };
                        if let Some(origins) = run.word.origins.get(first..last) {
                            for &origin in origins {
                                self.add_to_run(&mut runs, &mut open, rect, origin, run.v, wanted);
                            }
                        }
                    }
                    continue;
                }
                PageOp::Chars {
                    font,
                    v,
                    start,
                    end,
                } => {
                    for char in &page.chars[*start as usize..*end as usize] {
                        let info = self.char_info(*font, i32::from(char.code));
                        let size = info.b1();
                        let rect = PageRect {
                            left: char.h,
                            top: v - self.char_height(*font, size),
                            right: char.h + self.char_width(*font, info),
                            bottom: v + self.char_depth(*font, size),
                        };
                        self.add_to_run(&mut runs, &mut open, rect, char.origin, *v, wanted);
                    }
                    continue;
                }
                PageOp::Rule {
                    h,
                    v,
                    width,
                    height,
                    origin,
                }
                | PageOp::Object {
                    h,
                    v,
                    width,
                    height,
                    origin,
                    ..
                } => (
                    PageRect {
                        left: *h,
                        top: v - height,
                        right: h + width,
                        bottom: *v,
                    },
                    *origin,
                    *v,
                ),
                _ => continue,
            };
            self.add_to_run(&mut runs, &mut open, rect, origin, v, wanted);
        }
        runs.extend(open.map(|(run, _)| run));
        if page.mag.is_some() {
            // Merge adjacent characters before rounding to the physical page.
            for run in &mut runs {
                let rect = &mut run.rect;
                rect.left = page.magnify(rect.left) as i32;
                rect.top = page.magnify(rect.top) as i32;
                rect.right = page.magnify(rect.right) as i32;
                rect.bottom = page.magnify(rect.bottom) as i32;
            }
        }
        runs
    }

    fn add_to_run(
        &self,
        runs: &mut Vec<SourceRun>,
        open: &mut Option<(SourceRun, i32)>,
        rect: PageRect,
        origin: u32,
        v: i32,
        wanted: &dyn Fn(&str) -> bool,
    ) {
        let Some((file, at)) = self.origins.resolve(origin) else {
            return;
        };
        let end = at + 1;
        #[cfg(feature = "opentype")]
        let end = if self.unicode {
            self.origins.character_end(&file.path, at)
        } else {
            end
        };
        if let Some((run, line)) = open
            && *line == v
            && run.file == file.path
            && end >= run.end
            && at < run.end + MAX_GAP
            && rect.left >= run.rect.left
        {
            run.end = run.end.max(end);
            run.rect.top = run.rect.top.min(rect.top);
            run.rect.right = run.rect.right.max(rect.right);
            run.rect.bottom = run.rect.bottom.max(rect.bottom);
            return;
        }
        runs.extend(open.take().map(|(run, _)| run));
        if wanted(&file.path) {
            let run = SourceRun {
                file: file.path.clone(),
                start: at,
                end,
                rect,
            };
            *open = Some((run, v));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{FileKind, Host, HostFile};
    use crate::state::Config;

    const TEXT: &str = r"\catcode`\{=1 \catcode`\}=2 \catcode`\#=6 \pdfoutput=1
\font\f=cmr10 \f \hsize=300pt \vsize=300pt \hoffset=-1in \def\word{fine}
\shipout\vbox{\hbox{one two}\hbox{\word}}\end
";

    struct Files;

    impl Host for Files {
        fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
            let data: &[u8] = match (name, kind) {
                ("main.tex", _) => TEXT.as_bytes(),
                ("cmr10.tfm", _) => include_bytes!("../../tex-fonts/assets/classic/tfm/cmr10.tfm"),
                _ => return None,
            };
            Some(HostFile {
                path: name.into(),
                data: data.into(),
            })
        }
    }

    #[test]
    fn runs_point_to_the_words_of_the_file() {
        let run = || {
            let mut engine = Engine::initex(Config::default(), Some(Box::new(Files)));
            engine.run("main.tex");
            let page = engine.pdf.pages.get(0).unwrap().clone();
            assert!(engine.source_runs(&page, &|_| false).is_empty());
            engine.source_runs(&page, &|name| name == "main.tex")
        };
        let runs = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(run)
            .unwrap()
            .join()
            .unwrap();
        let words: Vec<&str> = runs
            .iter()
            .map(|run| &TEXT[run.start as usize..run.end as usize])
            .collect();
        assert_eq!(words, ["one two", "fine"]);
        assert!(runs[0].rect.right > runs[0].rect.left + (30 << 16));
        assert!(runs[1].rect.top >= runs[0].rect.bottom);
    }
}
