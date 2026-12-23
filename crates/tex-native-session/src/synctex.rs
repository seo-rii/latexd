//! Reads the positions of source lines from an engine's SyncTeX output.

use std::collections::BTreeMap;

use camino::{Utf8Path, Utf8PathBuf};

use crate::platform;

/// Scaled points per PostScript point.
const SCALED_POINTS: f64 = 65_781.76;

/// The part of one typeset line that came from one source line. Coordinates are
/// in PostScript points from the top left corner of the page.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncItem {
    pub file: Utf8PathBuf,
    /// One-based source line.
    pub line: u32,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

#[derive(Default)]
struct TypesetLine {
    top: i64,
    bottom: i64,
    /// Horizontal extent by input tag and source line, in order of appearance.
    segments: Vec<((u32, u32), i64, i64)>,
}

impl TypesetLine {
    fn add(&mut self, source: (u32, u32), left: i64, right: i64) {
        // Adjacent words of one source line share a segment.
        match self.segments.last_mut() {
            Some((last, start, end)) if *last == source => {
                *start = (*start).min(left);
                *end = (*end).max(right);
            }
            _ => self.segments.push((source, left, right)),
        }
    }
}

/// Returns the items of each page. Files outside `root` are left out.
pub fn parse_synctex(contents: &[u8], root: &Utf8Path) -> Vec<Vec<SyncItem>> {
    let mut files = BTreeMap::<u32, Utf8PathBuf>::new();
    let (mut unit, mut offset_x, mut offset_y) = (1.0f64, 0i64, 0i64);
    let mut pages = Vec::new();
    let mut page: Option<Vec<SyncItem>> = None;
    // `None` stands for a vertical box.
    let mut boxes: Vec<Option<TypesetLine>> = Vec::new();
    for line in contents.split(|byte| *byte == b'\n') {
        let Some((&kind, rest)) = line.split_first() else {
            continue;
        };
        if page.is_none() {
            let Ok(line) = std::str::from_utf8(line) else {
                continue;
            };
            if let Some(value) = line.strip_prefix("Unit:") {
                unit = value.trim().parse().unwrap_or(1.0);
            } else if let Some(value) = line.strip_prefix("X Offset:") {
                offset_x = value.trim().parse().unwrap_or(0);
            } else if let Some(value) = line.strip_prefix("Y Offset:") {
                offset_y = value.trim().parse().unwrap_or(0);
            } else if kind == b'{' {
                page = Some(Vec::new());
                boxes.clear();
                continue;
            }
        }
        if let Some(input) = line.strip_prefix(b"Input:") {
            if let Some((tag, path)) = std::str::from_utf8(input)
                .ok()
                .and_then(|input| input.split_once(':'))
                && let Ok(tag) = tag.parse()
                && let Some(path) = project_path(path, root)
            {
                files.insert(tag, path);
            }
            continue;
        }
        let Some(items) = page.as_mut() else {
            continue;
        };
        match kind {
            b'}' => pages.extend(page.take()),
            b'[' => boxes.push(None),
            b'(' => {
                let Some(record) = Record::parse(rest) else {
                    boxes.push(None);
                    continue;
                };
                let top = record.y - record.height;
                let bottom = record.y + record.depth;
                if let Some(Some(outer)) = boxes.last_mut() {
                    // A box within a line, such as a formula, belongs to the line.
                    outer.top = outer.top.min(top);
                    outer.bottom = outer.bottom.max(bottom);
                    let outer = std::mem::take(outer);
                    boxes.push(Some(outer));
                } else {
                    boxes.push(Some(TypesetLine {
                        top,
                        bottom,
                        segments: Vec::new(),
                    }));
                }
            }
            b')' => {
                let Some(finished) = boxes.pop().flatten() else {
                    continue;
                };
                if let Some(Some(outer)) = boxes.last_mut() {
                    *outer = finished;
                    continue;
                }
                let scale =
                    |value: i64, offset: i64| (value + offset) as f64 * unit / SCALED_POINTS;
                for ((tag, line), left, right) in finished.segments {
                    if let Some(file) = files.get(&tag) {
                        items.push(SyncItem {
                            file: file.clone(),
                            line,
                            left: scale(left, offset_x),
                            right: scale(right, offset_x),
                            top: scale(finished.top, offset_y),
                            bottom: scale(finished.bottom, offset_y),
                        });
                    }
                }
            }
            b']' => {
                boxes.pop();
            }
            b'x' | b'k' | b'g' | b'$' | b'h' | b'v' | b'r' => {
                if let (Some(Some(line)), Some(record)) = (boxes.last_mut(), Record::parse(rest)) {
                    let width = if matches!(kind, b'h' | b'v' | b'r') {
                        record.width.max(0)
                    } else {
                        0
                    };
                    line.add(record.source, record.x, record.x + width);
                }
            }
            _ => {}
        }
    }
    pages
}

