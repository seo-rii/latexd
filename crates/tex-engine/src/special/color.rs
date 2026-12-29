//! Colours of `\special`.

use super::value::Reader;
use super::{Outcome, SpecialResult};
use crate::pdf::page::Bytes;
use crate::pdf::writer::number;
use crate::state::Engine;

/// The color names of dvips, sorted, with cyan, magenta, yellow and black in percent.
const NAMES: [(&str, [u8; 4]); 68] = [
    ("Apricot", [0, 32, 52, 0]),
    ("Aquamarine", [82, 0, 30, 0]),
    ("Bittersweet", [0, 75, 100, 24]),
    ("Black", [0, 0, 0, 100]),
    ("Blue", [100, 100, 0, 0]),
    ("BlueGreen", [85, 0, 33, 0]),
    ("BlueViolet", [86, 91, 0, 4]),
    ("BrickRed", [0, 89, 94, 28]),
    ("Brown", [0, 81, 100, 60]),
    ("BurntOrange", [0, 51, 100, 0]),
    ("CadetBlue", [62, 57, 23, 0]),
    ("CarnationPink", [0, 63, 0, 0]),
    ("Cerulean", [94, 11, 0, 0]),
    ("CornflowerBlue", [65, 13, 0, 0]),
    ("Cyan", [100, 0, 0, 0]),
    ("Dandelion", [0, 29, 84, 0]),
    ("DarkOrchid", [40, 80, 20, 0]),
    ("Emerald", [100, 0, 50, 0]),
    ("ForestGreen", [91, 0, 88, 12]),
    ("Fuchsia", [47, 91, 0, 8]),
    ("Goldenrod", [0, 10, 84, 0]),
    ("Gray", [0, 0, 0, 50]),
    ("Green", [100, 0, 100, 0]),
    ("GreenYellow", [15, 0, 69, 0]),
    ("JungleGreen", [99, 0, 52, 0]),
    ("Lavender", [0, 48, 0, 0]),
    ("LimeGreen", [50, 0, 100, 0]),
    ("Magenta", [0, 100, 0, 0]),
    ("Mahogany", [0, 85, 87, 35]),
    ("Maroon", [0, 87, 68, 32]),
    ("Melon", [0, 46, 50, 0]),
    ("MidnightBlue", [98, 13, 0, 43]),
    ("Mulberry", [34, 90, 0, 2]),
    ("NavyBlue", [94, 54, 0, 0]),
    ("OliveGreen", [64, 0, 95, 40]),
    ("Orange", [0, 61, 87, 0]),
    ("OrangeRed", [0, 100, 50, 0]),
    ("Orchid", [32, 64, 0, 0]),
    ("Peach", [0, 50, 70, 0]),
    ("Periwinkle", [57, 55, 0, 0]),
    ("PineGreen", [92, 0, 59, 25]),
    ("Plum", [50, 100, 0, 0]),
    ("ProcessBlue", [96, 0, 0, 0]),
    ("Purple", [45, 86, 0, 0]),
    ("RawSienna", [0, 72, 100, 45]),
    ("Red", [0, 100, 100, 0]),
    ("RedOrange", [0, 77, 87, 0]),
    ("RedViolet", [7, 90, 0, 34]),
    ("Rhodamine", [0, 82, 0, 0]),
    ("RoyalBlue", [100, 50, 0, 0]),
    ("RoyalPurple", [75, 90, 0, 0]),
    ("RubineRed", [0, 100, 13, 0]),
    ("Salmon", [0, 53, 38, 0]),
    ("SeaGreen", [69, 0, 50, 0]),
    ("Sepia", [0, 83, 100, 70]),
    ("SkyBlue", [62, 0, 12, 0]),
    ("SpringGreen", [26, 0, 76, 0]),
    ("Tan", [14, 42, 56, 0]),
    ("TealBlue", [86, 0, 34, 2]),
    ("Thistle", [12, 59, 0, 0]),
    ("Turquoise", [85, 0, 20, 0]),
    ("Violet", [79, 88, 0, 0]),
    ("VioletRed", [0, 81, 0, 0]),
    ("White", [0, 0, 0, 0]),
    ("WildStrawberry", [0, 96, 39, 0]),
    ("Yellow", [0, 0, 100, 0]),
    ("YellowGreen", [44, 0, 74, 0]),
    ("YellowOrange", [0, 42, 100, 0]),
];

/// One color for areas or for lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paint {
    /// The numbers before the operator.
    values: Bytes,
    space: Space,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// The name of a resource that the document provides.
    Named(Bytes),
    /// A color space with this object number.
    Object(i32),
}

/// The current color.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Color {
    pub fill: Paint,
    pub stroke: Paint,
}

