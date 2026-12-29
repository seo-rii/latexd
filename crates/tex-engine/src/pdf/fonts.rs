//! From TeX fonts to font programs, through virtual fonts and the font map.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use super::bitmap::{self, Bitmap};
use super::cache::PdfCache;
use super::fontmap::{FontMap, FontMapEntry};
use super::type1::Type1Font;
use super::vf::{VfOp, VirtualFont};
use crate::host::{FileKind, Host};

/// Character widths of a TFM file, in 2^-20 of the font size.
#[derive(Debug, Clone, Default)]
pub struct TfmWidths {
    /// In scaled points.
    pub design_size: i32,
    pub widths: Vec<i32>,
    pub heights: Vec<i32>,
    pub depths: Vec<i32>,
    /// Interword space, how much it can shrink, and the height of an x.
    pub space: i32,
    pub space_shrink: i32,
    pub x_height: i32,
}

impl TfmWidths {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let half = |at: usize| {
            Some(usize::from(u16::from_be_bytes(
                data.get(2 * at..2 * at + 2)?.try_into().ok()?,
            )))
        };
        let (header, first, last) = (half(1)?, half(2)?, half(3)?);
        let info = 24 + 4 * header;
        let design_size = i32::from_be_bytes(data.get(28..32)?.try_into().ok()?) >> 4;
        let count = (last + 1).checked_sub(first)?;
        let table = info + 4 * count;
        let word = |at: usize| Some(i32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
        let mut metrics = Self::empty(design_size);
        let [heights, depths] = [half(4)?, half(4)? + half(5)?].map(|words| table + 4 * words);
        for index in 0..count.min(256usize.saturating_sub(first)) {
            let char = info + 4 * index;
            let place = usize::from(*data.get(char + 1)?);
            metrics.widths[first + index] = word(table + 4 * usize::from(*data.get(char)?))?;
            metrics.heights[first + index] = word(heights + 4 * (place / 16))?;
            metrics.depths[first + index] = word(depths + 4 * (place % 16))?;
        }
        let lengths: usize = (4..11).map(half).sum::<Option<usize>>()?;
        let param = |number: usize| match half(11) {
            Some(params) if number <= params => word(table + 4 * (lengths + number - 1)),
            _ => None,
        };
        metrics.space = param(2).unwrap_or(0);
        metrics.space_shrink = param(4).unwrap_or(0);
        metrics.x_height = param(5).unwrap_or(0);
        Some(metrics)
    }

    fn empty(design_size: i32) -> Self {
        Self {
            design_size,
            widths: vec![0; 256],
            heights: vec![0; 256],
            depths: vec![0; 256],
            ..Self::default()
        }
    }
}

/// The product of a size and a fraction with 20 bits after the point.
fn scale(size: i32, fraction: i32) -> i32 {
    ((i64::from(size) * i64::from(fraction)) >> 20) as i32
}

/// The characters of a font without outlines, for one size.
#[derive(Debug, Clone)]
pub struct BitmapFont {
    /// Like `cmr10.600pk`.
    pub name: String,
    /// Side of a pixel in thousandths of the font size.
    pub pixel: f64,
    pub chars: BTreeMap<u8, Bitmap>,
}

/// A font program with its encoding.
#[derive(Debug, Clone)]
pub struct FontProgram {
    /// Resolved by the host when the font was read, for the transcript.
    pub path: Arc<str>,
    pub entry: FontMapEntry,
    pub type1: Option<Arc<Type1Font>>,
    /// Whole contents of a font that is not Type 1.
    pub other: Option<Arc<[u8]>>,
    pub bitmap: Option<BitmapFont>,
    /// Glyph names by character code.
    pub encoding: Arc<Vec<Option<String>>>,
}

/// What a TFM name stands for.
#[derive(Debug, Clone)]
enum Resolved {
    Virtual(Arc<VirtualFont>, Vec<usize>),
    Real,
}

