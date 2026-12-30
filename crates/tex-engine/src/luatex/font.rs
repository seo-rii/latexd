//! Read-only font snapshots. Query glyphs individually so inspecting a font's
//! parameters does not populate a Lua table for every Unicode character.
use super::runtime::Result;
use crate::Engine;
use piccolo::{Context, Error, Table};
use std::sync::Arc;

pub(super) struct FontInfo {
    name: String,
    size: i32,
    design: i32,
    used: bool,
    checksum: u32,
    parameters: Box<[i32]>,
    #[cfg(feature = "opentype")]
    native: Option<NativeInfo>,
}

#[cfg(feature = "opentype")]
struct NativeInfo {
    filename: Arc<str>,
    postscript: Option<String>,
    subfont: u32,
    units: u16,
    format: &'static str,
    vertical: bool,
}

#[derive(Clone)]
pub(super) struct Glyph {
    width: i32,
    height: i32,
    depth: i32,
    italic: i32,
    #[cfg(feature = "opentype")]
    native: Option<(char, u16, Option<String>)>,
}

// Bound each response before building Lua tables. The dialog also charges
// the retained bytes against the job's cumulative input budget.
const MAX_ENTRIES: usize = 65536;

#[cfg(feature = "opentype")]
impl crate::state::NativeFont {
    /// Use the actual ink extents of an isolated glyph, as in a LuaTeX
    /// line box. XeTeX's character queries round away small overshoots.
    pub(crate) fn lua_glyph_metrics(&self, index: u16) -> tex_opentype::GlyphMetrics {
        let mut metrics = self.glyph(index);
        metrics.height = metrics.height.max(0);
        metrics.depth = metrics.depth.max(0);
        metrics.italic_correction = metrics
            .italic_correction
            .saturating_add(self.letter_space());
        metrics
    }
}

impl Engine {
    pub(super) fn lua_font(&self, id: i32) -> Result<Option<FontInfo>> {
        if !(1..=self.font_ptr).contains(&id) {
            return Ok(None);
        }
        let font = self.fnt(id);
        if font.params as usize > MAX_ENTRIES {
            return Err("Lua font parameter limit exceeded".into());
        }
        let check = font.check;
        let checksum = u32::from_be_bytes([
            check.b0() as u8,
            check.b1() as u8,
            check.b2() as u8,
            check.b3() as u8,
        ]);
        #[cfg(feature = "opentype")]
        let native = font.native.as_ref().and_then(|instance| {
            let face = instance.face();
            let parsed = ttf_parser::Face::parse(face.data(), face.index()).ok()?;
            let postscript = parsed
                .names()
                .into_iter()
                .filter(|record| record.name_id == ttf_parser::name_id::POST_SCRIPT_NAME)
                .find_map(|record| record.to_string());
            Some(NativeInfo {
                filename: super::fontloader::filename(id, &instance.path),
                postscript,
                subfont: face.index() + 1,
                units: parsed.units_per_em(),
                format: if parsed.tables().glyf.is_some() {
                    "truetype"
                } else {
                    "opentype"
                },
                vertical: instance.options().vertical,
            })
        });
        Ok(Some(FontInfo {
            name: self.str_text(font.name).trim_matches('"').to_owned(),
            size: font.size,
            design: font.dsize,
            used: font.used,
            checksum,
            parameters: (1..=font.params).map(|n| self.font_param(n, id)).collect(),
            #[cfg(feature = "opentype")]
            native,
        }))
    }

