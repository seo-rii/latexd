//! How the worker hands over a TeX file: its path, a line end, and the contents,
//! compressed or not. The engine unpacks them because a worker can not do this
//! without returning to its event loop.

use std::io::Read;

use tex_engine::HostFile;

const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
/// More than any file of a TeX tree. A damaged file must not use up the memory.
const MAX_BYTES: u64 = 256 << 20;

/// The contents of a file that may be compressed. Some web servers unpack `gzip`
/// files on the way.
pub fn unpack(data: Vec<u8>) -> Result<Vec<u8>, String> {
    if !data.starts_with(&GZIP_MAGIC) {
        return Ok(data);
    }
    let mut plain = Vec::with_capacity(data.len() * 4);
    let mut reader = flate2::read::GzDecoder::new(&data[..]).take(MAX_BYTES + 1);
    reader
        .read_to_end(&mut plain)
        .map_err(|error| format!("damaged file: {error}"))?;
    if plain.len() as u64 > MAX_BYTES {
        return Err("file too large".to_owned());
    }
    Ok(plain)
}

pub fn tex_file(mut message: Vec<u8>) -> Result<HostFile, String> {
    let end = message.iter().position(|&byte| byte == b'\n');
    let end = end.ok_or("a file without a path")?;
    let data = message.split_off(end + 1);
    message.truncate(end);
    let path = String::from_utf8(message).map_err(|_| "a path that is not UTF-8")?;
    let data = unpack(data).map_err(|error| format!("{path}: {error}"))?;
    Ok(HostFile {
        path: path.into(),
        data: data.into(),
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn packed(text: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(text).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn compressed_and_plain_files_are_read() {
        for data in [packed(b"\\relax\n"), b"\\relax\n".to_vec()] {
            let file = tex_file([&b"/texmf/tex/a.sty\n"[..], &data].concat()).unwrap();
            assert_eq!(
                (&*file.path, &*file.data),
                ("/texmf/tex/a.sty", &b"\\relax\n"[..])
            );
        }
    }

    #[test]
    fn damaged_files_are_errors() {
        let mut data = packed(&[b'x'; 5000]);
        let middle = data.len() - 6;
        data[middle] ^= 0xFF;
        assert!(unpack(data.clone()).is_err());
        data.truncate(12);
        assert!(unpack(data).is_err());
        assert!(tex_file(b"no line end".to_vec()).is_err());
    }
}
