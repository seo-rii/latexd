//! Only use sheet membership and source lines from SyncTeX. Coordinates,
//! generated files and paths outside the immutable capture are not anchors.
use super::*;
use flate2::read::MultiGzDecoder;
use hmr_protocol::PagePreviewArtifact;
use std::{fs, io::Read};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_INPUTS: usize = 16_384;
const MAX_LOCATIONS: usize = 250_000;

pub(crate) fn collect_external(
    pdf: &Utf8Path,
    root: &Utf8Path,
    files: &BTreeMap<Utf8PathBuf, String>,
    pages: &[PagePreviewArtifact],
) -> Option<BTreeMap<String, PageAnchors>> {
    if pages.is_empty() {
        return None;
    }
    let compressed = pdf.with_extension("synctex.gz");
    let (path, gzip) = if compressed.exists() {
        (compressed, true)
    } else {
        (pdf.with_extension("synctex"), false)
    };
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let file = fs::File::open(path).ok()?.take(MAX_BYTES);
    let input: Box<dyn Read> = if gzip {
        Box::new(MultiGzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let mut trace = String::new();
    if input.take(MAX_BYTES + 1).read_to_string(&mut trace).ok()? as u64 > MAX_BYTES {
        return None;
    }
    let ids = pages.iter().map(|p| p.page_id.as_str()).collect::<Vec<_>>();
    from_synctex(&trace, root, files, &ids)
}

pub(super) fn from_synctex(
    trace: &str,
    root: &Utf8Path,
    files: &BTreeMap<Utf8PathBuf, String>,
    ids: &[&str],
) -> Option<BTreeMap<String, PageAnchors>> {
    let mut records = trace.lines();
    if records.next()? != "SyncTeX Version:1" {
        return None;
    }
    let mut inputs = BTreeMap::new();
    let mut positions = BTreeMap::<&Utf8PathBuf, BTreeSet<(usize, usize)>>::new();
    let mut count = 0;
    let mut completed = 0;
    let mut sheet = None;
    let mut content = false;
    let mut postamble = false;
    for record in records {
        if let Some(input) = record.strip_prefix("Input:") {
            // TeX may first open a chapter after the preceding sheet closed.
            let (tag, name) = input.split_once(':')?;
            let tag = tag.parse::<u32>().ok()?;
            let name = Utf8Path::new(name);
            let relative = if name.has_root() {
                name.strip_prefix(root).ok()
            } else {
                Some(name.strip_prefix(".").unwrap_or(name))
            };
            // Never open a path supplied by the trace, even to canonicalize it.
            let path = relative.and_then(|p| files.get_key_value(p).map(|(path, _)| path));
            if inputs.len() >= MAX_INPUTS || inputs.insert(tag, path).is_some() {
                return None;
            }
        } else if record == "Content:" {
            if content {
                return None;
            }
            content = true;
        } else if record == "Postamble:" {
            postamble = true;
            break;
        } else if let Some(n) = record.strip_prefix('{') {
            if !content
                || sheet.is_some()
                || completed >= ids.len()
                || n.parse::<usize>().ok()? != completed + 1
            {
                return None;
            }
            sheet = Some(completed);
        } else if let Some(n) = record.strip_prefix('}') {
            if n.parse::<usize>().ok()? != sheet.take()? + 1 {
                return None;
            }
            completed += 1;
        } else if let Some(index) = sheet {
            // Horizontal boxes and their material have tag,line[,column]
            // fields. Ignore enclosing vertical boxes and form definitions.
            if !record.starts_with(['(', 'h', 'x', 'k', 'g', '$', 'r']) {
                continue;
            }
            let mut fields = record[1..].split_once(':')?.0.split(',');
            let tag = fields.next()?.parse::<u32>().ok()?;
            let Some(&Some(path)) = inputs.get(&tag) else {
                continue;
            };
            let line = fields.next()?.parse::<usize>().ok()?;
            if line > 0 && positions.entry(path).or_default().insert((line, index)) {
                count += 1;
                if count > MAX_LOCATIONS {
                    return None;
                }
            }
        }
    }
    if !postamble || sheet.is_some() || completed != ids.len() {
        return None;
    }
    let mut owners = Owners::default();
    for (path, locations) in positions {
        let mut locations = locations.into_iter().peekable();
        for (line, text) in files[path].lines().enumerate() {
            if locations.peek().is_none() {
                break;
            }
            if locations.peek().is_none_or(|(n, _)| *n != line + 1) {
                continue;
            }
            let text = text.trim();
            // Page furniture often points at the command that flushed the
            // sheet. Neither the page number nor a bare break identifies it.
            let key = match text.split('%').next().unwrap_or_default().trim_end() {
                "" | r"\newpage" | r"\clearpage" | r"\cleardoublepage" | r"\end{document}" => None,
                _ => Some(source_key(path, text)),
            };
            while let Some((_, index)) = locations.next_if(|(n, _)| *n == line + 1) {
                if let Some(hash) = key {
                    owners.record(Kind::Source, hash, index);
                }
            }
        }
    }
    Some(owners.finish(|index| ids[index].to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    #[test]
    fn sidecars_are_optional_bounded_and_prefer_the_compressed_trace() {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(directory.path()).unwrap();
        let pdf = root.join("main.paper.pdf");
        let files = BTreeMap::from([("main.paper.tex".into(), "First\nSecond\n".into())]);
        let pages = [PagePreviewArtifact {
            page_id: "id".into(),
            pdf_url: "main.paper.pdf".into(),
            svg_url: None,
        }];
        let anchors = || collect_external(&pdf, root, &files, &pages);
        assert!(anchors().is_none());
        let trace =
            "SyncTeX Version:1\nInput:1:main.paper.tex\nContent:\n{1\nx1,1:9,9\n}1\nPostamble:\n";
        fs::write(root.join("main.paper.synctex"), trace).unwrap();
        let plain = anchors().unwrap();
        assert_eq!(plain["id"].sources.len(), 1);
        let zipped = root.join("main.paper.synctex.gz");
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder
            .write_all(trace.replace("x1,1", "x1,2").as_bytes())
            .unwrap();
        let compressed = encoder.finish().unwrap();
        fs::write(&zipped, &compressed).unwrap();
        let second = anchors().unwrap();
        assert_ne!(plain["id"].sources, second["id"].sources);
        fs::write(&zipped, &compressed[..compressed.len() - 3]).unwrap();
        assert!(anchors().is_none());
        fs::File::create(&zipped)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(anchors().is_none());
    }
}
