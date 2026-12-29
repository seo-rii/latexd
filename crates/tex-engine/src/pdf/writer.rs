//! The file structure of a PDF: objects, compression and cross references.

use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::Arc;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use super::cache::PdfCache;

/// Collects numbered objects and writes the file.
#[derive(Debug, Default)]
pub struct PdfWriter {
    objects: Vec<Object>,
    /// `\pdfcompresslevel`
    pub compress_level: u32,
    /// `\pdfobjcompresslevel`: whether objects may go into object streams.
    pub object_streams: bool,
    /// At levels 1 and 2 the information dictionary stays outside object streams.
    pub(crate) separate_info: Option<usize>,
    pub version: (u8, u8),
    /// `\pdfsuppressptexinfo`
    pub hidden_info: i32,
    pub cache: PdfCache,
}

/// Counts in the finished cross-reference table or stream, excluding object zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ObjectCounts {
    pub total: usize,
    pub compressed: usize,
    pub streams: usize,
}

#[derive(Debug, Clone, Default)]
enum Object {
    #[default]
    Free,
    Plain(Vec<u8>),
    Stream {
        dictionary: Vec<u8>,
        data: Data,
        compressed: bool,
    },
}

/// Contents of a stream.
#[derive(Debug, Clone)]
pub enum Data {
    Own(Vec<u8>),
    Shared(Arc<[u8]>),
}

impl From<Vec<u8>> for Data {
    fn from(data: Vec<u8>) -> Self {
        Self::Own(data)
    }
}

impl From<Arc<[u8]>> for Data {
    fn from(data: Arc<[u8]>) -> Self {
        Self::Shared(data)
    }
}

impl std::ops::Deref for Data {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Own(data) => data,
            Self::Shared(data) => data,
        }
    }
}

/// Formats a number with at most `digits` decimals and no superfluous zeros.
pub fn number(value: f64, digits: usize) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let mut text = format!("{value:.digits$}");
    if text.contains('.') {
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    if text == "-0" { "0".into() } else { text }
}

pub fn compress(data: &[u8], level: u32) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(level.min(9)));
    encoder.write_all(data).expect("writing to memory");
    encoder.finish().expect("writing to memory")
}

/// Writes text as a PDF string, in UTF-16 when it is not ASCII.
pub fn text_string(text: &str) -> String {
    if text.is_ascii() {
        let mut out = String::from("(");
        for ch in text.chars() {
            match ch {
                '(' | ')' | '\\' => {
                    out.push('\\');
                    out.push(ch);
                }
                ' '..='~' => out.push(ch),
                _ => {
                    let _ = write!(out, "\\{:03o}", ch as u32);
                }
            }
        }
        out.push(')');
        return out;
    }
    let mut out = String::from("<FEFF");
    for unit in text.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
    out.push('>');
    out
}

impl PdfWriter {
    pub fn new(
        compress_level: u32,
        object_streams: bool,
        version: (u8, u8),
        cache: PdfCache,
    ) -> Self {
        Self {
            objects: Vec::new(),
            compress_level,
            object_streams: object_streams && version >= (1, 5),
            separate_info: None,
            version,
            hidden_info: 0,
            cache,
        }
    }

    /// Makes object numbers up to `count` exist, for numbers fixed elsewhere.
    pub fn reserve_through(&mut self, count: usize) {
        if self.objects.len() < count {
            self.objects.resize(count, Object::Free);
        }
    }

    pub fn reserve(&mut self) -> usize {
        self.objects.push(Object::Free);
        self.objects.len()
    }

    pub fn set(&mut self, number: usize, body: impl Into<Vec<u8>>) {
        self.reserve_through(number);
        self.objects[number - 1] = Object::Plain(body.into());
    }

    pub fn add(&mut self, body: impl Into<Vec<u8>>) -> usize {
        let number = self.reserve();
        self.set(number, body);
        number
    }

    /// `dictionary` is the inside of the stream dictionary, without `/Length`.
    /// The data is compressed unless the dictionary names a filter.
    pub fn set_stream(
        &mut self,
        number: usize,
        dictionary: impl Into<Vec<u8>>,
        data: impl Into<Data>,
    ) {
        self.reserve_through(number);
        let (dictionary, data) = (dictionary.into(), data.into());
        let has_filter = dictionary.windows(7).any(|window| window == b"/Filter");
        self.objects[number - 1] = if self.compress_level > 0 && !has_filter {
            let data = self.cache.compressed(&data, self.compress_level);
            Object::Stream {
                dictionary,
                data: Data::Shared(data),
                compressed: true,
            }
        } else {
            Object::Stream {
                dictionary,
                data,
                compressed: false,
            }
        };
    }

    pub fn add_stream(&mut self, dictionary: impl Into<Vec<u8>>, data: impl Into<Data>) -> usize {
        let number = self.reserve();
        self.set_stream(number, dictionary, data);
        number
    }

    pub fn is_set(&self, number: usize) -> bool {
        !matches!(
            self.objects.get(number.wrapping_sub(1)),
            None | Some(Object::Free)
        )
    }

    /// `trailer` holds the entries of the trailer besides `/Size`.
    pub fn finish(self, trailer: &str) -> Vec<u8> {
        self.finish_with_counts(trailer).0
    }

