//! Sizes and transformations in the options of a command.

use super::SpecialResult;
use super::value::Reader;
use crate::pdf::image::PageBox;
use crate::pdf::writer::number;
use crate::pdfstate::Matrix;

/// The options `width`, `height`, `depth`, `scale`, `rotate` and so on, in PDF units.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub depth: Option<f64>,
    /// Lower left and upper right corner.
    pub bbox: Option<[f64; 4]>,
    pub clip: Option<bool>,
    scale: (f64, f64),
    rotate: f64,
    matrix: Option<Matrix>,
    /// Only for pictures.
    pub page: i32,
    pub page_box: Option<PageBox>,
    pub hide: bool,
}

pub fn rotation(degrees: f64) -> Matrix {
    // The usual angles must not leave traces of rounding.
    let (sin, cos) = match degrees.rem_euclid(360.0) {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        angle => angle.to_radians().sin_cos(),
    };
    [cos, sin, -sin, cos, 0.0, 0.0]
}

/// `a b c d e f cm`
pub fn operator(matrix: Matrix) -> String {
    let numbers = matrix.map(|value| number(value, 5));
    format!("{} cm", numbers.join(" "))
}

impl Placement {
    /// Reads options as long as names follow.
    pub fn read(reader: &mut Reader) -> SpecialResult<Self> {
        let mut result = Self {
            width: None,
            height: None,
            depth: None,
            bbox: None,
            clip: None,
            scale: (1.0, 1.0),
            rotate: 0.0,
            matrix: None,
            page: 0,
            page_box: None,
            hide: false,
        };
        while let Some(name) = reader.identifier() {
            let done = result.read_option(name, reader);
            done.ok_or_else(|| format!("the option {name} is not known or has a wrong value"))?;
        }
        Ok(result)
    }

    fn read_option(&mut self, name: &str, reader: &mut Reader) -> Option<()> {
        match name {
            "width" => self.width = Some(reader.length()?),
            "height" => self.height = Some(reader.length()?),
            "depth" => self.depth = Some(reader.length()?),
            "scale" => {
                let scale = reader.number()?;
                self.scale = (scale, scale);
            }
            "xscale" => self.scale.0 = reader.number()?,
            "yscale" => self.scale.1 = reader.number()?,
            "rotate" => self.rotate = reader.number()?,
            "bbox" => self.bbox = Some(reader.numbers()?),
            "matrix" => self.matrix = Some(reader.numbers()?),
            "clip" => self.clip = Some(reader.number()? != 0.0),
            "page" => self.page = reader.number()? as i32,
            "pagebox" => {
                self.page_box = Some(match reader.identifier()? {
                    "mediabox" => PageBox::Media,
                    "bleedbox" => PageBox::Bleed,
                    "trimbox" => PageBox::Trim,
                    "artbox" => PageBox::Art,
                    _ => PageBox::Crop,
                });
            }
            "hide" => self.hide = true,
            _ => return None,
        }
        Some(())
    }

    /// The transformation: a matrix, or first the scales and then the rotation.
    pub fn matrix(&self) -> Matrix {
        self.matrix.unwrap_or_else(|| {
            let (x, y) = self.scale;
            let [a, b, c, d, ..] = rotation(self.rotate);
            [x * a, x * b, y * c, y * d, 0.0, 0.0]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matrix(options: &str) -> Matrix {
        let mut reader = Reader::new(options.as_bytes());
        Placement::read(&mut reader).unwrap().matrix()
    }

    #[test]
    fn options_give_a_matrix() {
        assert_eq!(matrix("rotate 90 scale 2"), [0.0, 2.0, -2.0, 0.0, 0.0, 0.0]);
        assert_eq!(
            matrix("xscale 2 rotate 90"),
            [0.0, 2.0, -1.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(
            matrix("matrix 1 0 0 1 5 5 rotate 90"),
            [1.0, 0.0, 0.0, 1.0, 5.0, 5.0]
        );
        assert_eq!(operator(rotation(60.0)), "0.5 0.86603 -0.86603 0.5 0 0 cm");
        assert_eq!(matrix(""), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        for wrong in ["matrix 1 2 3", "foo 1", "width 1 height 2"] {
            assert!(Placement::read(&mut Reader::new(wrong.as_bytes())).is_err());
        }
    }
}
