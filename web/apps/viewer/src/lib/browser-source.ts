const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
const western = new TextDecoder("windows-1252");

// Keep editor offsets in the same decoded UTF-8 text as latexd-wasi::decode_source.
// An older bibliography may mix Western bytes and valid UTF-8 in one line.
export function decodeBrowserSource(bytes: Uint8Array): string {
  if (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    bytes = bytes.subarray(3);
  }
  try {
    return utf8.decode(bytes);
  } catch {
    // Decode only malformed bytes as Windows-1252. Leave valid spans intact.
  }
  let text = "";
  let start = 0;
  for (let i = 0; i < bytes.length; i++) {
    const lead = bytes[i];
    if (lead < 0x80) continue;
    if (lead >= 0xc2 && lead <= 0xf4) {
      const width = lead < 0xe0 ? 2 : lead < 0xf0 ? 3 : 4;
      try {
        utf8.decode(bytes.subarray(i, i + width));
        i += width - 1;
        continue;
      } catch {
        // Truncated or invalid sequence. Try the next byte independently.
      }
    }
    text += utf8.decode(bytes.subarray(start, i)) + western.decode(bytes.subarray(i, i + 1));
    start = i + 1;
  }
  return text + utf8.decode(bytes.subarray(start));
}
