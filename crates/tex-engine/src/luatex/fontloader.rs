//! Metadata for project and installed fonts. Pass only parsed fields to
//! Lua through `fontloader.info`, never a host path or a font program.
use crate::{Engine, FileKind};
use piccolo::{Context, Error, Table};
use std::{collections::BTreeMap, sync::Arc};
use ttf_parser::Face;

pub(super) struct Report {
    pub(super) bytes: usize,
    pub(super) result: Result<Info, String>,
}

pub(super) struct Info {
    collection: bool,
    faces: Vec<Metadata>,
}

type Names = BTreeMap<&'static str, String>;
struct Metadata {
    names: BTreeMap<u16, Names>,
    units: u16,
    angle: f32,
    weight: u16,
    width: u16,
    ascent: i16,
    descent: i16,
    x_height: i16,
    cap_height: i16,
}

// Keep this separate from Lua source and data lookup. Only relative logical
// font names are valid, including on hosts that recognize Windows devices.
pub(super) fn logical_name(name: &str) -> Option<&str> {
    let path = name.strip_prefix("./").unwrap_or(name);
    let (_, ext) = path.rsplit_once('.')?;
    if name.len() > 240
        || !["otf", "ttf", "otc", "ttc"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    {
        return None;
    }
    for part in path.split('/') {
        let base = part.split('.').next()?.trim_end().to_ascii_uppercase();
        if part.is_empty()
            || part.starts_with(['.', ' '])
            || part.ends_with(['.', ' '])
            || !part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.+ ".contains(&c))
            || matches!(base.as_str(), "CON" | "AUX" | "NUL" | "PRN")
            || matches!(
                base.as_bytes(),
                [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
            )
        {
            return None;
        }
    }
    Some(path)
}

// The host may have resolved an installed font to an absolute path. Give
// the Lua job a name for the loaded bytes instead. The prefix cannot be
// mistaken for a logical project filename or passed to the host.
const LOADED: &str = "@font/";

pub(super) fn filename(id: i32, path: &Arc<str>) -> Arc<str> {
    if logical_name(path).is_some() {
        return path.clone();
    }
    let basename = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let label = logical_name(basename)
        .filter(|s| s.len() <= 220)
        .unwrap_or("font");
    format!("{LOADED}{id}/{label}").into()
}

impl Engine {
    /// The installed OpenType reader needs binary input. Only its opt-in
    /// profile may read a validated SFNT through the tracked data channel.
    /// Loaded face aliases remain restricted to metadata queries.
    pub(super) fn lua_font_bytes(&mut self, path: &str) -> Option<Arc<[u8]>> {
        if !self.config.lua_large_modules {
            return None;
        }
        let file = self.host_file(logical_name(path)?, FileKind::TrueType)?;
        if file.data.len() > 1024 * 1024 {
            return None;
        }
        Face::parse(&file.data, 0).ok()?;
        Some(file.data)
    }

    pub(super) fn lua_fontloader_info(&mut self, name: &str) -> Arc<Report> {
        // The engine records each read even if the face is malformed.
        let mut bytes = name.len() + std::mem::size_of::<Report>();
        let result = self.read_font_metadata(name, &mut bytes);
        if let Err(error) = &result {
            bytes += error.len();
        }
        Arc::new(Report { bytes, result })
    }

    fn read_font_metadata(&mut self, name: &str, bytes: &mut usize) -> Result<Info, String> {
        if name.is_empty() {
            return Err("font loading failed: empty string given\n".into());
        }
        if let Some(alias) = name.strip_prefix(LOADED) {
            let native = alias
                .split_once('/')
                .and_then(|(id, _)| id.parse::<i32>().ok())
                .filter(|id| (1..=self.font_ptr).contains(id))
                .and_then(|id| {
                    self.fnt(id)
                        .native
                        .as_ref()
                        .filter(|f| filename(id, &f.path).as_ref() == name)
                })
                .ok_or("font loading failed: invalid filename\n")?;
            return Info::parse(native.face().data(), name, bytes);
        }
        let path = logical_name(name).ok_or("font loading failed: invalid filename\n")?;
        let file = self
            .host_file(path, FileKind::TrueType)
            .ok_or_else(|| format!("font loading failed for {path} (read error)\n"))?;
        *bytes += file.data.len();
        Info::parse(&file.data, path, bytes)
    }
}

impl Info {
    fn parse(data: &[u8], path: &str, bytes: &mut usize) -> Result<Self, String> {
        let count = ttf_parser::fonts_in_collection(data);
        let mut faces = Vec::new();
        let mut metadata = 0;
        let n = count.unwrap_or(1);
        if !(1..=256).contains(&n) {
            return Err("font loading failed: invalid collection size\n".into());
        }
        for index in 0..n {
            let face = Face::parse(data, index)
                .map_err(|_| format!("font loading failed for {path}\n"))?;
            faces.push(Metadata::read(&face, &mut metadata)?);
        }
        *bytes += metadata;
        Ok(Info {
            collection: count.is_some(),
            faces,
        })
    }

    pub(super) fn table<'gc>(&self, ctx: Context<'gc>) -> Result<Table<'gc>, Error<'gc>> {
        if !self.collection {
            return self.faces[0].table(ctx);
        }
        let list = Table::new(&ctx);
        for (i, face) in self.faces.iter().enumerate() {
            list.set(ctx, (i + 1) as i32, face.table(ctx)?)?;
        }
        Ok(list)
    }
}

impl Metadata {
    fn read(face: &Face<'_>, bytes: &mut usize) -> Result<Self, String> {
        const FIELDS: [&str; 19] = [
            "copyright",
            "family",
            "subfamily",
            "uniqueid",
            "fullname",
            "version",
            "postscriptname",
            "trademark",
            "manufacturer",
            "designer",
            "description",
            "venderurl",
            "designerurl",
            "license",
            "licenseurl",
            "",
            "preffamilyname",
            "prefmodifiers",
            "compatfull",
        ];
        let mut names = BTreeMap::<u16, Names>::new();
        *bytes += std::mem::size_of::<Self>();
        for record in face.names() {
            let Some(&key) = FIELDS.get(usize::from(record.name_id)) else {
                continue;
            };
            if key.is_empty() {
                continue;
            }
            let Some(s) = record.to_string() else {
                continue;
            };
            // Overlapping name records can expand well beyond the file size.
            *bytes += s.len() + 128;
            if *bytes > 1024 * 1024 {
                return Err("font loading failed: name table limit exceeded\n".into());
            }
            names
                .entry(record.language_id)
                .or_default()
                .entry(key)
                .or_insert(s);
        }
        Ok(Self {
            names,
            units: face.units_per_em(),
            angle: face.italic_angle(),
            weight: face.weight().to_number(),
            width: face.width().to_number(),
            ascent: face.tables().hhea.ascender,
            descent: face.tables().hhea.descender,
            x_height: face.x_height().unwrap_or_default(),
            cap_height: face.capital_height().unwrap_or_default(),
        })
    }

    fn table<'gc>(&self, ctx: Context<'gc>) -> Result<Table<'gc>, Error<'gc>> {
        let t = Table::new(&ctx);
        t.set(ctx, "units_per_em", i32::from(self.units))?;
        t.set(ctx, "italicangle", f64::from(self.angle))?;
        t.set(
            ctx,
            "weight",
            match self.weight {
                0..=150 => "Thin",
                151..=250 => "ExtraLight",
                251..=350 => "Light",
                351..=450 => "Book",
                451..=550 => "Medium",
                551..=650 => "SemiBold",
                651..=750 => "Bold",
                751..=850 => "ExtraBold",
                _ => "Black",
            },
        )?;
        let pfm = Table::new(&ctx);
        pfm.set(ctx, "weight", i32::from(self.weight))?;
        pfm.set(ctx, "width", i32::from(self.width))?;
        pfm.set(ctx, "hhead_ascent", i32::from(self.ascent))?;
        pfm.set(ctx, "hhead_descent", i32::from(self.descent))?;
        pfm.set(ctx, "os2_xheight", i32::from(self.x_height))?;
        pfm.set(ctx, "os2_capheight", i32::from(self.cap_height))?;
        t.set(ctx, "pfminfo", pfm)?;
        let names = Table::new(&ctx);
        for (i, (&lang, fields)) in self.names.iter().enumerate() {
            let entry = Table::new(&ctx);
            let strings = Table::new(&ctx);
            for (&key, value) in fields {
                strings.set(ctx, key, ctx.intern(value.as_bytes()))?;
            }
            if lang == 0x0409 {
                entry.set(ctx, "lang", "English (US)")?;
            } else {
                entry.set(ctx, "lang", ctx.intern(format!("0x{lang:04X}").as_bytes()))?;
            }
            entry.set(ctx, "names", strings)?;
            names.set(ctx, (i + 1) as i32, entry)?;
        }
        t.set(ctx, "names", names)?;
        if let Some(primary) = self
            .names
            .get(&0x0409)
            .or_else(|| self.names.values().next())
        {
            for (key, field) in [
                ("fontname", "postscriptname"),
                ("fullname", "fullname"),
                ("familyname", "family"),
                ("version", "version"),
            ] {
                if let Some(value) = primary.get(field) {
                    let text = if key == "version" {
                        value.strip_prefix("Version ").unwrap_or(value)
                    } else {
                        value
                    };
                    t.set(ctx, key, ctx.intern(text.as_bytes()))?;
                }
            }
        }
        Ok(t)
    }
}
