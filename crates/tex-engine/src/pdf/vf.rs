//! Virtual fonts: characters that are small DVI programs.
//!
//! The format is described in "The VPtoVF processor" and "VFtoVP" by Knuth.

use std::collections::HashMap;
use std::sync::Arc;

/// A font that a virtual font refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalFont {
    pub name: String,
    /// Size as a multiple of 2^-20 of the size of the virtual font.
    pub scaled: i32,
    pub design_size: i32,
    pub checksum: u32,
}

/// One step of a packet. Distances are in 2^-20 of the font size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VfOp {
    /// Typesets a character of a local font and moves right.
    Set(u8),
    /// Typesets a character without moving.
    Put(u8),
    Rule {
        height: i32,
        width: i32,
        advance: bool,
    },
    Push,
    Pop,
    Right(i32),
    Down(i32),
    Font(usize),
    Special(Arc<[u8]>),
}

#[derive(Debug, Clone, Default)]
pub struct VirtualFont {
    pub fonts: Vec<LocalFont>,
    pub chars: HashMap<u8, Arc<[VfOp]>>,
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn unsigned(&mut self, bytes: usize) -> Option<u32> {
        let part = self.data.get(self.at..self.at + bytes)?;
        self.at += bytes;
        Some(
            part.iter()
                .fold(0, |value, &byte| value << 8 | u32::from(byte)),
        )
    }

    fn signed(&mut self, bytes: usize) -> Option<i32> {
        let shift = 32 - 8 * bytes as u32;
        Some((self.unsigned(bytes)? << shift) as i32 >> shift)
    }

    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let part = self.data.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(part)
    }
}

impl VirtualFont {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut reader = Reader { data, at: 0 };
        if reader.unsigned(2)? != 247 << 8 | 202 {
            return None;
        }
        let comment = reader.unsigned(1)? as usize;
        reader.bytes(comment + 8)?;
        let mut font = Self::default();
        let mut numbers = HashMap::new();
        loop {
            let op = reader.unsigned(1)?;
            match op {
                0..=242 => {
                    let (length, code) = if op == 242 {
                        let length = reader.unsigned(4)? as usize;
                        let code = reader.unsigned(4)?;
                        reader.unsigned(4)?;
                        (length, code)
                    } else {
                        let code = reader.unsigned(1)?;
                        reader.unsigned(3)?;
                        (op as usize, code)
                    };
                    let packet = reader.bytes(length)?;
                    if let Ok(code) = u8::try_from(code) {
                        font.chars
                            .insert(code, parse_packet(packet, &numbers)?.into());
                    }
                }
                243..=246 => {
                    let number = reader.unsigned(op as usize - 242)?;
                    let checksum = reader.unsigned(4)?;
                    let scaled = reader.signed(4)?;
                    let design_size = reader.signed(4)?;
                    let length = (reader.unsigned(1)? + reader.unsigned(1)?) as usize;
                    let name = String::from_utf8_lossy(reader.bytes(length)?).into_owned();
                    numbers.insert(number, font.fonts.len());
                    font.fonts.push(LocalFont {
                        name,
                        scaled,
                        design_size,
                        checksum,
                    });
                }
                _ => return Some(font),
            }
        }
    }
}

fn parse_packet(packet: &[u8], numbers: &HashMap<u32, usize>) -> Option<Vec<VfOp>> {
    let mut reader = Reader {
        data: packet,
        at: 0,
    };
    let mut ops = Vec::new();
    let (mut w, mut x, mut y, mut z) = (0, 0, 0, 0);
    let mut saved = Vec::new();
    while reader.at < packet.len() {
        let op = reader.unsigned(1)?;
        match op {
            0..=127 => ops.push(VfOp::Set(op as u8)),
            128..=131 => ops.push(VfOp::Set(reader.unsigned(op as usize - 127)? as u8)),
            133..=136 => ops.push(VfOp::Put(reader.unsigned(op as usize - 132)? as u8)),
            132 | 137 => {
                let (height, width) = (reader.signed(4)?, reader.signed(4)?);
                ops.push(VfOp::Rule {
                    height,
                    width,
                    advance: op == 132,
                });
            }
            138 => {}
            141 => {
                saved.push((w, x, y, z));
                ops.push(VfOp::Push);
            }
            142 => {
                (w, x, y, z) = saved.pop()?;
                ops.push(VfOp::Pop);
            }
            143..=146 => ops.push(VfOp::Right(reader.signed(op as usize - 142)?)),
            147..=151 => {
                if op > 147 {
                    w = reader.signed(op as usize - 147)?;
                }
                ops.push(VfOp::Right(w));
            }
            152..=156 => {
                if op > 152 {
                    x = reader.signed(op as usize - 152)?;
                }
                ops.push(VfOp::Right(x));
            }
            157..=160 => ops.push(VfOp::Down(reader.signed(op as usize - 156)?)),
            161..=165 => {
                if op > 161 {
                    y = reader.signed(op as usize - 161)?;
                }
                ops.push(VfOp::Down(y));
            }
            166..=170 => {
                if op > 166 {
                    z = reader.signed(op as usize - 166)?;
                }
                ops.push(VfOp::Down(z));
            }
            171..=234 => ops.push(VfOp::Font(*numbers.get(&(op - 171))?)),
            235..=238 => {
                let number = reader.unsigned(op as usize - 234)?;
                ops.push(VfOp::Font(*numbers.get(&number)?));
            }
            239..=242 => {
                let length = reader.unsigned(op as usize - 238)? as usize;
                ops.push(VfOp::Special(reader.bytes(length)?.into()));
            }
            _ => return None,
        }
    }
    Some(ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_and_local_fonts_are_read() {
        let mut data = vec![247, 202, 1, b'x', 0, 0, 0, 0, 0, 160, 0, 0];
        data.extend([243, 0, 0, 0, 0, 1, 0, 16, 0, 0, 0, 160, 0, 0, 0, 5]);
        data.extend(b"cmr10");
        // Character "A": push, down3 -4096, character 66, pop, w1 3, w0, special.
        let packet = [
            141, 159, 255, 240, 0, 66, 142, 148, 3, 147, 239, 2, b'h', b'i',
        ];
        data.push(packet.len() as u8);
        data.extend([65, 0, 0, 0]);
        data.extend(packet);
        data.push(248);
        let font = VirtualFont::parse(&data).unwrap();
        assert_eq!(font.fonts[0].name, "cmr10");
        assert_eq!(font.fonts[0].scaled, 1 << 20);
        assert_eq!(
            &*font.chars[&65],
            [
                VfOp::Push,
                VfOp::Down(-4096),
                VfOp::Set(66),
                VfOp::Pop,
                VfOp::Right(3),
                VfOp::Right(3),
                VfOp::Special((*b"hi").into()),
            ]
        );
        assert!(VirtualFont::parse(&data[..data.len() - 1]).is_none());
    }
}
