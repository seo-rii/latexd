//! Convert a METAFONT generic font to PK when the browser asks for it.
//!
//! GF paints rows with alternating white and black runs. PK's uncompressed
//! raster concatenates those rows without padding. The font is already in
//! memory, so use long packets and leave compression to the PDF writer.

const MAX_FILE: usize = 4 << 20;
const MAX_PIXELS: usize = 16 << 20;
const MAX_SIDE: usize = 4096;

#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(bytes)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn unsigned(&mut self, count: u8) -> Option<usize> {
        let bytes = self.take(count as usize)?;
        Some(bytes.iter().fold(0, |v, &b| (v << 8) | b as usize))
    }

    fn word(&mut self) -> Option<i32> {
        Some(i32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    // Specials and no-ops do not contribute to the bitmap.
    fn command(&mut self) -> Option<u8> {
        loop {
            match self.byte()? {
                op @ 239..=242 => {
                    let size = self.unsigned(op - 238)?;
                    self.take(size)?;
                }
                243 => {
                    self.take(4)?;
                }
                244 => {}
                op => return Some(op),
            }
        }
    }
}

struct Location {
    code: u8,
    dx: i32,
    dy: i32,
    advance: i32,
    start: usize,
}

/// One 8-bit font at the requested resolution. Invalid or unsupported fonts
/// give the same missing-font diagnostic as an absent PK file.
pub(crate) fn make_pk(data: &[u8], dpi: u32) -> Option<Vec<u8>> {
    if data.len() > MAX_FILE || !data.len().is_multiple_of(4) || !data.starts_with(&[247, 131]) {
        return None;
    }
    let body = 3 + *data.get(2)? as usize;
    let end = data.iter().rposition(|&b| b != 223)?;
    if data.len() - end < 5 || data[end] != 131 {
        return None;
    }
    let mut trailer = Reader(data.get(end.checked_sub(5)?..end)?);
    if trailer.byte()? != 249 {
        return None;
    }
    let post = trailer.unsigned(4)?;
    let mut table = Reader(data.get(post..end - 5)?);
    if table.byte()? != 248 {
        return None;
    }
    table.take(4)?;
    let mut pk = vec![247, 89, 0];
    pk.extend_from_slice(table.take(8)?); // design size and checksum
    for _ in 0..2 {
        let pixels_per_point = table.word()?;
        let resolution = (f64::from(pixels_per_point) * 72.27 / 65536.0).round();
        if dpi == 0 || resolution != f64::from(dpi) {
            return None;
        }
        pk.extend(pixels_per_point.to_be_bytes());
    }
    table.take(16)?; // Global bounds. Each glyph has its own box.
    let mut locations = Vec::new();
    let mut seen = [false; 256];
    while !table.0.is_empty() {
        let op = table.byte()?;
        if op == 244 {
            continue;
        }
        let code = table.byte()?;
        if std::mem::replace(&mut seen[code as usize], true) {
            return None;
        }
        let (dx, dy) = match op {
            245 => (table.word()?, table.word()?),
            246 => (i32::from(table.byte()?) << 16, 0),
            _ => return None,
        };
        locations.push(Location {
            code,
            dx,
            dy,
            advance: table.word()?,
            start: table.unsigned(4)?,
        });
    }
    // Bounding each character by the next one's start also bounds total
    // decoding work when several pointers refer to the same data.
    locations.sort_unstable_by_key(|entry| entry.start);
    if locations.first()?.start < body {
        return None;
    }
    let mut budget = MAX_PIXELS;
    for (i, entry) in locations.iter().enumerate() {
        let stop = locations.get(i + 1).map_or(post, |next| next.start);
        let glyph = Reader(data.get(entry.start..stop)?);
        character(glyph, entry, &mut budget, &mut pk)?;
    }
    pk.push(245);
    while !pk.len().is_multiple_of(4) {
        pk.push(246);
    }
    Some(pk)
}

fn character(
    mut input: Reader<'_>,
    entry: &Location,
    budget: &mut usize,
    pk: &mut Vec<u8>,
) -> Option<()> {
    // GF's right edge is exclusive. Row coordinates include both ends.
    let (left, top, width, rows) = match input.command()? {
        67 if input.word()? == i32::from(entry.code) => {
            input.take(4)?; // previous character with this code
            let left = input.word()?;
            let right = input.word()?;
            let bottom = input.word()?;
            let top = input.word()?;
            (
                left,
                top,
                right.checked_sub(left)?,
                top.checked_sub(bottom)?,
            )
        }
        68 if input.byte()? == entry.code => {
            let width = i32::from(input.byte()?);
            let right = i32::from(input.byte()?);
            let rows = i32::from(input.byte()?);
            (right - width, i32::from(input.byte()?), width, rows)
        }
        _ => return None,
    };
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(rows).ok()?.checked_add(1)?;
    if width > MAX_SIDE
        || height > MAX_SIDE
        || left.unsigned_abs() > 32767
        || top.unsigned_abs() > 32767
    {
        return None;
    }
    *budget = budget.checked_sub(width * height)?;
    // GF can include entirely white edge rows or columns. PK positions
    // the tight ink rectangle, measured from the same reference point.
    let (mut x0, mut x1, mut y0, mut y1) = (width, 0, height, 0);
    runs(input, width, height, |x, end, y| {
        x0 = x0.min(x);
        x1 = x1.max(end);
        y0 = y0.min(y);
        y1 = y + 1;
    })?;
    let (w, h, xoff, yoff) = if x1 == 0 {
        (0, 0, 0, 0)
    } else {
        (x1 - x0, y1 - y0, -left - x0 as i32, top - y0 as i32)
    };
    let bytes = (w * h).div_ceil(8);
    pk.push(0xe7); // dyn_f = 14, long packet
    for value in [
        28 + bytes as i32,
        i32::from(entry.code),
        entry.advance,
        entry.dx,
        entry.dy,
        w as i32,
        h as i32,
        xoff,
        yoff,
    ] {
        pk.extend(value.to_be_bytes());
    }
    let start = pk.len();
    pk.resize(start + bytes, 0);
    runs(input, width, height, |x, end, y| {
        let row = (y - y0) * w;
        for bit in row + x - x0..row + end - x0 {
            pk[start + bit / 8] |= 128 >> (bit % 8);
        }
    })
}

/// Call `ink` for the nonempty black spans, in row order.
fn runs(
    mut input: Reader<'_>,
    width: usize,
    height: usize,
    mut ink: impl FnMut(usize, usize, usize),
) -> Option<()> {
    let (mut x, mut y, mut black) = (0, 0, false);
    loop {
        match input.command()? {
            op @ 0..=66 => {
                let run = if op < 64 {
                    op as usize
                } else {
                    input.unsigned(op - 63)?
                };
                let end = x + run;
                if end > width || y >= height {
                    return None;
                }
                if black && run > 0 {
                    ink(x, end, y);
                }
                x = end;
                black = !black;
            }
            69 => return Some(()),
            op @ 70..=73 => {
                y += 1 + input.unsigned(op - 70)?;
                x = 0;
                black = false;
            }
            op @ 74..=238 => {
                y += 1;
                x = (op - 74) as usize;
                black = true;
            }
            _ => return None,
        }
        if x > width || y >= height {
            return None;
        }
    }
}

// A short packet, including a special before the character. At 600 dpi
// the resolution is 544093 in units of 1/65536 pixel per point.
#[cfg(test)]
pub(crate) fn sample(width: u8, rows: u8, commands: &[u8]) -> Vec<u8> {
    let mut data = vec![
        247, 131, 0, 239, 1, b'x', 68, b'A', width, width, rows, rows,
    ];
    data.extend(commands);
    data.push(69);
    let post = data.len() as i32;
    data.push(248);
    for value in [
        post,
        10 << 20,
        0,
        544093,
        544093,
        0,
        width.into(),
        0,
        rows.into(),
    ] {
        data.extend(value.to_be_bytes());
    }
    data.extend([246, b'A', width]);
    data.extend((1i32 << 19).to_be_bytes());
    data.extend(3i32.to_be_bytes());
    data.push(249);
    data.extend(post.to_be_bytes());
    data.extend([131, 223, 223, 223, 223]);
    while !data.len().is_multiple_of(4) {
        data.push(223);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_white_edges_and_joins_partial_bytes_across_rows() {
        // Skip an empty row. The next three have 01110, 00100 and
        // 01010. Leave the last row empty.
        let gf = sample(5, 4, &[70, 1, 3, 76, 1, 75, 1, 1, 1]);
        let pk = make_pk(&gf, 600).unwrap();
        assert_eq!(&pk[..3], &[247, 89, 0]);
        assert_eq!(pk[19], 0xe7);
        let actual: Vec<i32> = pk[20..56]
            .chunks_exact(4)
            .map(|word| i32::from_be_bytes(word.try_into().unwrap()))
            .collect();
        assert_eq!(actual, [30, 65, 1 << 19, 5 << 16, 0, 3, 3, -1, 3]);
        assert_eq!(&pk[56..], &[0b11101010, 0x80, 245, 246]);
    }

    #[test]
    fn rejects_truncated_glyphs_and_inconsistent_sizes() {
        let mut gf = sample(8, 0, &[0, 8]);
        for n in 0..gf.len() {
            assert!(make_pk(&gf[..n], 600).is_none());
        }
        assert!(make_pk(&gf, 300).is_none());
        assert!(make_pk(&sample(8, 0, &[0, 9]), 600).is_none());
        assert!(make_pk(&sample(8, 0, &[74, 2]), 600).is_none());
        assert!(make_pk(&sample(8, 0, &[66]), 600).is_none());
        gf[6] = 67;
        assert!(make_pk(&gf, 600).is_none());
        assert!(make_pk(&vec![0; MAX_FILE + 1], 600).is_none());
    }
}
