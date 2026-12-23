/** Reads the archives in which papers are exchanged, and writes one with the changed source. */

type Files = Record<string, Uint8Array>;

const LOCAL = 0x04034b50;
const CENTRAL = 0x02014b50;
const END = 0x06054b50;
/** The names in an archive are UTF-8. */
const UTF8 = 0x0800;

/** The files in a `.zip`, `.tar`, `.tar.gz` or `.gz`, which are told apart by their content. */
export async function unpack(name: string, archive: Uint8Array): Promise<Files> {
  let files: Files;
  if (archive[0] === 0x50 && archive[1] === 0x4b) {
    files = await readZip(archive);
  } else if (archive[0] === 0x1f && archive[1] === 0x8b) {
    const content = await inflate(archive, "gzip");
    // arXiv sends papers of a single file without a folder around them.
    files = isTar(content) ? readTar(content) : { [name.replace(/\.gz$/i, "").replace(/(\.tex)?$/i, ".tex")]: content };
  } else if (isTar(archive)) {
    files = readTar(archive);
  } else {
    throw new Error(`${name} is not a .zip or .tar.gz archive.`);
  }
  return withoutCommonFolder(files);
}

export function withoutCommonFolder(files: Files): Files {
  const names = Object.keys(files);
  const folder = names[0]?.slice(0, names[0].indexOf("/") + 1);
  if (!folder || !names.every((name) => name.startsWith(folder))) {
    return files;
  }
  return withoutCommonFolder(Object.fromEntries(names.map((name) => [name.slice(folder.length), files[name]])));
}

async function inflate(bytes: Uint8Array, format: CompressionFormat) {
  const stream = new Blob([bytes as BlobPart]).stream().pipeThrough(new DecompressionStream(format));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

function isTar(bytes: Uint8Array) {
  return text(bytes.subarray(257, 262)) === "ustar";
}

function text(bytes: Uint8Array) {
  const end = bytes.indexOf(0);
  return new TextDecoder().decode(end < 0 ? bytes : bytes.subarray(0, end));
}

function readTar(bytes: Uint8Array): Files {
  const files: Files = {};
  let longName: string | null = null;
  for (let at = 0; at + 512 <= bytes.length && bytes[at];) {
    const header = bytes.subarray(at, at + 512);
    const size = parseInt(text(header.subarray(124, 136)).trim(), 8) || 0;
    const content = bytes.subarray(at + 512, at + 512 + size);
    const type = String.fromCharCode(header[156]);
    const prefix = text(header.subarray(345, 500));
    if (type === "L") {
      longName = text(content);
    } else if (type === "x") {
      longName = /^\d+ path=(.*)$/m.exec(text(content))?.[1] ?? null;
    } else {
      if (type === "0" || type === "\0") {
        const name = longName ?? `${prefix && `${prefix}/`}${text(header.subarray(0, 100))}`;
        files[name.replace(/^(\.?\/)+/, "")] = content.slice();
      }
      longName = null;
    }
    at += 512 + Math.ceil(size / 512) * 512;
  }
  return files;
}

async function readZip(bytes: Uint8Array): Promise<Files> {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let end = bytes.length - 22;
  while (end >= 0 && view.getUint32(end, true) !== END) {
    end -= 1;
  }
  if (end < 0) {
    throw new Error("The .zip archive is damaged.");
  }
  const files: Files = {};
  let at = view.getUint32(end + 16, true);
  for (let count = view.getUint16(end + 10, true); count > 0; count -= 1) {
    if (view.getUint32(at, true) !== CENTRAL) {
      throw new Error("The .zip archive is damaged.");
    }
    const method = view.getUint16(at + 10, true);
    const size = view.getUint32(at + 20, true);
    const nameLength = view.getUint16(at + 28, true);
    const name = new TextDecoder().decode(bytes.subarray(at + 46, at + 46 + nameLength));
    const local = view.getUint32(at + 42, true);
    at += 46 + nameLength + view.getUint16(at + 30, true) + view.getUint16(at + 32, true);
    if (name.endsWith("/")) {
      continue;
    }
    const start = local + 30 + view.getUint16(local + 26, true) + view.getUint16(local + 28, true);
    const content = bytes.subarray(start, start + size);
    if (method !== 0 && method !== 8) {
      throw new Error(`The .zip archive packs ${name} in a way that is not supported.`);
    }
    files[name.replace(/^(\.?\/)+/, "")] = method ? await inflate(content, "deflate-raw") : content.slice();
  }
  return files;
}

/** An archive without compression. */
export function zip(files: Files, now = new Date()): Uint8Array {
  const time = (now.getHours() << 11) | (now.getMinutes() << 5) | (now.getSeconds() >> 1);
  const date = ((now.getFullYear() - 1980) << 9) | ((now.getMonth() + 1) << 5) | now.getDate();
  const parts: Uint8Array[] = [];
  const central: Uint8Array[] = [];
  let offset = 0;
  const entries = Object.entries(files);
  for (const [path, content] of entries) {
    const name = new TextEncoder().encode(path);
    const checksum = crc32(content);
    const fields = (view: DataView, at: number) => {
      view.setUint16(at, 20, true);
      view.setUint16(at + 2, UTF8, true);
      view.setUint16(at + 6, time, true);
      view.setUint16(at + 8, date, true);
      view.setUint32(at + 10, checksum, true);
      view.setUint32(at + 14, content.length, true);
      view.setUint32(at + 18, content.length, true);
      view.setUint16(at + 22, name.length, true);
    };
    const local = new DataView(new ArrayBuffer(30));
    local.setUint32(0, LOCAL, true);
    fields(local, 4);
    parts.push(new Uint8Array(local.buffer), name, content);
    const listed = new DataView(new ArrayBuffer(46));
    listed.setUint32(0, CENTRAL, true);
    listed.setUint16(4, 20, true);
    fields(listed, 6);
    listed.setUint32(42, offset, true);
    central.push(new Uint8Array(listed.buffer), name);
    offset += 30 + name.length + content.length;
  }
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, END, true);
  end.setUint16(8, entries.length, true);
  end.setUint16(10, entries.length, true);
  end.setUint32(12, central.reduce((sum, part) => sum + part.length, 0), true);
  end.setUint32(16, offset, true);
  return concatenate([...parts, ...central, new Uint8Array(end.buffer)]);
}

function concatenate(parts: Uint8Array[]) {
  const whole = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of parts) {
    whole.set(part, at);
    at += part.length;
  }
  return whole;
}

const CRC = Uint32Array.from({ length: 256 }, (_, value) => {
  for (let bit = 0; bit < 8; bit += 1) {
    value = value & 1 ? (value >>> 1) ^ 0xedb88320 : value >>> 1;
  }
  return value;
});

function crc32(bytes: Uint8Array) {
  let sum = 0xffffffff;
  for (const byte of bytes) {
    sum = CRC[(sum ^ byte) & 255] ^ (sum >>> 8);
  }
  return (sum ^ 0xffffffff) >>> 0;
}
