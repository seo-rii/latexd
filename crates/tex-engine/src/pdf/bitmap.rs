//! Bitmap fonts in the packed format (PK) that Metafont and `gftopk` make.

use std::collections::BTreeMap;

/// The picture of a character. Rows start at a byte; a set bit is black.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Bitmap {
    pub width: usize,
    pub height: usize,
    /// Pixels from the left edge to the reference point.
    pub left: i32,
    /// Pixels from the reference point up to the top edge.
    pub top: i32,
    pub rows: Vec<u8>,
}

impl Bitmap {
    pub fn row_bytes(&self) -> usize {
        self.width.div_ceil(8)
    }
}

/// The characters of a PK file.
pub fn parse(data: &[u8]) -> Option<BTreeMap<u8, Bitmap>> {
    let mut input = Bytes { data, at: 0 };
    if input.unsigned(2)? != 247 << 8 | 89 {
        return None;
    }
    let comment = input.unsigned(1)? as usize;
    input.take(comment + 16)?;
    let mut chars = BTreeMap::new();
    loop {
        match input.unsigned(1)? {
            flag @ 0..=239 => {
                let (code, bitmap) = character(flag, &mut input)?;
                if let Ok(code) = u8::try_from(code) {
                    chars.insert(code, bitmap);
                }
            }
            // Specials have no effect here.
            command @ 240..=243 => {
                let length = input.unsigned(command as usize - 239)? as usize;
                input.take(length)?;
            }
            244 => {
                input.take(4)?;
            }
            245 => return Some(chars),
            246 => {}
            _ => return None,
        }
    }
}

struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let bytes = self.data.get(self.at..self.at.checked_add(length)?)?;
        self.at += length;
        Some(bytes)
    }

    fn unsigned(&mut self, length: usize) -> Option<u32> {
        let push = |value: u32, byte: &u8| value << 8 | u32::from(*byte);
        Some(self.take(length)?.iter().fold(0, push))
    }

    fn signed(&mut self, length: usize) -> Option<i32> {
        let unused = 32 - 8 * length as u32;
        Some((self.unsigned(length)? << unused) as i32 >> unused)
    }
}

/// Reads a character after its first byte. The low bits of that byte tell how many
/// bytes the lengths and sizes have.
fn character(flag: u32, input: &mut Bytes) -> Option<(u32, Bitmap)> {
    let high = flag & 3;
    let (length, code) = match flag & 7 {
        0..=3 => (high << 8 | input.unsigned(1)?, input.unsigned(1)?),
        4..=6 => (high << 16 | input.unsigned(2)?, input.unsigned(1)?),
        _ => (input.unsigned(4)?, input.unsigned(4)?),
    };
    let packet = input.take(length as usize)?;
    let mut packet = Bytes {
        data: packet,
        at: 0,
    };
    // Widths and escapements are taken from the TFM file.
    let size = match flag & 7 {
        0..=3 => {
            packet.take(4)?;
            1
        }
        4..=6 => {
            packet.take(5)?;
            2
        }
        _ => {
            packet.take(12)?;
            4
        }
    };
    let (width, height) = (packet.unsigned(size)?, packet.unsigned(size)?);
    let (left, up) = (packet.signed(size)?, packet.signed(size)?);
    if width > 1 << 15 || height > 1 << 15 {
        return None;
    }
    let mut bitmap = Bitmap {
        width: width as usize,
        height: height as usize,
        left,
        top: up.checked_add(1)?,
        rows: Vec::new(),
    };
    bitmap.rows = vec![0; bitmap.row_bytes() * bitmap.height];
    let raster = &packet.data[packet.at..];
    let small = flag >> 4;
    if small == 14 {
        plain_raster(raster, &mut bitmap)?;
    } else {
        Runs {
            raster,
            nibble: 0,
            small,
            repeat: 0,
        }
        .draw(flag & 8 != 0, &mut bitmap)?;
    }
    Some((code, bitmap))
}

fn set(bitmap: &mut Bitmap, x: usize, y: usize) {
    let at = y * bitmap.row_bytes() + x / 8;
    bitmap.rows[at] |= 0x80 >> (x % 8);
}

/// All pixels, with no space between the rows.
fn plain_raster(raster: &[u8], bitmap: &mut Bitmap) -> Option<()> {
    for y in 0..bitmap.height {
        for x in 0..bitmap.width {
            let bit = y * bitmap.width + x;
            if raster.get(bit / 8)? & 0x80 >> (bit % 8) != 0 {
                set(bitmap, x, y);
            }
        }
    }
    Some(())
}

/// Lengths of white and black runs in turn, as numbers of one or more half bytes.
struct Runs<'a> {
    raster: &'a [u8],
    nibble: usize,
    /// The largest number in one half byte.
    small: u32,
    /// How often the current row comes again.
    repeat: usize,
}

