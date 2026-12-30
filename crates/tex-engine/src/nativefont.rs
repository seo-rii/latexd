//! Native OpenType font definitions and the expandable queries of XeTeX.

use std::sync::Arc;

use tex_opentype::{Face, FontPlace, FontRequest, Instance, Tag};

use crate::constants::*;
use crate::extcodes::Primitive;
use crate::fonts::FONT_MEM_SIZE;
use crate::host::FileKind;
use crate::state::*;
use crate::strings::EMPTY_STRING;

const FONT_TYPE: i32 = 110;
const FIRST_FONT_CHAR: i32 = 111;
const LAST_FONT_CHAR: i32 = 112;
const COUNT_GLYPHS: i32 = 113;
const COUNT_FEATURES: i32 = 114;
const COUNT_VARIATIONS: i32 = 115;
const CHAR_GLYPH: i32 = 116;
const GLYPH_INDEX: i32 = 117;
const GLYPH_BOUNDS: i32 = 118;
const COUNT_SCRIPTS: i32 = 119;
const SCRIPT_TAG: i32 = 120;
const COUNT_LANGUAGES: i32 = 121;
const LANGUAGE_TAG: i32 = 122;
const COUNT_OT_FEATURES: i32 = 123;
const FEATURE_TAG: i32 = 124;
pub(crate) const QUERIES: std::ops::RangeInclusive<i32> = FONT_TYPE..=FEATURE_TAG;

/// A string conversion. The other queries produce internal quantities.
pub(crate) const GLYPH_NAME: i32 = 110;

pub(crate) const PRIMITIVES: &[Primitive] = &[
    ("XeTeXfonttype", LAST_ITEM, FONT_TYPE),
    ("XeTeXfirstfontchar", LAST_ITEM, FIRST_FONT_CHAR),
    ("XeTeXlastfontchar", LAST_ITEM, LAST_FONT_CHAR),
    ("XeTeXcountglyphs", LAST_ITEM, COUNT_GLYPHS),
    ("XeTeXcountfeatures", LAST_ITEM, COUNT_FEATURES),
    ("XeTeXcountvariations", LAST_ITEM, COUNT_VARIATIONS),
    ("XeTeXcharglyph", LAST_ITEM, CHAR_GLYPH),
    ("XeTeXglyphindex", LAST_ITEM, GLYPH_INDEX),
    ("XeTeXglyphbounds", LAST_ITEM, GLYPH_BOUNDS),
    ("XeTeXOTcountscripts", LAST_ITEM, COUNT_SCRIPTS),
    ("XeTeXOTscripttag", LAST_ITEM, SCRIPT_TAG),
    ("XeTeXOTcountlanguages", LAST_ITEM, COUNT_LANGUAGES),
    ("XeTeXOTlanguagetag", LAST_ITEM, LANGUAGE_TAG),
    ("XeTeXOTcountfeatures", LAST_ITEM, COUNT_OT_FEATURES),
    ("XeTeXOTfeaturetag", LAST_ITEM, FEATURE_TAG),
    ("XeTeXglyphname", CONVERT, GLYPH_NAME),
];

impl std::ops::Deref for NativeFont {
    type Target = Instance;

    fn deref(&self) -> &Instance {
        &self.instance
    }
}