    pub(super) fn lua_glyph(&self, id: i32, code: i32) -> Option<Glyph> {
        if !(1..=self.font_ptr).contains(&id) {
            return None;
        }
        #[cfg(feature = "opentype")]
        if let Some(font) = &self.fnt(id).native {
            let ch = char::from_u32(code as u32)?;
            let (index, unicode) = if let Some(slot) = font.private_glyph(ch) {
                slot
            } else {
                let index = font.glyph_of(ch);
                if index == 0 {
                    return None;
                }
                (index, ch)
            };
            let metrics = font.lua_glyph_metrics(index);
            return Some(Glyph {
                width: metrics.width,
                height: metrics.height,
                depth: metrics.depth,
                italic: metrics.italic_correction,
                native: Some((unicode, index, font.face().glyph_name(index))),
            });
        }
        if !self.font_has_char(id, code) {
            return None;
        }
        let info = self.char_info(id, code);
        let hd = self.height_depth(info);
        Some(Glyph {
            width: self.char_width(id, info),
            height: self.char_height(id, hd),
            depth: self.char_depth(id, hd),
            italic: self.char_italic(id, info),
            #[cfg(feature = "opentype")]
            native: None,
        })
    }

    pub(super) fn lua_character_codes(&self, id: i32) -> Result<Arc<[i32]>> {
        if !(1..=self.font_ptr).contains(&id) {
            return Ok(Arc::from([]));
        }
        let font = self.fnt(id);
        #[cfg(feature = "opentype")]
        if let Some(native) = &font.native {
            let face = native.face();
            let parsed = ttf_parser::Face::parse(face.data(), face.index())
                .map_err(|_| "unreadable native font")?;
            let mut codes = unicode_codes(&parsed)?;
            codes.extend(native.private_codes().map(|code| code as i32));
            if codes.len() > MAX_ENTRIES {
                return Err("Lua font character limit exceeded".into());
            }
            return Ok(codes.into_iter().collect());
        }
        Ok((font.bc..=font.ec)
            .filter(|&c| self.font_has_char(id, c))
            .collect())
    }
}

#[cfg(feature = "opentype")]
pub(super) fn unicode_codes(
    parsed: &ttf_parser::Face<'_>,
) -> Result<std::collections::BTreeSet<i32>> {
    let mut codes = std::collections::BTreeSet::new();
    if let Some(cmap) = parsed.tables().cmap {
        for subtable in cmap.subtables {
            if subtable.is_unicode() {
                subtable.codepoints(|code| {
                    if codes.len() <= MAX_ENTRIES
                        && let Some(c) = char::from_u32(code)
                        && parsed.glyph_index(c).is_some_and(|g| g.0 != 0)
                    {
                        codes.insert(code as i32);
                    }
                });
                if codes.len() > MAX_ENTRIES {
                    return Err("Lua font character limit exceeded".into());
                }
            }
        }
    }
    Ok(codes)
}

impl FontInfo {
    pub(super) fn size(&self) -> usize {
        let size = std::mem::size_of_val(self)
            + self.name.len()
            + std::mem::size_of_val(&*self.parameters);
        #[cfg(feature = "opentype")]
        if let Some(native) = &self.native {
            return size
                + native.filename.len()
                + native.postscript.as_ref().map_or(0, String::len);
        }
        size
    }

    pub(super) fn table<'gc>(
        &self,
        ctx: Context<'gc>,
    ) -> std::result::Result<Table<'gc>, Error<'gc>> {
        const NAMES: [&str; 7] = [
            "slant",
            "space",
            "space_stretch",
            "space_shrink",
            "x_height",
            "quad",
            "extra_space",
        ];
        let t = Table::new(&ctx);
        t.set(ctx, "name", ctx.intern(self.name.as_bytes()))?;
        t.set(ctx, "size", self.size)?;
        t.set(ctx, "designsize", self.design)?;
        t.set(ctx, "type", "real")?;
        let parameters = Table::new(&ctx);
        for (i, &value) in self.parameters.iter().enumerate() {
            if let Some(&name) = NAMES.get(i) {
                parameters.set(ctx, name, value)?;
            } else {
                parameters.set(ctx, (i + 1) as i32, value)?;
            }
        }
        t.set(ctx, "parameters", parameters)?;
        #[cfg(feature = "opentype")]
        if let Some(native) = &self.native {
            t.set(ctx, "filename", ctx.intern(native.filename.as_bytes()))?;
            if let Some(ps) = &native.postscript {
                for field in ["fontname", "fullname", "psname"] {
                    t.set(ctx, field, ctx.intern(ps.as_bytes()))?;
                }
            }
            t.set(ctx, "format", native.format)?;
            t.set(ctx, "subfont", i64::from(native.subfont))?;
            t.set(ctx, "units_per_em", i32::from(native.units))?;
            t.set(ctx, "units", i32::from(native.units))?;
            t.set(ctx, "encodingbytes", 2)?;
            t.set(ctx, "tounicode", 1)?;
            t.set(ctx, "embedding", "subset")?;
            let mode = if native.vertical {
                "vertical"
            } else {
                "horizontal"
            };
            t.set(ctx, "writingmode", mode)?;
            t.set(ctx, "identity", mode)?;
            return Ok(t);
        }
        t.set(ctx, "format", "unknown")?;
        t.set(ctx, "used", self.used)?;
        t.set(ctx, "checksum", i64::from(self.checksum))?;
        t.set(ctx, "units_per_em", 0)?;
        Ok(t)
    }
}