impl Runs<'_> {
    fn nibble(&mut self) -> Option<u32> {
        let byte = u32::from(*self.raster.get(self.nibble / 2)?);
        self.nibble += 1;
        Some(if self.nibble % 2 == 1 {
            byte >> 4
        } else {
            byte & 15
        })
    }

    /// The next number. Repeat counts before it are stored on the way.
    fn number(&mut self) -> Option<usize> {
        let first = match self.nibble()? {
            15 => {
                self.repeat = 1;
                self.nibble()?
            }
            14 => {
                let first = self.nibble()?;
                self.repeat = self.value(first)?;
                self.nibble()?
            }
            first => first,
        };
        self.value(first)
    }

    fn value(&mut self, first: u32) -> Option<usize> {
        let small = self.small;
        let value = match first {
            0 => {
                // One more digit for each zero in front of the first other digit.
                let mut digits = 1;
                let mut value = loop {
                    match self.nibble()? {
                        0 => digits += 1,
                        digit => break digit,
                    }
                };
                for _ in 0..digits {
                    value = value.checked_mul(16)?.checked_add(self.nibble()?)?;
                }
                value - 15 + (13 - small) * 16 + small
            }
            1..=13 if first <= small => first,
            1..=13 => (first - small - 1) * 16 + self.nibble()? + small + 1,
            _ => return None,
        };
        Some(value as usize)
    }

    fn draw(mut self, mut black: bool, bitmap: &mut Bitmap) -> Option<()> {
        let (mut x, mut y) = (0, 0);
        if bitmap.width == 0 {
            return Some(());
        }
        while y < bitmap.height {
            let mut run = self.number()?;
            while run > 0 {
                let part = run.min(bitmap.width - x);
                if y >= bitmap.height {
                    return None;
                }
                if black {
                    (x..x + part).for_each(|x| set(bitmap, x, y));
                }
                x += part;
                run -= part;
                if x == bitmap.width {
                    let bytes = bitmap.row_bytes();
                    let row = bitmap.rows[y * bytes..(y + 1) * bytes].to_vec();
                    for copy in y + 1..=(y + self.repeat).min(bitmap.height - 1) {
                        bitmap.rows[copy * bytes..(copy + 1) * bytes].copy_from_slice(&row);
                    }
                    y += 1 + std::mem::take(&mut self.repeat);
                    x = 0;
                }
            }
            black = !black;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file with one character in the short form.
    fn file(flag: u8, size: [u8; 2], raster: &[u8]) -> Vec<u8> {
        let mut data = vec![247, 89, 1, b'x'];
        data.extend([0; 16]);
        data.extend([flag, 8 + raster.len() as u8, b'A', 0, 0, 0, 5]);
        data.extend([size[0], size[1], 0xFF, 3]);
        data.extend(raster);
        data.extend([246, 245]);
        data
    }

    fn picture(bitmap: &Bitmap) -> Vec<String> {
        bitmap
            .rows
            .chunks(bitmap.row_bytes())
            .map(|row| {
                (0..bitmap.width)
                    .map(|x| {
                        if row[x / 8] & 0x80 >> (x % 8) != 0 {
                            '*'
                        } else {
                            '.'
                        }
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn runs_with_repeated_rows() {
        // Numbers up to 8 have one digit. The first run is black: 3 black, then
        // "repeat this row twice", 2 white and 1 black, and 6 white for two rows.
        let numbers = [3, 14, 2, 2, 1, 6];
        let raster: Vec<u8> = numbers.chunks(2).map(|n| n[0] << 4 | n[1]).collect();
        let chars = parse(&file(8 << 4 | 8, [3, 6], &raster)).unwrap();
        let bitmap = &chars[&b'A'];
        assert_eq!(
            picture(bitmap),
            ["***", "..*", "..*", "..*", "...", "..."],
            "{bitmap:?}"
        );
        assert_eq!((bitmap.left, bitmap.top), (-1, 4));
    }

    #[test]
    fn plain_bits_and_damaged_files() {
        let data = file(14 << 4, [3, 3], &[0b1010_1010, 0b1000_0000]);
        let chars = parse(&data).unwrap();
        assert_eq!(picture(&chars[&b'A']), ["*.*", ".*.", "*.*"]);
        for length in 0..data.len() - 1 {
            assert_eq!(parse(&data[..length]), None);
        }
    }

    #[test]
    fn long_numbers() {
        let mut runs = Runs {
            // 0 1 2: 2 digits; with 13 as the largest small number.
            raster: &[0x01, 0x20, 0x01, 0x23],
            nibble: 0,
            small: 13,
            repeat: 0,
        };
        assert_eq!(runs.number(), Some(18 - 15 + 13));
        assert_eq!(runs.number(), Some(0x123 - 15 + 13));
        let mut runs = Runs {
            raster: &[0x91, 0xF8],
            nibble: 0,
            small: 8,
            repeat: 0,
        };
        assert_eq!((runs.number(), runs.repeat), (Some(10), 0));
        assert_eq!((runs.number(), runs.repeat), (Some(8), 1));
    }
}
