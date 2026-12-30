//! Transfer real OpenType definitions without retaining Lua objects. A
//! definition is a callback result, so an aborted call cannot publish a
//! font. Replay compares the sorted glyph records, including their metrics.
use super::fontloader::logical_name;
use crate::FileKind;
use crate::constants::*;
use crate::state::{Engine, NativeFont, R};
use piccolo::{Context, Error, Fuel, Table, Value};
use std::collections::BTreeMap;
use tex_opentype::{Face, Instance};

#[derive(PartialEq, Eq)]
pub(super) struct Definition {
    filename: String,
    index: u32,
    truetype: bool,
    postscript: Option<String>,
    units: u16,
    size: i32,
    design: i32,
    parameters: [Option<i32>; 8],
    characters: Vec<Character>,
}

#[derive(PartialEq, Eq)]
struct Character {
    code: char,
    extract: Option<char>,
    index: u16,
    width: i32,
    height: i32,
    depth: i32,
    italic: Option<i32>,
}

fn number(value: Value<'_>) -> Option<f64> {
    match value {
        Value::Integer(n) => Some(n as f64),
        Value::Number(n) if n.is_finite() => Some(n),
        _ => None,
    }
}

fn unsigned(value: Value<'_>) -> Option<u32> {
    let n = number(value)?;
    (n == n as u32 as f64).then_some(n as u32)
}

fn dimension(value: Value<'_>) -> Option<i32> {
    let n = number(value)?.round();
    (n.abs() <= f64::from(MAX_DIMEN)).then_some(n as i32)
}

fn string(value: Value<'_>) -> Option<&str> {
    let Value::String(text) = value else {
        return None;
    };
    std::str::from_utf8(text.as_bytes()).ok()
}

// A private slot can carry a UTF-16BE mapping different from its
// character number. Only one scalar is representable in a private slot.
fn extraction(mapping: Value<'_>, unicode: Value<'_>) -> Option<char> {
    if mapping.is_nil() {
        return char::from_u32(unsigned(unicode)?);
    }
    let hex = string(mapping)?;
    if !matches!(hex.len(), 4 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let words = hex
        .as_bytes()
        .chunks_exact(4)
        .map(|word| u16::from_str_radix(std::str::from_utf8(word).unwrap(), 16).unwrap());
    let mut chars = char::decode_utf16(words);
    let value = chars.next()?.ok()?;
    chars.next().is_none().then_some(value)
}

impl Definition {
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.filename.len()
            + self.postscript.as_ref().map_or(0, String::len)
            + self.characters.capacity() * std::mem::size_of::<Character>()
    }

    pub(super) fn read<'gc>(
        ctx: Context<'gc>,
        fuel: &mut Fuel,
        f: Table<'gc>,
    ) -> Result<Self, Error<'gc>> {
        Self::parse(ctx, fuel, f).ok_or_else(|| {
            Error::from(Value::String(
                ctx.intern_static(b"unsupported Lua font table"),
            ))
        })
    }

    fn parse<'gc>(ctx: Context<'gc>, fuel: &mut Fuel, f: Table<'gc>) -> Option<Self> {
        let field = |k: &'static str| f.get(ctx, k);
        let filename = logical_name(string(field("filename"))?)?.to_owned();
        let truetype = match string(field("format"))? {
            "opentype" => false,
            "truetype" => true,
            _ => return None,
        };
        if string(field("type"))? != "real" {
            return None;
        }
        for (key, expected) in [
            ("encodingbytes", 2),
            ("slant", 0),
            ("extend", 1000),
            ("squeeze", 1000),
        ] {
            let value = field(key);
            if !value.is_nil() && unsigned(value)? != expected {
                return None;
            }
        }
        for (key, expected) in [
            ("embedding", "subset"),
            ("writingmode", "horizontal"),
            ("identity", "horizontal"),
        ] {
            let value = field(key);
            if !value.is_nil() && string(value)? != expected {
                return None;
            }
        }
        let index = match field("subfont") {
            Value::Nil => 0,
            n => unsigned(n)?.checked_sub(1)?,
        };
        let postscript = match field("psname") {
            Value::Nil => None,
            v => {
                let name = string(v)?;
                if name.len() > 255 {
                    return None;
                }
                Some(name.to_owned())
            }
        };
        let units = unsigned(field("units_per_em"))?.try_into().ok()?;
        let size = dimension(field("size"))?;
        let design = dimension(field("designsize"))?;
        if !(1..(2048 * UNITY)).contains(&size) || !(1..(2048 * UNITY)).contains(&design) {
            return None;
        }
        let Value::Table(params) = field("parameters") else {
            return None;
        };
        let mut parameters = [None; 8];
        for (i, key) in [
            "slant",
            "space",
            "space_stretch",
            "space_shrink",
            "x_height",
            "quad",
            "extra_space",
        ]
        .into_iter()
        .enumerate()
        {
            let value = params.get(ctx, key);
            if !value.is_nil() {
                parameters[i] = Some(dimension(value)?);
            }
        }

        let cap = params.get(ctx, 8);
        if !cap.is_nil() {
            parameters[7] = Some(dimension(cap)?);
        }

        let Value::Table(glyphs) = field("characters") else {
            return None;
        };
        let mut characters = Vec::new();
        for (key, value) in glyphs.iter() {
            fuel.consume(64);
            if characters.len() >= 32768 {
                return None;
            }
            let Value::Table(glyph) = value else {
                return None;
            };
            let get = |k: &'static str| glyph.get(ctx, k);
            for unsupported in [
                "commands",
                "kerns",
                "ligatures",
                "next",
                "extensible",
                "horiz_variants",
                "vert_variants",
            ] {
                if !get(unsupported).is_nil() {
                    return None;
                }
            }
            let optional = |k| match get(k) {
                Value::Nil => Some(None),
                v => Some(Some(dimension(v)?)),
            };
            let code = char::from_u32(unsigned(key)?)?;
            characters.push(Character {
                code,
                extract: extraction(get("tounicode"), get("unicode")),
                index: unsigned(get("index"))?.try_into().ok()?,
                width: dimension(get("width"))?,
                height: optional("height")?.unwrap_or(0),
                depth: optional("depth")?.unwrap_or(0),
                italic: optional("italic")?,
            });
        }
        if characters.is_empty() {
            return None;
        }
        characters.sort_unstable_by_key(|c| c.code);
        Some(Self {
            filename,
            index,
            truetype,
            postscript,
            units,
            size,
            design,
            parameters,
            characters,
        })
    }
}