/// Split off options after a LuaTeX filename. A Windows drive prefix is
/// part of the path. Bracketed paths may contain a collection index.
#[cfg(feature = "luatex")]
fn lua_font_file(text: &str) -> Option<(&str, &str)> {
    let file = text.strip_prefix("file:");
    let text = file.unwrap_or(text);
    if let Some(rest) = text.strip_prefix('[') {
        return rest.split_once(']');
    }
    let drive = matches!(
        text.as_bytes(),
        [b'a'..=b'z' | b'A'..=b'Z', b':', b'/' | b'\\', ..]
    );
    let start = if drive { 2 } else { 0 };
    let end = text[start..].find(':').map_or(text.len(), |i| start + i);
    let (name, suffix) = text.split_at(end);
    let extension = name.rsplit_once('.').map(|(_, ext)| ext);
    if file.is_some()
        || extension.is_some_and(|ext| {
            ["otf", "ttf", "ttc", "otc"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
    {
        Some((name, suffix))
    } else {
        None
    }
}

#[cfg(feature = "luatex")]
pub(crate) fn explicit_lua_font(text: &str) -> bool {
    text.starts_with("name:")
        || text.starts_with('[')
        || text.starts_with("file:")
        || lua_font_file(text).is_some()
}

/// Translate the lookup convention and TeX punctuation option, keeping
/// script, language and layout features in the shared OpenType parser.
#[cfg(feature = "luatex")]
pub(crate) fn lua_font_request(text: &str) -> Option<FontRequest> {
    let mut request = if let Some(name) = text.strip_prefix("name:") {
        FontRequest::parse(name)?
    } else if let Some((path, suffix)) = lua_font_file(text) {
        if path.contains(']') || (!suffix.is_empty() && !suffix.starts_with([':', '/'])) {
            return None;
        }
        // Always supply an index so the drive colon isn't mistaken for one.
        let (path, index) = match path.rsplit_once(':') {
            Some((path, digits)) if digits.bytes().all(|b| b.is_ascii_digit()) => {
                (path, digits.parse::<u32>().ok()?)
            }
            _ => (path, 0),
        };
        FontRequest::parse(&format!("[{path}:{index}]{suffix}"))?
    } else if text.starts_with('[') || text.starts_with("file:") {
        return None;
    } else {
        FontRequest::parse(text)?
    };
    let opts = &mut request.options;
    // These modes use the same native OpenType shaper. Report unsupported
    // modes and non-OpenType shapers with the other unhandled options.
    opts.unknown
        .retain(|item| !matches!(item.as_str(), "mode=node" | "mode=harf"));
    if let Some(shaper) = &opts.shaper
        && shaper != "ot"
    {
        opts.unknown.push(format!("shaper={shaper}"));
    }
    if let Some(renderer) = opts.renderer
        && renderer != tex_opentype::Renderer::OpenType
    {
        opts.unknown.push(format!("{renderer:?}"));
    }
    opts.features.retain(|&(tag, value)| {
        if tag != Tag(*b"tlig") {
            return true;
        }
        opts.mapping = (value != 0).then(|| "tex-text".to_owned());
        false
    });
    Some(request)
}

impl Engine {
    /// Resolve bracketed files directly and names through the host. Opening
    /// the file here ensures that a second run sees an edit to its contents.
    pub(crate) fn load_native_font(&mut self, text: &str, s: i32) -> R<Option<i32>> {
        let request = match self.config.program {
            #[cfg(feature = "luatex")]
            Program::LuaTex => lua_font_request(text),
            _ => FontRequest::parse(text),
        };
        let Some(request) = request else {
            return Ok(None);
        };
        let (path, index, name) = match &request.place {
            FontPlace::File { name, index } => (name.clone(), *index, text.to_owned()),
            place => {
                // A LuaTeX name may identify an exact optical face, e.g.
                // LMRoman10-Regular at 16pt. Do not reselect a different
                // design from the family because of the requested scale.
                let size = match self.config.program {
                    #[cfg(feature = "luatex")]
                    Program::LuaTex => 0,
                    _ => s.max(0),
                };
                let found = self.host.0.as_mut().and_then(|h| h.find_font(place, size));
                let Some(found) = found else {
                    return Ok(None);
                };
                let name = match self.config.program {
                    #[cfg(feature = "luatex")]
                    Program::LuaTex => text.to_owned(),
                    _ => found.full_name + &request.options.suffix,
                };
                (found.path, found.index, name)
            }
        };
        let name = format!("\"{name}\"");
        // A second definition shares the font, including any assignments to
        // its parameters. A different feature string makes a new instance.
        for f in FONT_BASE + 1..=self.font_ptr {
            let font = self.fnt(f);
            if font.native.is_some() && self.str_bytes(font.name) == name.as_bytes() {
                let (size, design) = (font.size, font.dsize);
                if self.native_size(design, s) == size {
                    return Ok(Some(f));
                }
            }
        }
        // TU font definitions in LaTeX use bracketed basenames. Resolve
        // through the host so that edits to any candidate invalidate reuse.
        let mut file = self.host_file(&path, FileKind::TrueType);
        if file.is_none()
            && matches!(request.place, FontPlace::File { .. })
            && std::path::Path::new(&path).extension().is_none()
        {
            for ext in ["otf", "ttf", "ttc"] {
                file = self.host_file(&format!("{path}.{ext}"), FileKind::TrueType);
                if file.is_some() {
                    break;
                }
            }
        }
        let Some(file) = file else {
            return Ok(None);
        };
        let Some(face) = Face::new(file.data, index) else {
            return Ok(None);
        };
        #[cfg(feature = "luatex")]
        if self.config.program == Program::LuaTex {
            for option in &request.options.unknown {
                self.print_nl("LuaTeX warning: unsupported OpenType option ");
                self.print_bytes(option.as_bytes());
                self.print_s(" in font ");
                self.print_bytes(name.as_bytes());
                self.print_ln();
                self.note_warning();
            }
        }
        let dsize = face.design_size();
        let size = self.native_size(dsize, s);
        let instance = match self.config.program {
            #[cfg(feature = "luatex")]
            Program::LuaTex => Instance::new_lua(face, size, request.options),
            _ => Instance::new(face, size, request.options),
        };
        let dimensions = instance.metrics().dimensions;
        let font = NativeFont {
            path: Self::shown_path(&file.path).into(),
            instance,
        };
        self.install_native_font(&name, font, dsize, dimensions)
            .map(Some)
    }

    /// Commit a resolved face only after lookup and validation are complete.
    pub(crate) fn install_native_font(
        &mut self,
        name: &str,
        native: NativeFont,
        dsize: i32,
        dimensions: [i32; 8],
    ) -> R<i32> {
        let size = native.size();
        let math = native
            .math()
            .and_then(|table| table.constants())
            .map(|constants| constants.dimensions());
        let params =
            dimensions.len() as i32 + math.as_ref().map_or(0, |values| values.len() as i32);
        if self.font_ptr == FONT_MAX {
            return self.overflow("font max", FONT_MAX);
        }
        if self.fmem_ptr > FONT_MEM_SIZE - params {
            return self.overflow("font memory", FONT_MEM_SIZE);
        }
        let base = self.fmem_ptr;
        self.font_info.ensure(base + params);
        for value in dimensions.into_iter().chain(math.into_iter().flatten()) {
            self.font_info.set(self.fmem_ptr, Word::of_int(value));
            self.fmem_ptr += 1;
        }
        // An empty TFM character range keeps native characters out of the
        // ligature/kern machine. Only the parameters live in font_info.
        let font = Font {
            name: self.new_string(name),
            area: EMPTY_STRING,
            size,
            dsize,
            params,
            param_base: base - 1,
            width_base: base,
            bc: 1,
            ec: 0,
            glue: NULL,
            hyphen_char: self.default_hyphen_char(),
            skew_char: self.default_skew_char(),
            bchar_label: NON_ADDRESS,
            bchar: NON_CHAR,
            false_bchar: NON_CHAR,
            native: Some(Arc::new(native)),
            ..Font::default()
        };
        self.font_ptr += 1;
        let fonts = Arc::make_mut(&mut self.fonts);
        fonts.truncate(self.font_ptr as usize);
        fonts.push(font);
        Ok(self.font_ptr)
    }

    fn native_size(&mut self, design: i32, s: i32) -> i32 {
        if s > 0 {
            s
        } else {
            self.xn_over_d(design, -s, 1000)
        }
    }

    pub(crate) fn scan_glyph_name(&mut self) -> R<String> {
        self.scan_font_ident()?;
        let f = self.cur_val;
        let Some(font) = self.fnt(f).native.clone() else {
            self.unsupported_query(f, GLYPH_NAME, CONVERT)?;
            return Ok(String::new());
        };
        self.scan_int()?;
        Ok(u16::try_from(self.cur_val)
            .ok()
            .and_then(|id| font.face().glyph_name(id))
            .unwrap_or_default())
    }

    fn unsupported_query(&mut self, f: i32, code: i32, cmd: i32) -> R {
        self.print_err("Cannot use ");
        self.print_cmd_chr(cmd, code);
        self.print_s(" with ");
        self.slow_print(self.fnt(f).name);
        self.print_s(if code >= COUNT_SCRIPTS {
            "; not an OpenType Layout font"
        } else {
            "; not a native platform font"
        });
        self.help(&["Select a native font before asking for this information."]);
        self.error()
    }

    pub(crate) fn scan_font_query(&mut self, code: i32) -> R<(i32, i32)> {
        let f = if matches!(code, CHAR_GLYPH | GLYPH_INDEX | GLYPH_BOUNDS) {
            self.cur_font()
        } else {
            self.scan_font_ident()?;
            self.cur_val
        };
        let kind = if code == GLYPH_BOUNDS {
            DIMEN_VAL
        } else {
            INT_VAL
        };
        let Some(font) = self.fnt(f).native.clone() else {
            let result = match code {
                FIRST_FONT_CHAR => self.fnt(f).bc,
                LAST_FONT_CHAR => self.fnt(f).ec,
                CHAR_GLYPH | GLYPH_INDEX | GLYPH_BOUNDS | SCRIPT_TAG..=FEATURE_TAG => {
                    self.unsupported_query(f, code, LAST_ITEM)?;
                    if code >= SCRIPT_TAG { -1 } else { 0 }
                }
                _ => 0,
            };
            return Ok((result, kind));
        };
        let face = font.face();
        let result = match code {
            FONT_TYPE => 2,
            FIRST_FONT_CHAR => face.character_range().map_or(0, |r| r.0 as i32),
            LAST_FONT_CHAR => face.character_range().map_or(0, |r| r.1 as i32),
            COUNT_GLYPHS => i32::from(face.glyph_count()),
            // The AAT and Graphite queries are zero for OpenType fonts.
            COUNT_FEATURES | COUNT_VARIATIONS => 0,
            CHAR_GLYPH => {
                self.scan_char_num()?;
                char::from_u32(self.cur_val as u32).map_or(0, |c| i32::from(font.glyph_of(c)))
            }
            GLYPH_INDEX => {
                self.scan_file_name()?;
                self.pack_cur_name();
                i32::from(face.glyph_index(&self.name_of_file).unwrap_or(0))
            }
            GLYPH_BOUNDS => self.scan_glyph_bounds(&font)?,
            COUNT_SCRIPTS => face.scripts().len() as i32,
            SCRIPT_TAG => self.scan_tag_index(&face.scripts())?,
            COUNT_LANGUAGES | LANGUAGE_TAG => {
                let script = self.scan_ot_tag()?;
                let (count, tags) = face.languages(script);
                if code == COUNT_LANGUAGES {
                    count as i32
                } else {
                    self.scan_tag_index(&tags)?
                }
            }
            COUNT_OT_FEATURES | FEATURE_TAG => {
                let script = self.scan_ot_tag()?;
                let language = self.scan_ot_tag()?;
                let tags = face.features(script, language);
                if code == COUNT_OT_FEATURES {
                    tags.len() as i32
                } else {
                    self.scan_tag_index(&tags)?
                }
            }
            _ => unreachable!(),
        };
        Ok((result, kind))
    }

    fn scan_ot_tag(&mut self) -> R<Tag> {
        self.scan_int()?;
        Ok(Tag::from(self.cur_val as u32))
    }

    fn scan_tag_index(&mut self, tags: &[Tag]) -> R<i32> {
        self.scan_int()?;
        Ok(tags
            .get(self.cur_val as usize)
            .map_or(0, |tag| tag.number() as i32))
    }

    fn scan_glyph_bounds(&mut self, font: &Instance) -> R<i32> {
        self.scan_int()?;
        let edge = self.cur_val;
        if !(1..=4).contains(&edge) {
            self.print_err("\\XeTeXglyphbounds requires an edge index from 1 to 4");
            self.help(&["Use 1 for left, 2 for top, 3 for right or 4 for bottom."]);
            self.error()?;
            return Ok(0);
        }
        self.scan_int()?;
        let Ok(id) = u16::try_from(self.cur_val) else {
            return Ok(0);
        };
        let glyph = font.glyph(id);
        Ok(match edge {
            1 => glyph.left,
            2 => glyph.height,
            3 => glyph.right,
            _ => glyph.depth,
        })
    }
}
