/** LaTeX packages and fonts, which are fetched in packs when a document first needs them. */
import type { TexProgram } from "./programs.ts";
import type { TexLibrary } from "./system.ts";

/** Written by `web/scripts/build-tex.mjs`. */
export type TexIndex = {
  /** Compiled programs by their name, such as `pdftex`. */
  modules: Record<string, { name: string; size: number }>;
  environment: Record<string, string>;
  /** The packs with what a program needs for common documents. They are loaded with it. */
  cores: Record<TexProgram | "biber" | "gs", number[]>;
  packs: { name: string; size: number; directories: [string, (string | number)[]][] }[];
};

export class PackedLibrary implements TexLibrary {
  private readonly fetchPack: (name: string) => Uint8Array;
  private readonly names: string[];
  /** Where packages and classes are, by their file name. */
  private readonly sources = new Map<string, string>();
  private readonly files = new Map<string, { pack: number; offset: number; size: number }>();
  private readonly directories = new Set<string>();
  private readonly loaded = new Map<number, Uint8Array>();
  private readonly generated = new Map<string, Uint8Array>();

  /** `fetchPack` has to return at once, because the engine cannot wait. */
  constructor(index: TexIndex, fetchPack: (name: string) => Uint8Array) {
    this.fetchPack = fetchPack;
    this.names = index.packs.map((pack) => pack.name);
    const listings = new Map<string, Map<string, string[]>>();
    for (const [pack, { directories }] of index.packs.entries()) {
      let offset = 0;
      for (const [directory, entries] of directories) {
        const root = /^\/[^/]+/.exec(directory)![0];
        const listing = listings.get(root) ?? new Map<string, string[]>();
        listings.set(root, listing);
        const names = listing.get(directory) ?? [];
        listing.set(directory, names);
        for (let index = 0; index < entries.length; index += 2) {
          const [name, size] = entries.slice(index, index + 2) as [string, number];
          this.files.set(`${directory}/${name}`, { pack, offset, size });
          names.push(name);
          if (/\.(sty|cls)$/.test(name)) {
            this.sources.set(name, `${directory}/${name}`);
          }
          offset += size;
        }
        for (let parent = directory; parent; parent = parent.slice(0, parent.lastIndexOf("/"))) {
          this.directories.add(parent);
        }
      }
    }
    for (const [root, listing] of listings) {
      const lines = ["% ls-R -- filename database for kpathsea; do not change this line."];
      for (const [directory, names] of listing) {
        lines.push(`.${directory.slice(root.length)}:`, ...names, "");
      }
      this.generated.set(`${root}/ls-R`, new TextEncoder().encode(lines.join("\n")));
    }
  }

  /**
   * Fetches the packages that these files load, and those that they load in turn. One after another,
   * as the engine asks for them, they would take a round trip to the server each.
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

  add(pack: number, bytes: Uint8Array) {
    this.loaded.set(pack, bytes);
  }

  size(path: string) {
    return this.files.get(path)?.size ?? this.generated.get(path)?.length ?? null;
  }

  isDirectory(path: string) {
    return this.directories.has(path);
  }

  read(path: string) {
    const generated = this.generated.get(path);
    if (generated) {
      return generated;
    }
    const { pack, offset, size } = this.files.get(path)!;
    let bytes = this.loaded.get(pack);
    if (!bytes) {
      bytes = this.fetchPack(this.names[pack]);
      this.loaded.set(pack, bytes);
    }
    return bytes.subarray(offset, offset + size);
  }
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