impl Glyph {
    pub(super) fn size(&self) -> usize {
        #[cfg(feature = "opentype")]
        if let Some((_, _, Some(name))) = &self.native {
            return name.len();
        }
        0
    }

    pub(super) fn table<'gc>(
        &self,
        ctx: Context<'gc>,
    ) -> std::result::Result<Table<'gc>, Error<'gc>> {
        let t = Table::new(&ctx);
        t.set(ctx, "width", self.width)?;
        t.set(ctx, "height", self.height)?;
        t.set(ctx, "depth", self.depth)?;
        if self.italic != 0 {
            t.set(ctx, "italic", self.italic)?;
        }
        #[cfg(feature = "opentype")]
        if let Some((ch, index, name)) = &self.native {
            t.set(ctx, "index", i32::from(*index))?;
            t.set(ctx, "unicode", *ch as i32)?;
            let units = &mut [0; 2];
            let unicode = ch
                .encode_utf16(units)
                .iter()
                .map(|unit| format!("{unit:04X}"))
                .collect::<String>();
            t.set(ctx, "tounicode", ctx.intern(unicode.as_bytes()))?;
            if let Some(name) = name {
                t.set(ctx, "name", ctx.intern(name.as_bytes()))?;
            }
        }
        Ok(t)
    }
}

/// A detached table, independent of the engine's current font numbers.
pub(super) struct Metrics {
    font: FontInfo,
    glyphs: Vec<(i32, Glyph)>,
}

impl Metrics {
    pub(super) fn size(&self) -> usize {
        self.font.size() + std::mem::size_of_val(self.glyphs.as_slice())
    }
    pub(super) fn table<'gc>(
        &self,
        ctx: Context<'gc>,
    ) -> std::result::Result<Table<'gc>, Error<'gc>> {
        let table = self.font.table(ctx)?;
        table.set(ctx, "type", "unknown")?;
        let chars = Table::new(&ctx);
        for (code, glyph) in &self.glyphs {
            chars.set(ctx, *code, glyph.table(ctx)?)?;
        }
        table.set(ctx, "characters", chars)?;
        Ok(table)
    }
}

impl Engine {
    pub(super) fn lua_tfm(&mut self, path: &str, size: i32) -> Option<Arc<Metrics>> {
        // This is a data lookup, never a request for a native font or a
        // source module. Apply the same name checks as io.open.
        let path = super::modules::data_path(path).ok()?;
        let stem = path.strip_suffix(".tfm")?;
        if !(-32768..=crate::constants::MAX_DIMEN).contains(&size) {
            return None;
        }
        let file = self.host_file(&path, crate::FileKind::Tfm)?;
        if file.data.len() > 1024 * 1024 {
            return None;
        }
        self.inspect_tfm(&file.data, size, |engine, id| {
            let mut font = engine.lua_font(id).ok()??;
            font.name = stem.to_owned();
            let f = engine.fnt(id);
            let glyphs = (f.bc..=f.ec)
                .filter_map(|c| Some((c, engine.lua_glyph(id, c)?)))
                .collect();
            Some(Arc::new(Metrics { font, glyphs }))
        })?
    }
}
