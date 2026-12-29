//! The grammar of font names: `Name/BI/S=12:script=latn;+smcp` and
//! `[file.otf:0]/OT:mapping=tex-text`.

use crate::sfnt::Tag;

/// A font as the document asks for it.
#[derive(Debug, Clone, PartialEq)]
pub struct FontRequest {
    /// Where the font comes from.
    pub place: FontPlace,
    /// How it is used.
    pub options: Options,
}

/// A font file, or a name to look up in a [`FontIndex`](crate::FontIndex).
#[derive(Debug, Clone, PartialEq)]
pub enum FontPlace {
    /// `[name:index]`: a file and the number of the font in a collection.
    File {
        /// The name as written, without the brackets and the index.
        name: String,
        /// The number of the font in the file.
        index: u32,
    },
    /// `name/B/I/S=size`: a family, full or PostScript name.
    Name {
        /// The name as written.
        name: String,
        /// `/B`: take the bold member of the family.
        bold: bool,
        /// `/I`: take the italic member of the family.
        italic: bool,
        /// `/S=`: the size in points for which the font was drawn.
        optical_size: Option<f64>,
    },
}

/// The shaping engine that a request names with `/OT`, `/GR` or `/AAT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    /// `/OT` or `/ICU`.
    OpenType,
    /// `/GR`.
    Graphite,
    /// `/AAT`.
    Aat,
}

/// The options after the name of a font.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// The part of the request that `\fontname` repeats after the name of the
    /// font: the renderer, and the options after a colon as they were written.
    pub suffix: String,
    /// The renderer that was asked for.
    pub renderer: Option<Renderer>,
    /// `script=`: an OpenType script tag.
    pub script: Option<Tag>,
    /// `language=`: an OpenType language system tag, or the code of a language.
    pub language: Option<String>,
    /// `+tag`, `+tag=n` and `-tag` in the order in which they were written, with
    /// the value that the feature gets (0 is off, `+tag` is 1, `+tag=n` is n+1).
    pub features: Vec<(Tag, u32)>,
    /// `mapping=`: the name of a mapping of the text.
    pub mapping: Option<String>,
    /// `color=`: red, green, blue and alpha.
    pub color: Option<[u8; 4]>,
    /// `letterspace=`: extra space between glyphs in percent of the font size.
    pub letter_space: f64,
    /// `extend=`: the factor for widths, 65536 is 1.
    pub extend: i32,
    /// `slant=`: the horizontal shift at the height 1, 65536 is 1.
    pub slant: i32,
    /// `embolden=`: the extra weight of the strokes in percent of the font size.
    pub embolden: f64,
    /// `vertical`: the font is for vertical text.
    pub vertical: bool,
    /// `shaper=`: the name of the shaper to use.
    pub shaper: Option<String>,
    /// The options that are not known: they have no effect, and the engine warns
    /// about them ("Unknown feature").
    pub unknown: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            suffix: String::new(),
            renderer: None,
            script: None,
            language: None,
            features: Vec::new(),
            mapping: None,
            color: None,
            letter_space: 0.0,
            extend: 65536,
            slant: 0,
            embolden: 0.0,
            vertical: false,
            shaper: None,
            unknown: Vec::new(),
        }
    }
}

impl FontRequest {
    /// Reads a request without its quotes. It is `None` if there is no name.
    pub fn parse(text: &str) -> Option<Self> {
        let mut options = Options::default();
        if let Some(rest) = text.strip_prefix('[') {
            let (inside, rest) = rest.split_once(']').unwrap_or((rest, ""));
            let (name, index) = match inside.rsplit_once(':') {
                Some((name, digits)) => (name, leading_integer(digits)),
                None => (inside, 0),
            };
            if name.is_empty() {
                return None;
            }
            let (variants, features) = split_options(rest);
            read_variants(variants.strip_prefix('/').unwrap_or(variants), &mut options);
            options.read(features);
            let place = FontPlace::File {
                name: name.to_owned(),
                index,
            };
            return Some(Self { place, options });
        }
        let (name, features) = split_options(text);
        let (name, variants) = name.split_once('/').unwrap_or((name, ""));
        if name.is_empty() {
            return None;
        }
        let style = read_variants(variants, &mut options);
        options.read(features);
        let place = FontPlace::Name {
            name: name.to_owned(),
            bold: style.bold,
            italic: style.italic,
            optical_size: style.optical_size,
        };
        Some(Self { place, options })
    }
}

fn split_options(text: &str) -> (&str, &str) {
    text.split_once(':').unwrap_or((text, ""))
}

#[derive(Default)]
struct Style {
    bold: bool,
    italic: bool,
    optical_size: Option<f64>,
}

