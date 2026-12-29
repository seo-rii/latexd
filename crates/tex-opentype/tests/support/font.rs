use std::sync::Arc;

pub fn words(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|x| x.to_be_bytes()).collect()
}

fn names() -> Vec<u8> {
    let mut table = words(&[0, 4, 54]);
    let mut text = Vec::new();
    for (id, name) in [
        (1, "Triangle"),
        (2, "Regular"),
        (4, "Triangle Regular"),
        (6, "Triangle-Regular"),
    ] {
        let bytes = words(&name.encode_utf16().collect::<Vec<_>>());
        table.extend(words(&[
            3,
            1,
            0x409,
            id,
            bytes.len() as u16,
            text.len() as u16,
        ]));
        text.extend(bytes);
    }
    table.extend(text);
    table
}

/// A default and a Turkish language system with one feature and no lookups.
fn layout(feature: &[u8; 4]) -> Vec<u8> {
    let mut table = words(&[1, 0, 10, 44, 56, 1]);
    table.extend(b"latn");
    table.extend(words(&[8, 10, 1]));
    table.extend(b"TRK ");
    table.extend(words(&[18, 0, 0xffff, 1, 0, 0, 0xffff, 1, 0, 1]));
    table.extend(feature);
    table.extend(words(&[8, 0, 0, 0]));
    table
}

/// A tiny TrueType font in a 1000-unit em. Its f overhangs its advance
/// and its x and A have small overshoots. All outlines are triangles.
pub fn font_data() -> Arc<[u8]> {
    encoded_font_data(3, 10)
}

pub fn encoded_font_data(platform: u16, encoding: u16) -> Arc<[u8]> {
    build_font(platform, encoding, None)
}

pub fn build_font(platform: u16, encoding: u16, math: Option<Vec<u8>>) -> Arc<[u8]> {
    let chars = [' ', 'A', 'f', 'x', 'א', 'ב', '–', '—', '𐀀'];
    let mut cmap = words(&[0, 1, platform, encoding, 0, 12, 12, 0]);
    cmap.extend((16 + 12 * chars.len() as u32).to_be_bytes());
    cmap.extend(0u32.to_be_bytes());
    cmap.extend((chars.len() as u32).to_be_bytes());
    for (i, c) in chars.into_iter().enumerate() {
        for n in [c as u32, c as u32, i as u32 + 1] {
            cmap.extend(n.to_be_bytes());
        }
    }
    let count = chars.len() as u16 + 1;
    let mut head = [0; 27];
    head[9] = 1000;
    let mut hhea = [0; 18];
    hhea[2] = 800;
    hhea[3] = -200i16 as u16;
    hhea[17] = count;
    let mut os2 = [0; 48];
    os2[0] = 2;
    os2[43] = 440;
    os2[44] = 700;
    let mut loca = vec![0];
    let mut glyf = Vec::new();
    let mut hmtx = Vec::new();
    for id in 0..count {
        let (width, right, top) = match id {
            1 => (333, 0, 0),
            2 => (700, 680, 721),
            3 => (300, 351, 700),
            4 => (500, 485, 450),
            _ => (600, 560, 660),
        };
        hmtx.extend(words(&[width, 0]));
        if id != 1 {
            glyf.extend(words(&[1, 0, 0, right, top, 2, 0]));
            glyf.extend([0x31, 0x21, 0x01]);
            glyf.extend(words(&[right, -(right as i16) as u16, top]));
            glyf.push(0);
        }
        loca.push((glyf.len() / 2) as u16);
    }
    let mut post = words(&[2, 0]);
    post.resize(32, 0);
    post.extend(words(&[count, 0, 3, 36, 73, 91, 0, 0, 0, 0, 0]));
    let mut tables = vec![
        (b"GPOS", layout(b"kern")),
        (b"GSUB", layout(b"liga")),
        (b"OS/2", words(&os2)),
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", words(&head)),
        (b"hhea", words(&hhea)),
        (b"hmtx", hmtx),
        (b"loca", words(&loca)),
        (b"maxp", words(&[0, 0x5000, count])),
        (b"name", names()),
        (b"post", post),
    ];
    if let Some(math) = math {
        tables.insert(2, (b"MATH", math));
    }
    let mut file = words(&[1, 0, tables.len() as u16, 0, 0, 0]);
    let mut offset = 12 + 16 * tables.len() as u32;
    for (tag, table) in &tables {
        file.extend(*tag);
        file.extend([0; 4]);
        file.extend(offset.to_be_bytes());
        file.extend((table.len() as u32).to_be_bytes());
        offset += table.len() as u32;
    }
    for (_, table) in tables {
        file.extend(table);
    }
    file.into()
}