impl Paint {
    /// `None` if the number of components or one of them is wrong.
    fn new(values: &[f64]) -> Option<Self> {
        let space = match values.len() {
            1 => Space::Gray,
            3 => Space::Rgb,
            4 => Space::Cmyk,
            _ => return None,
        };
        Self::in_space(values, space)
    }

    fn in_space(values: &[f64], space: Space) -> Option<Self> {
        if values.iter().any(|value| !(0.0..=1.0).contains(value)) {
            return None;
        }
        let text: Vec<String> = values.iter().map(|&value| number(value, 3)).collect();
        let values = text.join(" ").into_bytes().into();
        Some(Self { values, space })
    }

    fn operators(&self, out: &mut Vec<u8>, stroke: bool) {
        let (select, set) = if stroke { ("CS", "SC") } else { ("cs", "sc") };
        match &self.space {
            Space::Gray | Space::Rgb | Space::Cmyk => {
                let operator = match (&self.space, stroke) {
                    (Space::Gray, false) => "g",
                    (Space::Gray, true) => "G",
                    (Space::Rgb, false) => "rg",
                    (Space::Rgb, true) => "RG",
                    (_, false) => "k",
                    (_, true) => "K",
                };
                out.extend_from_slice(&self.values);
                out.push(b' ');
                out.extend_from_slice(operator.as_bytes());
            }
            Space::Named(name) => {
                out.push(b'/');
                out.extend_from_slice(name);
                out.extend_from_slice(format!(" {select} ").as_bytes());
                out.extend_from_slice(&self.values);
                out.extend_from_slice(format!(" {set}").as_bytes());
            }
            Space::Object(object) => {
                out.extend_from_slice(format!("/XC{object} {select} ").as_bytes());
                out.extend_from_slice(&self.values);
                out.extend_from_slice(
                    format!(" {set}{}", if stroke { "N" } else { "n" }).as_bytes(),
                );
            }
        }
    }
}

impl Default for Color {
    /// Black.
    fn default() -> Self {
        Self::both(Paint {
            values: b"0"[..].into(),
            space: Space::Gray,
        })
    }
}

impl Color {
    fn both(paint: Paint) -> Self {
        Self {
            fill: paint.clone(),
            stroke: paint,
        }
    }

    /// The operators that select this color.
    pub fn operators(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.stroke.operators(&mut out, true);
        out.push(b' ');
        self.fill.operators(&mut out, false);
        out
    }

    /// The objects of the color spaces that the operators name.
    pub fn space_objects(&self) -> impl Iterator<Item = i32> {
        [&self.fill, &self.stroke]
            .into_iter()
            .filter_map(|paint| match paint.space {
                Space::Object(object) => Some(object),
                _ => None,
            })
    }
}

fn from_hsb([hue, saturation, brightness]: [f64; 3]) -> [f64; 3] {
    let sector = hue * 6.0;
    let part = sector - sector.floor();
    let low = brightness * (1.0 - saturation);
    let falling = brightness * (1.0 - saturation * part);
    let rising = brightness * (1.0 - saturation * (1.0 - part));
    match sector.floor() as i32 {
        1 => [falling, brightness, low],
        2 => [low, brightness, rising],
        3 => [low, falling, brightness],
        4 => [rising, low, brightness],
        5 => [brightness, low, falling],
        _ => [brightness, rising, low],
    }
}

/// Reads the color of `color` and `background`: a model with its numbers or a name.
pub fn read_color(reader: &mut Reader) -> Option<Color> {
    let model = reader.identifier()?;
    let paint = match model {
        "rgb" => Paint::new(&reader.numbers::<3>()?),
        "cmyk" => Paint::new(&reader.numbers::<4>()?),
        "gray" => Paint::new(&reader.numbers::<1>()?),
        "hsb" => {
            let values = reader.numbers::<3>()?;
            if values.iter().any(|value| !(0.0..=1.0).contains(value)) {
                return None;
            }
            Paint::new(&from_hsb(values).map(|value| value.clamp(0.0, 1.0)))
        }
        "spot" => {
            let name: Bytes = reader.token().into();
            Paint::in_space(&reader.numbers::<1>()?, Space::Named(name))
        }
        name => {
            let at = NAMES.binary_search_by_key(&name, |entry| entry.0).ok()?;
            Paint::new(&NAMES[at].1.map(|percent| f64::from(percent) / 100.0))
        }
    }?;
    Some(Color::both(paint))
}

