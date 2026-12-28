// Finds TeX files by kind and name, like the search paths of a TeX installation.
// web/scripts/build-tex-files.mjs writes the index and the files.

export const TEX_FILES_VERSION = 1;

export type TexFileIndex = {
  version: number;
  // Identifies the engine that made the LaTeX format.
  format_key: string;
  // Digest of the format.
  format: string;
  dirs: string[];
  // Kind, base name, then pairs of a place in `dirs` and a digest, best first.
  files: Record<string, Record<string, (number | string)[]>>;
  // Digests of the files that nearly every document needs.
  prefetch: string[];
};

const DIGEST = /^[0-9a-f]{32}$/;
// Images are found like TeX input.
const KIND_ALIASES: Record<string, string> = { image: "tex" };
const MAX_NAME_LENGTH = 1024;

export function isTexFileDigest(value: unknown): value is string {
  return typeof value === "string" && DIGEST.test(value);
}

export function parseTexFileIndex(text: string): TexFileIndex {
  let index: Partial<TexFileIndex> | null;
  try {
    index = JSON.parse(text);
  } catch {
    throw new Error("The index of the TeX files is not valid JSON");
  }
  if (index?.version !== TEX_FILES_VERSION) {
    throw new Error("The TeX files were built for another version of the viewer");
  }
  if (typeof index.format_key !== "string" || !isTexFileDigest(index.format)
    || !Array.isArray(index.dirs) || !Array.isArray(index.prefetch)
    || !index.prefetch.every(isTexFileDigest) || !index.files || typeof index.files !== "object") {
    throw new Error("The index of the TeX files is damaged");
  }
  return index as TexFileIndex;
}

/** The path inside of the TeX trees and the digest of a file, or null. */
export function findTexFile(index: TexFileIndex, kind: string, name: string) {
  const parts = name.split("/");
  // A name from a document never becomes part of a URL. This check only keeps the
  // meaning of names clear.
  if (name.length > MAX_NAME_LENGTH || /[\0-\x1f\\]/.test(name)
    || parts.some((part) => !part || part === "." || part === "..")) {
    return null;
  }
  const base = parts.pop()!;
  const inner = parts.length ? `/${parts.join("/")}` : "";
  const key = KIND_ALIASES[kind] ?? kind;
  if (!Object.hasOwn(index.files, key) || !Object.hasOwn(index.files[key], base)) return null;
  const places = index.files[key][base];
  for (let at = 0; at + 1 < places.length; at += 2) {
    const dir = index.dirs[places[at] as number];
    const digest = places[at + 1];
    if (typeof dir !== "string" || !isTexFileDigest(digest)) {
      throw new Error("The index of the TeX files is damaged");
    }
    if (`/${dir}`.endsWith(inner)) return { path: `/texmf/${dir}/${base}`, digest };
  }
  return null;
}

export function texFileUrl(base: string, digest: string) {
  if (!isTexFileDigest(digest)) throw new Error("Not a digest of a TeX file");
  return `${base}/files/${digest}.bin`;
}