fn read_variants(text: &str, options: &mut Options) -> Style {
    let mut style = Style::default();
    for part in text.split('/') {
        let (renderer, name) = if part.starts_with("AAT") {
            (Renderer::Aat, "/AAT")
        } else if part.starts_with("ICU") || part.starts_with("OT") {
            (Renderer::OpenType, "/OT")
        } else if part.starts_with("GR") {
            (Renderer::Graphite, "/GR")
        } else if let Some(size) = part.strip_prefix('S') {
            let size = size.strip_prefix('=').unwrap_or(size);
            let size = unsigned(size).unwrap_or(0.0);
            style.optical_size = (size > 0.0).then_some(size);
            continue;
        } else {
            for letter in part.chars() {
                match letter {
                    'B' => style.bold = true,
                    'I' => style.italic = true,
                    _ => break,
                }
            }
            continue;
        };
        options.renderer = Some(renderer);
        options.suffix.push_str(name);
    }
    style
}

impl Options {
    /// XDV records a 16.16 factor, but XeTeX uses the unrounded value in
    /// layout. Keep explicitly assigned fixed values authoritative if the
    /// caller changed them after parsing a request.
    pub(crate) fn factor(&self, key: &str, value: i32) -> f32 {
        self.suffix
            .rsplit([':', ';', ','])
            .filter_map(|item| item.trim_start_matches([' ', '\t']).strip_prefix(key))
            .next()
            .map(number)
            .filter(|&v| fixed(v) == value)
            .map_or(value as f32 / 65536.0, |v| v as f32)
    }

    fn read(&mut self, text: &str) {
        if !text.is_empty() {
            self.suffix.push(':');
            self.suffix.push_str(text);
        }
        let mut rest = text;
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix([':', ';', ',']) {
                rest = after;
            }
            rest = rest.trim_start_matches([' ', '\t']);
            if rest.is_empty() {
                break;
            }
            let end = rest.find([':', ';', ',']).unwrap_or(rest.len());
            let (item, after) = rest.split_at(end);
            rest = after;
            if self.item(item).is_none() {
                self.unknown.push(item.to_owned());
            }
        }
    }

    fn item(&mut self, item: &str) -> Option<()> {
        if let Some(feature) = item.strip_prefix('+') {
            let value = match feature.split_once('=') {
                Some((_, value)) => match signed_integer(value) {
                    n if n < 0 => u32::MAX,
                    n => n as u32 + 1,
                },
                None => 1,
            };
            self.features.push((Tag::from_text(feature), value));
            return Some(());
        }
        if let Some(feature) = item.strip_prefix('-') {
            self.features.push((Tag::from_text(feature), 0));
            return Some(());
        }
        let Some((key, value)) = item.split_once('=') else {
            let vertical = item.trim_end_matches([' ', '\t']) == "vertical";
            self.vertical |= vertical;
            return vertical.then_some(());
        };
        match key {
            "script" => self.script = Some(Tag::from_text(value)),
            "language" => self.language = Some(value.to_owned()),
            "mapping" => self.mapping = Some(value.to_owned()),
            "shaper" => self.shaper = Some(value.to_owned()),
            "letterspace" => self.letter_space = number(value),
            "extend" => self.extend = fixed(number(value)),
            "slant" => self.slant = fixed(number(value)),
            "embolden" => self.embolden = number(value),
            "color" => self.color = Some(color(value)?),
            _ => return None,
        }
        Some(())
    }
}

/// `RRGGBB` or `RRGGBBAA`; digits after the eighth are ignored.
fn color(value: &str) -> Option<[u8; 4]> {
    let digits: Vec<u8> = value
        .chars()
        .map_while(|c| c.to_digit(16))
        .map(|digit| digit as u8)
        .collect();
    let part = |at: usize| digits[2 * at] << 4 | digits[2 * at + 1];
    match digits.len() {
        6 if value.len() == 6 => Some([part(0), part(1), part(2), 255]),
        8.. => Some([part(0), part(1), part(2), part(3)]),
        _ => None,
    }
}

/// A number with 16 bits after the point; halves go up and the rest is cut.
pub(crate) fn fixed(value: f64) -> i32 {
    (value * 65536.0 + 0.5) as i32
}

fn number(text: &str) -> f64 {
    let text = text.trim_start_matches([' ', '\t']);
    if let Some(rest) = text.strip_prefix('-') {
        -unsigned(rest).unwrap_or(0.0)
    } else {
        unsigned(text.strip_prefix('+').unwrap_or(text)).unwrap_or(0.0)
    }
}

/// The digits and the decimal point at the start; there are no exponents.
fn unsigned(text: &str) -> Option<f64> {
    let whole = text.bytes().take_while(u8::is_ascii_digit).count();
    let mut end = whole;
    if text[whole..].starts_with('.') {
        let digits = text[whole + 1..].bytes();
        end += 1 + digits.take_while(u8::is_ascii_digit).count();
    }
    text[..end].parse().ok()
}

fn leading_integer(text: &str) -> u32 {
    let end = text.bytes().take_while(u8::is_ascii_digit).count();
    text[..end].parse().unwrap_or(0)
}