struct Record {
    source: (u32, u32),
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    depth: i64,
}

impl Record {
    /// `tag,line[,column]:x,y[:width[,height,depth]]`
    fn parse(record: &[u8]) -> Option<Self> {
        let mut parts = std::str::from_utf8(record).ok()?.split(':');
        let mut source = parts.next()?.split(',');
        let source = (source.next()?.parse().ok()?, source.next()?.parse().ok()?);
        let mut position = parts.next()?.split(',').map(str::parse);
        let (x, y) = (position.next()?.ok()?, position.next()?.ok()?);
        let mut size = parts
            .next()
            .unwrap_or_default()
            .split(',')
            .map(|value| value.parse().unwrap_or(0));
        Some(Self {
            source,
            x,
            y,
            width: size.next().unwrap_or(0),
            height: size.next().unwrap_or(0),
            depth: size.next().unwrap_or(0),
        })
    }
}

fn project_path(path: &str, root: &Utf8Path) -> Option<Utf8PathBuf> {
    let mut resolved = Utf8PathBuf::new();
    for component in platform::to_host(path).components() {
        match component {
            camino::Utf8Component::ParentDir => {
                resolved.pop();
            }
            camino::Utf8Component::CurDir => {}
            component => resolved.push(component),
        }
    }
    // On Windows, a path without a drive is not absolute.
    if resolved.has_root() {
        resolved = resolved.strip_prefix(root).ok()?.to_owned();
    }
    Some(platform::slashes(resolved))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typeset_lines_are_split_by_source_line_and_absorb_inner_boxes() {
        let root = if cfg!(windows) { "C:/work" } else { "/work" };
        let contents = format!(
            "SyncTeX Version:1\nInput:1:{root}/./a.tex\nInput:2:/usr/share/x.sty\n\
            Output:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:65781\nContent:\n!10\n{{1\n\
            [1,9:0,0:9,9,9\n(1,4:657818,1315635:6578176,657818,65782\n\
            h1,3:657818,1315635:65782,0,0\nx1,3:1315635,1315635\n\
            (1,4:1315635,1315635:65782,1315635,0\nx1,4:1973453,1315635\n)\n\
            x2,7:2000000,1315635\n)\n]\n}}1\n!10\n{{2\n}}2\nPostamble:\n"
        );
        let pages = parse_synctex(contents.as_bytes(), Utf8Path::new(root));
        assert_eq!(pages.len(), 2);
        assert!(pages[1].is_empty());
        let rounded = pages[0]
            .iter()
            .map(|item| {
                (
                    item.file.as_str(),
                    item.line,
                    [item.left, item.top, item.right, item.bottom].map(|value| value.round()),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rounded,
            [
                ("a.tex", 3, [10.0, 1.0, 20.0, 22.0]),
                ("a.tex", 4, [30.0, 1.0, 30.0, 22.0]),
            ]
        );
    }
}