impl Engine {
    /// `color push`, `color pop` and `color` with a new default.
    pub(super) fn color_special(&mut self, reader: &mut Reader) -> Outcome {
        let mut ahead = *reader;
        match ahead.identifier() {
            Some("push") => {
                *reader = ahead;
                let color = read_color(reader).ok_or("this is not a color")?;
                self.pdf.special.colors.push(color);
            }
            Some("pop") => {
                *reader = ahead;
                return self.pop_color();
            }
            _ => {
                let color = read_color(reader).ok_or("this is not a color")?;
                let nested = !self.pdf.special.colors.is_empty();
                self.pdf.special.colors.clear();
                self.pdf.special.default_color = color;
                self.show_color();
                if nested {
                    return Err("this color ends all colors that were open".into());
                }
            }
        }
        self.show_color();
        Ok(())
    }

    fn pop_color(&mut self) -> Outcome {
        if self.pdf.special.colors.pop().is_none() {
            return Err("no color is open".into());
        }
        self.show_color();
        Ok(())
    }

    /// `pdf:bcolor` and `pdf:setcolor`: color arrays for areas and lines, or for one
    /// of them.
    pub(super) fn begin_color(&mut self, reader: &mut Reader, replace: bool) -> Outcome {
        let mut color = self.pdf.special.color().clone();
        let mut ahead = *reader;
        let word = ahead.identifier();
        if matches!(word, Some("fill" | "stroke")) {
            *reader = ahead;
        }
        let paint = self.read_paint(reader)?;
        match word {
            Some("fill") => color.fill = paint,
            Some("stroke") => color.stroke = paint,
            _ => {
                color = Color::both(paint);
                if reader.peek() == Some(b'[') {
                    color.stroke = self.read_paint(reader)?;
                }
            }
        }
        let special = &mut self.pdf.special;
        if replace {
            *special.colors.last_mut().ok_or("no color is open")? = color;
        } else {
            special.colors.push(color);
        }
        self.show_color();
        Ok(())
    }

    pub(super) fn end_color(&mut self) -> Outcome {
        self.pop_color()
    }

    /// `[0 0.5 1]`, a number for gray, or the object of a color space and an array.
    fn read_paint(&mut self, reader: &mut Reader) -> SpecialResult<Paint> {
        let space = match reader.object_name() {
            Some(name) => Some(Space::Object(self.object_of(&name))),
            None => None,
        };
        let in_array = reader.accept("[");
        let mut values = Vec::new();
        while let Some(value) = reader.number() {
            values.push(value);
            if !in_array {
                break;
            }
        }
        if in_array && !reader.accept("]") {
            return Err("this is not a color".into());
        }
        let paint = match space {
            Some(space) => Paint::in_space(&values, space),
            None => Paint::new(&values),
        };
        paint.ok_or_else(|| "this is not a color".into())
    }

    /// `background`, `pdf:bgcolor` and `x:backgroundcolor`: the color of this page and
    /// of all that follow.
    pub(super) fn background_special(&mut self, reader: &mut Reader, array: bool) -> Outcome {
        let paint = if array && reader.peek() != Some(b'g') {
            self.read_paint(reader)?
        } else {
            read_color(reader).ok_or("this is not a color")?.fill
        };
        self.pdf.special.background = Some(paint);
        Ok(())
    }

    /// Selects the current color again.
    pub(super) fn show_color(&mut self) {
        let color = self.pdf.special.color().clone();
        for object in color.space_objects() {
            self.use_color_space(object);
        }
        self.place_direct(&color.operators());
    }
}

/// The operators that paint a page of the given size, or `None` for a white one.
pub fn paint_page(paint: &Paint, width: f64, height: f64) -> Option<Vec<u8>> {
    if paint.space == Space::Gray && &*paint.values == b"1" {
        return None;
    }
    let mut out = b"q ".to_vec();
    paint.operators(&mut out, false);
    let area = format!(" 0 0 {} {} re f Q", number(width, 4), number(height, 4));
    out.extend_from_slice(area.as_bytes());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operators(text: &str) -> Option<String> {
        let color = read_color(&mut Reader::new(text.as_bytes()))?;
        Some(String::from_utf8(color.operators()).unwrap())
    }

    #[test]
    fn colors_become_operators() {
        assert!(NAMES.is_sorted_by_key(|entry| entry.0));
        let same = |text: &str, expected: &str| {
            assert_eq!(operators(text).as_deref(), Some(expected), "{text}");
        };
        same("rgb 1 0.123456 0", "1 0.123 0 RG 1 0.123 0 rg");
        same("cmyk 0 0 0 1", "0 0 0 1 K 0 0 0 1 k");
        same("gray .5", "0.5 G 0.5 g");
        same("hsb 0.5 1 1", "0 1 1 RG 0 1 1 rg");
        same("Red", "0 1 1 0 K 0 1 1 0 k");
        same("spot foo 0.3", "/foo CS 0.3 SC /foo cs 0.3 sc");
        for wrong in ["rgb 1 0", "rgb 1.5 0 0", "black", "0", "", "gray"] {
            assert_eq!(operators(wrong), None, "{wrong}");
        }
    }
}