fn signed_integer(text: &str) -> i32 {
    let limit = i32::MAX as u32 - 1;
    match text.strip_prefix('-') {
        Some(rest) => -(leading_integer(rest).min(limit) as i32),
        None => leading_integer(text).min(limit) as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(text: &str) -> Options {
        FontRequest::parse(text).unwrap().options
    }

    fn name(text: &str) -> (String, bool, bool, Option<f64>) {
        match FontRequest::parse(text).unwrap().place {
            FontPlace::Name {
                name,
                bold,
                italic,
                optical_size,
            } => (name, bold, italic, optical_size),
            place => panic!("{place:?}"),
        }
    }

    #[test]
    fn names_have_variants() {
        assert_eq!(name("A B"), ("A B".to_owned(), false, false, None));
        assert_eq!(name("A/BI:x"), ("A".to_owned(), true, true, None));
        assert_eq!(name("A/I/B"), ("A".to_owned(), true, true, None));
        assert_eq!(name("A/Bold/Ix"), ("A".to_owned(), true, true, None));
        assert_eq!(name("A/XB/ I/b"), ("A".to_owned(), false, false, None));
        assert_eq!(name("A/S=8.5pt//B").3, Some(8.5));
        assert_eq!(name("A/S12/S=9").3, Some(9.0));
        for text in ["A/S=0", "A/S=-3", "A/S= 3", "A/S"] {
            assert_eq!(name(text).3, None, "{text}");
        }
        assert_eq!(FontRequest::parse("/B"), None);
        assert_eq!(FontRequest::parse(":+smcp"), None);
        assert_eq!(FontRequest::parse(""), None);
    }

    #[test]
    fn files_have_an_index() {
        let place = |text: &str| FontRequest::parse(text).unwrap().place;
        let file = |name: &str, index| FontPlace::File {
            name: name.to_owned(),
            index,
        };
        assert_eq!(place("[a b.otf]"), file("a b.otf", 0));
        assert_eq!(place("[a.ttc:2]/B/OT:+smcp"), file("a.ttc", 2));
        assert_eq!(options("[a.ttc:2]/B/OT:+smcp").suffix, "/OT:+smcp");
        assert_eq!(FontRequest::parse("[]"), None);
    }

    #[test]
    fn renderers_are_part_of_the_name() {
        for (text, renderer, suffix) in [
            ("A/ICU", Some(Renderer::OpenType), "/OT"),
            ("A/OTx/B", Some(Renderer::OpenType), "/OT"),
            ("A/GR/AAT", Some(Renderer::Aat), "/GR/AAT"),
            ("A/B:", None, ""),
            ("A/B: +x ", None, ": +x "),
        ] {
            let options = options(text);
            assert_eq!(options.renderer, renderer, "{text}");
            assert_eq!(options.suffix, suffix, "{text}");
        }
    }

    #[test]
    fn features_have_values() {
        let options = options("A:+smcp;-liga,+salt=2:+aalt=-1; +onu;+ssxx=0;-aalt=3");
        let features: Vec<(String, u32)> = options
            .features
            .iter()
            .map(|(tag, value)| (tag.to_string(), *value))
            .collect();
        let expected = [
            ("smcp", 1),
            ("liga", 0),
            ("salt", 3),
            ("aalt", u32::MAX),
            ("onu ", 1),
            ("ssxx", 1),
            ("aalt", 0),
        ];
        assert_eq!(
            features,
            expected.map(|(tag, value)| (tag.to_owned(), value))
        );
        assert!(options.unknown.is_empty());
    }

    #[test]
    fn values_are_read_like_xetex_reads_them() {
        let all = options(
            "A:script=arab;language=URD;mapping=tex-text;vertical ;shaper=ot;\
             letterspace= 3.5x;extend=1.2;slant=-.25;embolden=2",
        );
        assert_eq!(all.script, Some(Tag(*b"arab")));
        assert_eq!(all.language.as_deref(), Some("URD"));
        assert_eq!(all.mapping.as_deref(), Some("tex-text"));
        assert_eq!(all.shaper.as_deref(), Some("ot"));
        assert!(all.vertical);
        assert_eq!(all.letter_space, 3.5);
        assert_eq!((all.extend, all.slant), (78643, -16383));
        assert_eq!(all.embolden, 2.0);
        assert!(all.unknown.is_empty());
        assert_eq!(options("A:extend=").extend, 0);
        assert_eq!(options("A:extend=2;extend=1e5").extend, 65536);
    }

    #[test]
    fn colors_have_six_or_eight_digits() {
        assert_eq!(options("A:color=FF8000").color, Some([255, 128, 0, 255]));
        assert_eq!(options("A:color=ff800040").color, Some([255, 128, 0, 64]));
        assert_eq!(options("A:color=ff80004012").color, Some([255, 128, 0, 64]));
        for text in ["FF80004", "FF80", "", "red", "FF8000x"] {
            let options = options(&format!("A:color={text}"));
            assert_eq!(options.color, None, "{text}");
            assert_eq!(options.unknown, [format!("color={text}")]);
        }
    }

    #[test]
    fn unknown_options_are_reported() {
        let unknown = |text: &str| options(text).unknown;
        assert_eq!(unknown("A:smcp;+kern;wght=700"), ["smcp", "wght=700"]);
        assert_eq!(
            unknown("A:vertical;vertical=1;Script=latn"),
            ["vertical=1", "Script=latn"]
        );
        assert_eq!(unknown("A:+a;;+b"), [""]);
        assert!(unknown("A::+a").is_empty());
    }
}