impl Definition {
    fn validate(&self, native: &NativeFont) -> Result<BTreeMap<char, (u16, char)>, &'static str> {
        let face = native.face();
        let parsed =
            ttf_parser::Face::parse(face.data(), face.index()).map_err(|_| "unreadable face")?;
        if self.units != parsed.units_per_em() || self.truetype != parsed.tables().glyf.is_some() {
            return Err("face format or units");
        }
        if let Some(name) = &self.postscript
            && !parsed.names().into_iter().any(|record| {
                record.name_id == ttf_parser::name_id::POST_SCRIPT_NAME
                    && (record.name == name.as_bytes() || record.to_string().as_ref() == Some(name))
            })
        {
            return Err("PostScript name");
        }
        let mut codes = super::font::unicode_codes(&parsed).map_err(|_| "character limit")?;
        let mut private = BTreeMap::new();
        for ch in &self.characters {
            if ch.index >= face.glyph_count() {
                return Err("glyph index");
            }
            if codes.remove(&(ch.code as i32)) {
                if parsed.glyph_index(ch.code).map(|g| g.0) != Some(ch.index) {
                    return Err("character map");
                }
            } else {
                private.insert(ch.code, (ch.index, ch.extract.ok_or("private glyph text")?));
            }
            let metric = native.lua_glyph_metrics(ch.index);
            if ch.width != metric.width
                || ch.height != metric.height
                || ch.depth != metric.depth
                || ch.italic.is_some_and(|v| v != metric.italic_correction)
            {
                return Err("glyph metrics");
            }
        }
        if !codes.is_empty() {
            return Err("incomplete character map");
        }
        Ok(private)
    }
}

impl Engine {
    pub(super) fn lua_install_font(&mut self, request: &str, f: &Definition) -> R<i32> {
        let resolved = (|| {
            let spec = crate::nativefont::lua_font_request(request).ok_or("request")?;
            if !spec.options.unknown.is_empty() || spec.options.vertical {
                return Err("layout options");
            }
            let file = self
                .host_file(&f.filename, FileKind::TrueType)
                .ok_or("font file")?;
            let face = Face::new(file.data, f.index).ok_or("face index")?;
            let mut native = NativeFont {
                path: Self::shown_path(&file.path).into(),
                instance: Instance::new_lua(face, f.size, spec.options),
            };
            let private = f.validate(&native)?;
            native.instance = native
                .instance
                .with_private_glyphs(private)
                .ok_or("private character map")?;
            Ok(native)
        })();
        match resolved {
            Ok(native) => {
                let mut dimensions = native.metrics().dimensions;
                for (dimension, parameter) in dimensions.iter_mut().zip(f.parameters) {
                    if let Some(value) = parameter {
                        *dimension = value;
                    }
                }
                self.install_native_font(&format!("\"{request}\""), native, f.design, dimensions)
            }
            Err(reason) => {
                self.print_err("unsupported Lua font table: ");
                self.print_s(reason);
                self.help(&["Return an unmodified real face with matching glyph metrics."]);
                self.error()?;
                Ok(NULL_FONT)
            }
        }
    }
}
