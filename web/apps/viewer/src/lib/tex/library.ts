/** LaTeX packages and fonts, which are fetched in packs when a document first needs them. */
import { inflateSync } from "fflate";

import type { TexProgram } from "./programs.ts";
import { FONTS, NAMES, type TexLibrary } from "./system.ts";

/** Written by `web/scripts/build-tex.mjs`. */
export type TexIndex = {
  /** Compiled programs by their name, such as `pdftex`. */
  modules: Record<string, { name: string; size: number }>;
  environment: Record<string, string>;
  /** The packs with what a program needs for common documents. They are loaded with it. */
  cores: Record<TexProgram | "biber" | "gs", number[]>;
  /** Each holds files one after another, compressed with deflate to `size` bytes. */
  packs: { name: string; size: number; directories: [string, (string | number)[]][] }[];
};

const FONT_MAP = "/texmf-var/fonts/map/pdftex.map";

export class PackedLibrary implements TexLibrary {
  private readonly fetchPack: (name: string) => Uint8Array;
  private readonly names: string[];
  /** How large the packs are when they are not compressed. */
  private readonly sizes: number[] = [];
  /** Where packages and classes are, by their file name. */
  private readonly sources = new Map<string, string>();
  private readonly files = new Map<string, { pack: number; offset: number; size: number }>();
  private readonly directories = new Set<string>();
  /** The directories with files of a name, one per line. */
  private readonly places = new Map<string, string>();
  /** Lines of the font map by both names of a font: all fonts that have the same name for PostScript. */
  private fonts: Map<string, Set<string[]>> | null = null;
  private readonly loaded = new Map<number, Uint8Array>();
  private readonly generated = new Map<string, Uint8Array>();

  /** `fetchPack` has to return what the server has at once, because the engine cannot wait. */
  constructor(index: TexIndex, fetchPack: (name: string) => Uint8Array) {
    this.fetchPack = fetchPack;
    this.names = index.packs.map((pack) => pack.name);
    for (const [pack, { directories }] of index.packs.entries()) {
      let offset = 0;
      for (const [directory, entries] of directories) {
        const place = `${directory}/\n`;
        for (let index = 0; index < entries.length; index += 2) {
          const [name, size] = entries.slice(index, index + 2) as [string, number];
          this.files.set(`${directory}/${name}`, { pack, offset, size });
          const others = this.places.get(name);
          this.places.set(name, others ? others + place : place);
          if (/\.(sty|cls)$/.test(name)) {
            this.sources.set(name, `${directory}/${name}`);
          }
          offset += size;
        }
        this.sizes[pack] = offset;
        for (let parent = directory; parent; parent = parent.slice(0, parent.lastIndexOf("/"))) {
          this.directories.add(parent);
        }
      }
    }
    // kpathsea only asks for names when there is a list of files.
    for (const root of ["/texmf", "/texmf-var"]) {
      this.generated.set(`${root}/ls-R`, new TextEncoder().encode("./web2c:\nls-R\n"));
    }
    this.generated.set(FONT_MAP, new TextEncoder().encode("% The engine asks for single fonts.\n"));
  }

  /**
   * Fetches the packages that these files load, and those that they load in turn. One after another,
   * as the engine asks for them, they would take a round trip to the server each. `fetchPack` inflates.
   */
  async prefetch(files: Record<string, Uint8Array>, fetchPack: (name: string) => Promise<Uint8Array>) {
    const seen = new Set<string>();
    let texts = Object.entries(files).filter(([name]) => /\.(tex|ltx|sty|cls)$/i.test(name)).map(([, bytes]) => bytes);
    while (texts.length) {
      const found = texts.flatMap((bytes) => packagesOf(new TextDecoder("latin1").decode(bytes)))
        .filter((name) => !seen.has(name) && seen.add(name) && !files[name])
        .flatMap((name) => this.sources.get(name) ?? []);
      const packs = new Set(found.map((path) => this.files.get(path)!.pack).filter((pack) => !this.loaded.has(pack)));
      await Promise.all(Array.from(packs, async (pack) => {
        this.loaded.set(pack, await fetchPack(this.names[pack]));
      }));
      texts = found.map((path) => this.read(path));
    }
  }

  has(pack: number) {
    return this.loaded.has(pack);
  }

  /** `bytes` are what `inflate` makes. */
  add(pack: number, bytes: Uint8Array) {
    this.loaded.set(pack, bytes);
  }

  size(path: string) {
    return (this.generated.get(path) ?? this.answer(path))?.length ?? this.files.get(path)?.size ?? null;
  }

  isDirectory(path: string) {
    return this.directories.has(path);
  }

  read(path: string) {
    return this.generated.get(path) ?? this.answer(path) ?? this.unpack(path);
  }

  private unpack(path: string) {
    const { pack, offset, size } = this.files.get(path)!;
    let bytes = this.loaded.get(pack);
    if (!bytes) {
      bytes = inflateSync(this.fetchPack(this.names[pack]), { out: new Uint8Array(this.sizes[pack]) });
      this.loaded.set(pack, bytes);
    }
    return bytes.subarray(offset, offset + size);
  }

  /** What an engine asks for in the folders of `web/tex/names.c`. */
  private answer(path: string) {
    let found: string | undefined;
    if (path.startsWith(`${NAMES}/`)) {
      found = this.places.get(path.slice(NAMES.length + 1));
    } else if (path.startsWith(`${FONTS}/`) && this.files.has(FONT_MAP)) {
      this.fonts ??= fontsIn(new TextDecoder("latin1").decode(this.unpack(FONT_MAP)));
      const lines = this.fonts.get(path.slice(FONTS.length + 1));
      found = lines && Array.from(lines).flat().join("\n").concat("\n");
    }
    return found === undefined ? undefined : new TextEncoder().encode(found);
  }
}

function fontsIn(map: string) {
  const fonts = new Map<string, Set<string[]>>();
  const same = new Map<string, string[]>();
  for (const line of map.split("\n")) {
    const names = /^([^\s%<"]+) +([^\s\d<"][^\s<"]*)?/.exec(line);
    if (!names) {
      continue;
    }
    const [, name, postscript = ` ${name}`] = names;
    const lines = same.get(postscript) ?? [];
    same.set(postscript, lines);
    lines.push(line);
    for (const key of [name, postscript]) {
      fonts.set(key, (fonts.get(key) ?? new Set()).add(lines));
    }
  }
  return fonts;
}

/** The files of a pack while it arrives. */
export async function inflate(pack: ReadableStream<Uint8Array>) {
  const files = pack.pipeThrough(new DecompressionStream("deflate-raw") as unknown as TransformStream<Uint8Array, Uint8Array>);
  return new Uint8Array(await new Response(files as BodyInit).arrayBuffer());
}

function packagesOf(source: string) {
  const text = source.replace(/(^|[^\\])%.*/g, "$1");
  return Array.from(
    text.matchAll(/\\(usepackage|RequirePackage|documentclass|LoadClass)(?:WithOptions)?\s*(?:\[[^\]]*\]\s*)?\{([^{}\\]+)\}/g),
    ([, command, names]) => names.split(",").map((name) => (
      `${name.trim()}.${/class/i.test(command) ? "cls" : "sty"}`
    ))
  ).flat();
}