    pub(crate) fn finish_with_counts(mut self, trailer: &str) -> (Vec<u8>, ObjectCounts) {
        let mut out = format!("%PDF-{}.{}\n", self.version.0, self.version.1).into_bytes();
        out.extend_from_slice(b"%\xd0\xd4\xc5\xd8\n");
        let count = self.objects.len();
        let mut compressed = 0;
        // Kind and two values for each object, as in a cross reference stream.
        let mut entries = vec![(0_u8, 0_u32, 0_u16); count + 1];

        if self.object_streams {
            let small: Vec<usize> = (0..count)
                .filter(|&index| {
                    matches!(self.objects[index], Object::Plain(_))
                        && self.separate_info != Some(index + 1)
                })
                .collect();
            compressed = small.len();
            for chunk in small.chunks(100) {
                let holder = self.objects.len() + 1;
                let (mut index, mut body) = (String::new(), Vec::new());
                for (place, &object) in chunk.iter().enumerate() {
                    let Object::Plain(data) = std::mem::take(&mut self.objects[object]) else {
                        continue;
                    };
                    let _ = write!(index, "{} {} ", object + 1, body.len());
                    body.extend_from_slice(&data);
                    body.push(b'\n');
                    entries[object + 1] = (2, holder as u32, place as u16);
                }
                let dictionary =
                    format!("/Type /ObjStm\n/N {}\n/First {}", chunk.len(), index.len());
                let data = [index.as_bytes(), &body].concat();
                self.add_stream(dictionary, data);
                entries.push((0, 0, 0));
            }
        }

        for (index, object) in self.objects.iter().enumerate() {
            let offset = out.len() as u32;
            match object {
                Object::Free => continue,
                Object::Plain(body) => {
                    out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
                    out.extend_from_slice(body);
                    out.extend_from_slice(b"\nendobj\n");
                }
                Object::Stream {
                    dictionary,
                    data,
                    compressed,
                } => {
                    out.extend_from_slice(format!("{} 0 obj\n<<\n", index + 1).as_bytes());
                    out.extend_from_slice(dictionary);
                    let filter = if *compressed {
                        "\n/Filter /FlateDecode"
                    } else {
                        ""
                    };
                    out.extend_from_slice(
                        format!("\n/Length {}{filter}\n>>\nstream\n", data.len()).as_bytes(),
                    );
                    out.extend_from_slice(data);
                    out.extend_from_slice(b"\nendstream\nendobj\n");
                }
            }
            entries[index + 1] = (1, offset, 0);
        }

        let start = out.len();
        entries[0] = (0, 0, 65535);
        if self.object_streams {
            let number = entries.len();
            entries.push((1, start as u32, 0));
            let mut table = Vec::with_capacity(entries.len() * 7);
            for (kind, first, second) in &entries {
                table.push(*kind);
                table.extend_from_slice(&first.to_be_bytes());
                table.extend_from_slice(&second.to_be_bytes());
            }
            let filter = if self.compress_level > 0 {
                table = compress(&table, self.compress_level);
                "\n/Filter /FlateDecode"
            } else {
                ""
            };
            out.extend_from_slice(
                format!(
                    "{number} 0 obj\n<<\n/Type /XRef\n/Size {}\n/W [1 4 2]\n{trailer}\n\
                     /Length {}{filter}\n>>\nstream\n",
                    entries.len(),
                    table.len()
                )
                .as_bytes(),
            );
            out.extend_from_slice(&table);
            out.extend_from_slice(b"\nendstream\nendobj\n");
        } else {
            out.extend_from_slice(format!("xref\n0 {}\n", entries.len()).as_bytes());
            for (kind, offset, generation) in &entries {
                let state = if *kind == 1 { 'n' } else { 'f' };
                out.extend_from_slice(
                    format!("{offset:010} {generation:05} {state} \n").as_bytes(),
                );
            }
            out.extend_from_slice(
                format!("trailer\n<<\n/Size {}\n{trailer}\n>>\n", entries.len()).as_bytes(),
            );
        }
        out.extend_from_slice(format!("startxref\n{start}\n%%EOF\n").as_bytes());
        let counts = ObjectCounts {
            total: entries.len() - 1,
            compressed,
            streams: self.objects.len() - count,
        };
        (out, counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(object_streams: bool) -> lopdf::Document {
        let mut writer = PdfWriter::new(9, object_streams, (1, 5), PdfCache::default());
        let content = writer.add_stream("", b"0 0 10 10 re f".to_vec());
        let pages = writer.reserve();
        let page = writer.add(format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 100 100] /Contents {content} 0 R >>"
        ));
        writer.set(
            pages,
            format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"),
        );
        let unused = writer.reserve();
        assert!(!writer.is_set(unused));
        let catalog = writer.add(format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
        lopdf::Document::load_mem(&writer.finish(&format!("/Root {catalog} 0 R"))).unwrap()
    }

    #[test]
    fn both_file_layouts_can_be_read_back() {
        for object_streams in [false, true] {
            let document = sample(object_streams);
            let pages = document.get_pages();
            assert_eq!(pages.len(), 1);
            let content = document.get_page_content(pages[&1]);
            assert_eq!(content.trim_ascii(), b"0 0 10 10 re f");
        }
    }

    #[test]
    fn numbers_and_strings() {
        assert_eq!(number(1.5, 3), "1.5");
        assert_eq!(number(-0.0001, 3), "0");
        assert_eq!(number(100.0, 3), "100");
        assert_eq!(number(0.12345, 4), "0.1235");
        assert_eq!(text_string("a(b)"), "(a\\(b\\))");
        assert_eq!(text_string("é"), "<FEFF00E9>");
    }
}
