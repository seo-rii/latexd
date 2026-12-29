//! Answers questions about fonts for `scripts/compare_tex_opentype.py`: one JSON
//! value per line on the standard input, one answer per line on the output.

use std::error::Error;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::Path;

use serde_json::{Value, json};
use tex_opentype::{Direction, Face, FontIndex, FontRequest, Instance};

fn main() -> Result<(), Box<dyn Error>> {
    let mut probe = Probe {
        index: FontIndex::default(),
    };
    let mut output = BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let answer = probe.answer(&serde_json::from_str(&line?)?)?;
        writeln!(output, "{answer}")?;
    }
    Ok(output.flush()?)
}

struct Probe {
    index: FontIndex,
}

impl Probe {
    fn answer(&mut self, question: &Value) -> Result<Value, Box<dyn Error>> {
        let text = |key: &str| question[key].as_str().ok_or(format!("no {key}"));
        let number = |key: &str| question[key].as_i64().unwrap_or(0) as i32;
        match text("ask")? {
            "measure" => {
                let data = std::fs::read(text("path")?)?;
                let Some(face) = Face::new(data.into(), number("index") as u32) else {
                    return Ok(Value::Null);
                };
                let request = FontRequest::parse(&format!("font:{}", text("options")?))
                    .ok_or("invalid options")?;
                let font = Instance::new(face, number("size"), request.options);
                let metrics = font.metrics();
                let mut boxes = Vec::new();
                for c in text("chars")?.chars() {
                    let id = font.glyph_of(c);
                    let ch = font.character(c);
                    let ink = font.glyph(id);
                    boxes.push(json!([
                        ch.width,
                        ch.height,
                        ch.depth,
                        ch.italic_correction,
                        ink.left,
                        ink.height,
                        ink.right,
                        ink.depth,
                        id
                    ]));
                }
                let shaped = font.shape(text("text")?, Direction::Auto);
                let glyphs: Vec<_> = shaped.glyphs.iter().map(|g| (g.id, g.x, g.y)).collect();
                Ok(json!({
                    "metrics": metrics.dimensions,
                    "math": font.math().and_then(|m| m.constants()).map(|c| c.dimensions().to_vec()),
                    "box": [shaped.width, metrics.ascent, metrics.descent],
                    "characters": boxes,
                    "glyphs": glyphs,
                    "width": shaped.width,
                }))
            }
            "directory" => {
                self.index.add_directory(Path::new(text("path")?));
                Ok(json!(self.index.len()))
            }
            "file" => {
                let path = text("path")?;
                Ok(json!(self.index.add(path, &std::fs::read(path)?)))
            }
            "names" => {
                let index = serde_json::to_value(&self.index)?;
                Ok(index["fonts"].clone())
            }
            "find" => {
                let Some(request) = FontRequest::parse(text("name")?) else {
                    return Ok(Value::Null);
                };
                let found = self.index.find_place(&request.place, number("size"));
                Ok(found.map_or(Value::Null, |font| {
                    json!([font.path, font.index, font.full_name, font.design_size])
                }))
            }
            other => Err(format!("unknown question {other}").into()),
        }
    }
}