/// A font of the output: a TFM file at one size.
#[derive(Debug, Clone)]
pub struct RealFont {
    pub tfm: String,
    pub size: i32,
    /// Horizontal scale of microtype expansion, in thousandths beyond 1000.
    pub expand: i32,
    pub program: Option<Arc<FontProgram>>,
    pub widths: Arc<TfmWidths>,
    resolved: Option<Resolved>,
}

/// A placed glyph of a real font.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    pub font: usize,
    pub code: u8,
    pub h: i32,
    pub v: i32,
}

/// What a character of a virtual font draws.
#[derive(Debug, Clone, PartialEq)]
pub enum Drawn {
    Glyph(Glyph),
    Rule {
        h: i32,
        v: i32,
        width: i32,
        height: i32,
    },
    Special {
        h: i32,
        v: i32,
        data: Arc<[u8]>,
    },
}

/// Finds fonts and remembers them.
pub struct FontSet<'a> {
    host: Option<&'a mut (dyn Host + Send + 'static)>,
    pub map: FontMap,
    pub fonts: Vec<RealFont>,
    index: HashMap<(String, i32, i32), usize>,
    programs: HashMap<String, Option<Arc<FontProgram>>>,
    pub cache: PdfCache,
    /// Pixels per inch in bitmap fonts.
    pub bitmap_resolution: i32,
    /// TFM names without a font program.
    pub missing: BTreeSet<String>,
}

