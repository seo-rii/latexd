/** The files of a document, and the text of those that can be edited. */

const EDITABLE = /\.(tex|ltx|bib|sty|cls|bst|bbl|clo|cfg|def|tikz|txt|md)$/i;
const IGNORED = /(^|\/)(\.|__MACOSX\/|node_modules\/)/;

export type Project = {
  files: Record<string, Uint8Array>;
  entry: string;
};

export function isEditable(name: string) {
  return EDITABLE.test(name);
}

export function isIgnored(name: string) {
  return IGNORED.test(name);
}

/** Old papers are often not UTF-8. Their bytes have to survive an edit. */
export function decode(bytes: Uint8Array): { text: string; latin1: boolean } {
  try {
    return { text: new TextDecoder("utf-8", { fatal: true }).decode(bytes), latin1: false };
  } catch {
    let text = "";
    for (let start = 0; start < bytes.length; start += 4096) {
      text += String.fromCharCode(...bytes.subarray(start, start + 4096));
    }
    return { text, latin1: true };
  }
}

export function encode(text: string, latin1: boolean) {
  if (latin1 && Array.from(text).every((character) => character.charCodeAt(0) < 256)) {
    return Uint8Array.from(text, (character) => character.charCodeAt(0));
  }
  return new TextEncoder().encode(text);
}

/** The file that arXiv adds to sources. One that cannot be read says nothing. */
export function manifestOf(files: Record<string, Uint8Array>): Record<string, any> {
  try {
    return JSON.parse(decode(files["00README.json"]).text) ?? {};
  } catch {
    return {};
  }
}

/** The documents that such a file names. */
export function toplevelsOf(files: Record<string, Uint8Array>): unknown[] {
  const { sources, toplevel } = manifestOf(files);
  const named = (Array.isArray(sources) ? sources : [])
    .filter((source) => source?.usage === "toplevel").map((source) => source.filename ?? source.path);
  return [...named, ...(Array.isArray(toplevel) ? toplevel : [])];
}

/** Files that a build can start with, the most likely one first. */
export function entriesOf(files: Record<string, Uint8Array>) {
  const found = Object.keys(files).filter((name) => {
    if (!/\.(tex|ltx)$/i.test(name)) {
      return false;
    }
    const { text } = decode(files[name]);
    return /^[^%\n]*\\document(class|style)\b/m.test(text) && text.includes("\\begin{document}");
  });
  const rank = (name: string) => {
    const base = name.slice(name.lastIndexOf("/") + 1).replace(/\.[^.]*$/, "").toLowerCase();
    const usual = ["main", "ms", "paper", "manuscript", "article"].indexOf(base);
    return usual < 0 ? 9 : usual;
  };
  const named = toplevelsOf(files);
  const place = (name: string) => (named.includes(name) ? named.indexOf(name) : named.length);
  return found.sort((left, right) => (
    place(left) - place(right)
    || left.split("/").length - right.split("/").length
    || rank(left) - rank(right)
    || files[right].length - files[left].length
    || left.localeCompare(right)
  ));
}
