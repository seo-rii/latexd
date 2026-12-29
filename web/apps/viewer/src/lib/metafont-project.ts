// Project fonts are resolved synchronously inside a TeX file request. Keep
// derived files out of both the editor and the digest cache of installed files.
import { executeMetafont } from "./metafont.ts";
import { buildMetafont } from "./metafont-font.ts";
import { TexFileError } from "./tex-engine-instance.ts";
import { findTexFile, type TexFileIndex } from "./tex-files.ts";

const maxBytes = 16 << 20;
const maxFonts = 32;

export class MetafontProject {
  private readonly names = new Map<string, string>();
  private readonly built = new Map<string, ReturnType<typeof buildMetafont>>();
  private bytes = 0;

  constructor(private readonly project: ReadonlyMap<string, Uint8Array>) {
    for (const name of project.keys()) {
      if (/\.(mf|tfm|\d+(pk|gf))$/i.test(name)) this.names.set(name.toLowerCase(), name);
    }
  }

  // Called only after exact project and installed file lookups have missed.
  find(index: TexFileIndex, kind: string, name: string) {
    const match = kind === "tfm" ? /^(.+)\.tfm$/i.exec(name)
      : kind === "pk" ? /^(.+)\.(\d+)pk$/i.exec(name) : null;
    if (!match || name.length > 1024 || /[\x00-\x1f\\]/.test(name)
      || name.split("/").some(part => !part || part === "." || part === "..")) return null;
    const base = match[1] + ".mf";
    const path = this.project.has(base) ? base : this.names.get(base.toLowerCase());
    if (!path || this.names.has(name.toLowerCase())) return null;
    if (kind === "pk") {
      // Returning a miss lets the engine convert an existing GF first.
      const gf = name.slice(0, -2) + "gf";
      if (this.names.has(gf.toLowerCase()) || findTexFile(index, "pk", gf)) return null;
    }
    // TeX needs the design metrics before it knows the requested magnification.
    const dpi = kind === "tfm" ? 600 : Number(match[2]);
    const key = `${dpi}/${path}`;
    let files = this.built.get(key);
    if (!files) {
      try {
        const decoder = new TextDecoder("utf-8", { fatal: true });
        const read = (file: string) => {
          const source = this.project.get(file) ?? this.project.get(this.names.get(file.toLowerCase()) ?? "");
          if (!source) return undefined;
          if (source.length > 256 * 1024) throw new Error("font source exceeds 256 KiB");
          return decoder.decode(source);
        };
        files = buildMetafont(executeMetafont(read(path)!, dpi, read), dpi);
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        throw new TexFileError(`Could not generate ${name} from ${path}: ${message}`);
      }
      const size = files.tfm.length + files.pk.length;
      if (this.built.size >= maxFonts || this.bytes + size > maxBytes) {
        this.built.clear();
        this.bytes = 0;
      }
      if (size <= maxBytes) {
        this.built.set(key, files);
        this.bytes += size;
      }
    }
    return { path: name, data: kind === "tfm" ? files.tfm : files.pk };
  }
}