impl<'a> FontSet<'a> {
    pub fn new(
        host: Option<&'a mut (dyn Host + Send + 'static)>,
        map: FontMap,
        cache: PdfCache,
    ) -> Self {
        Self {
            host,
            map,
            fonts: Vec::new(),
            index: HashMap::new(),
            programs: HashMap::new(),
            cache,
            bitmap_resolution: 600,
            missing: BTreeSet::new(),
        }
    }

    pub fn read(&mut self, name: &str, kind: FileKind) -> Option<Arc<[u8]>> {
        Some(self.host.as_mut()?.read(name, kind)?.data)
    }

    /// The number of the font `tfm` at `size` scaled points.
    pub fn font(&mut self, tfm: &str, size: i32, expand: i32) -> usize {
        let key = (tfm.to_owned(), size, expand);
        if let Some(&number) = self.index.get(&key) {
            return number;
        }
        let widths = self
            .read(&format!("{tfm}.tfm"), FileKind::Tfm)
            .and_then(|data| TfmWidths::parse(&data))
            .unwrap_or_else(|| TfmWidths::empty(0));
        let number = self.fonts.len();
        self.fonts.push(RealFont {
            tfm: tfm.to_owned(),
            size,
            expand,
            program: None,
            widths: Arc::new(widths),
            resolved: None,
        });
        self.index.insert(key, number);
        number
    }

    fn resolve(&mut self, number: usize) -> Resolved {
        if let Some(resolved) = &self.fonts[number].resolved {
            return resolved.clone();
        }
        let RealFont {
            tfm, size, expand, ..
        } = self.fonts[number].clone();
        // Set first, so that a virtual font that refers to itself ends here.
        self.fonts[number].resolved = Some(Resolved::Real);
        let virtual_font = self
            .read(&format!("{tfm}.vf"), FileKind::VirtualFont)
            .and_then(|data| VirtualFont::parse(&data));
        let resolved = match virtual_font {
            Some(font) => {
                let locals = font
                    .fonts
                    .iter()
                    .map(|local| self.font(&local.name, scale(size, local.scaled), expand))
                    .collect();
                Resolved::Virtual(Arc::new(font), locals)
            }
            None => {
                self.fonts[number].program = self.program(number);
                Resolved::Real
            }
        };
        self.fonts[number].resolved = Some(resolved.clone());
        resolved
    }

    /// The font program of a font: that of the font map, or else a bitmap font.
    fn program(&mut self, number: usize) -> Option<Arc<FontProgram>> {
        let font = &self.fonts[number];
        let (tfm, size, design_size) = (font.tfm.clone(), font.size, font.widths.design_size);
        let mut key = tfm.clone();
        let outlines = self.map.lookup(&tfm).is_some();
        if !outlines && design_size > 0 {
            let resolution =
                f64::from(self.bitmap_resolution) * f64::from(size) / f64::from(design_size);
            key = format!("{tfm}.{}pk", resolution.round());
        }
        if let Some(program) = self.programs.get(&key) {
            return program.clone();
        }
        let program = if outlines {
            self.find_program(&tfm)
        } else {
            self.bitmap_font(&key, size)
        };
        let program = program.map(Arc::new);
        if program.is_none() {
            self.missing.insert(tfm);
        }
        self.programs.insert(key, program.clone());
        program
    }

    fn bitmap_font(&mut self, name: &str, size: i32) -> Option<FontProgram> {
        let file = self.host.as_mut()?.read(name, FileKind::Bitmap)?;
        let chars = bitmap::parse(&file.data)?;
        let points = f64::from(size) / 65536.0;
        let bitmap = BitmapFont {
            name: name.to_owned(),
            pixel: 72.27 / f64::from(self.bitmap_resolution) / points * 1000.0,
            chars,
        };
        Some(FontProgram {
            path: file.path,
            entry: FontMapEntry {
                extend: 1.0,
                ..FontMapEntry::default()
            },
            type1: None,
            other: None,
            bitmap: Some(bitmap),
            encoding: Arc::new(vec![None; 256]),
        })
    }

    fn find_program(&mut self, tfm: &str) -> Option<FontProgram> {
        let entry = self.map.lookup(tfm)?;
        let file = entry.font_file.clone()?;
        let encoding = entry
            .encoding_file
            .clone()
            .and_then(|name| self.encoding(&name));
        let is_type1 = file.ends_with(".pfb") || file.ends_with(".pfa");
        if is_type1 {
            let source = self.host.as_mut()?.read(&file, FileKind::Type1)?;
            let type1 = self.cache.type1(&file, source.data)?;
            let encoding = encoding.unwrap_or_else(|| Arc::new(type1.encoding.clone()));
            return Some(FontProgram {
                path: source.path,
                entry,
                type1: Some(type1),
                other: None,
                bitmap: None,
                encoding,
            });
        }
        let source = self.host.as_mut()?.read(&file, FileKind::TrueType)?;
        let encoding = encoding.unwrap_or_else(|| Arc::new(vec![None; 256]));
        Some(FontProgram {
            path: source.path,
            entry,
            type1: None,
            other: Some(source.data),
            bitmap: None,
            encoding,
        })
    }

    fn encoding(&mut self, file: &str) -> Option<Arc<Vec<Option<String>>>> {
        let data = self.read(file, FileKind::Encoding)?;
        Some(self.cache.encoding(file, data))
    }

    /// Draws one character: directly, or by running its packet.
    pub fn draw(&mut self, glyph: Glyph, out: &mut Vec<Drawn>) {
        self.draw_nested(glyph, out, 0);
    }

    fn draw_nested(&mut self, glyph: Glyph, out: &mut Vec<Drawn>, depth: usize) {
        let Resolved::Virtual(font, locals) = self.resolve(glyph.font) else {
            out.push(Drawn::Glyph(glyph));
            return;
        };
        let Some(packet) = font.chars.get(&glyph.code).cloned().filter(|_| depth < 10) else {
            return;
        };
        let size = self.fonts[glyph.font].size;
        let (mut h, mut v) = (glyph.h, glyph.v);
        let mut stack = Vec::new();
        let mut current = locals.first().copied();
        for op in packet.iter() {
            match op {
                VfOp::Set(code) | VfOp::Put(code) => {
                    let Some(local) = current else { continue };
                    self.draw_nested(
                        Glyph {
                            font: local,
                            code: *code,
                            h,
                            v,
                        },
                        out,
                        depth + 1,
                    );
                    if matches!(op, VfOp::Set(_)) {
                        h += self.width(local, *code);
                    }
                }
                VfOp::Rule {
                    height,
                    width,
                    advance,
                } => {
                    let (width, height) = (scale(size, *width), scale(size, *height));
                    if width > 0 && height > 0 {
                        out.push(Drawn::Rule {
                            h,
                            v,
                            width,
                            height,
                        });
                    }
                    if *advance {
                        h += width;
                    }
                }
                VfOp::Push => stack.push((h, v)),
                VfOp::Pop => (h, v) = stack.pop().unwrap_or((h, v)),
                VfOp::Right(distance) => h += scale(size, *distance),
                VfOp::Down(distance) => v += scale(size, *distance),
                VfOp::Font(index) => current = locals.get(*index).copied(),
                VfOp::Special(data) => out.push(Drawn::Special {
                    h,
                    v,
                    data: data.clone(),
                }),
            }
        }
    }

    /// The width of a character in scaled points, including expansion.
    pub fn width(&self, font: usize, code: u8) -> i32 {
        let font = &self.fonts[font];
        let width = scale(font.size, font.widths.widths[usize::from(code)]);
        if font.expand == 0 {
            width
        } else {
            (i64::from(width) * i64::from(1000 + font.expand) / 1000) as i32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::HostFile;

    struct Files;

    impl Host for Files {
        fn read(&mut self, name: &str, _kind: FileKind) -> Option<HostFile> {
            let data: Vec<u8> = match name {
                "cmr10.tfm" => {
                    include_bytes!("../../../tex-fonts/assets/classic/tfm/cmr10.tfm").to_vec()
                }
                "cmr10.pfb" => {
                    include_bytes!("../../../tex-fonts/assets/classic/type1/cmr10.pfb").to_vec()
                }
                "virt.vf" => {
                    let mut data = vec![247, 202, 0, 0, 0, 0, 0, 0, 160, 0, 0];
                    data.extend([243, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 160, 0, 0, 0, 5]);
                    data.extend(b"cmr10");
                    // "x" is A, a move down by 1/16 of the size, and B.
                    data.extend([6, b'x', 0, 0, 0, b'A', 159, 1, 0, 0, b'B', 248]);
                    data
                }
                _ => return None,
            };
            Some(HostFile {
                path: name.into(),
                data: data.into(),
            })
        }
    }

    #[test]
    fn virtual_characters_become_glyphs_of_real_fonts() {
        let mut host = Files;
        let map = FontMap::new(b"cmr10 CMR10 <cmr10.pfb\n");
        let mut set = FontSet::new(Some(&mut host), map, PdfCache::default());
        let size = 10 << 16;
        let font = set.font("virt", size, 0);
        let mut out = Vec::new();
        set.draw(
            Glyph {
                font,
                code: b'x',
                h: 100,
                v: 200,
            },
            &mut out,
        );
        let cmr = set.font("cmr10", size, 0);
        let a = set.width(cmr, b'A');
        // 7.50002 pt
        assert_eq!(a, 491_521);
        assert_eq!(
            out,
            [
                Drawn::Glyph(Glyph {
                    font: cmr,
                    code: b'A',
                    h: 100,
                    v: 200
                }),
                Drawn::Glyph(Glyph {
                    font: cmr,
                    code: b'B',
                    h: 100 + a,
                    v: 200 + size / 16
                }),
            ]
        );
        let program = set.fonts[cmr].program.as_ref().unwrap();
        assert_eq!(program.encoding[65].as_deref(), Some("A"));
        out.clear();
        let unknown = set.font("nothing", size, 0);
        set.draw(
            Glyph {
                font: unknown,
                code: 1,
                h: 0,
                v: 0,
            },
            &mut out,
        );
        assert_eq!(out.len(), 1);
        assert!(set.missing.contains("nothing"));
    }
}
