/** Draws fonts that only Metafont knows, when a TeX program starts `mktexpk` or `mktextfm` for that. */
import { wordsOf } from "./figures.ts";
import { PROJECT, runTex, type TexLibrary } from "./system.ts";

type Font = { path: string; bytes: Uint8Array };

/** The printers that TeX Live takes for these numbers of dots per inch. */
const PRINTERS: Record<string, string> = { 300: "cx", 600: "ljfour", 1200: "ultre", 8000: "dpdfezzz" };
/** Errors in the shape of a letter that TeX Live accepts as well. */
const HARMLESS = /^! (Strange path|bad pos\.|angle\(0,0\) is taken as zero\.)/;
const FONTS = "/texmf-var/fonts";

export class Fonts {
  private readonly module: (name: string) => WebAssembly.Module;
  private readonly library: TexLibrary;
  private readonly environment: Record<string, string>;
  private readonly known = new Map<string, Font | null>();

  constructor(
    { module, library, environment }: {
      module: (name: string) => WebAssembly.Module; library: TexLibrary; environment: Record<string, string>;
    }
  ) {
    this.module = module;
    this.library = library;
    this.environment = environment;
  }

  /** The files that a command writes, or null when it is another one or fails. */
  run(command: string, now: number): Map<string, Uint8Array> | null {
    // Before the command is the name of the file for what it prints, which is where the font is.
    const [, answer, script] = /^\x01([^\x01]*)\x01(mktex(?:pk|tfm) .*)$/.exec(command) ?? [];
    if (!script) {
      return null;
    }
    let font = this.known.get(script);
    if (font === undefined) {
      font = this.make(wordsOf(script), now);
      this.known.set(script, font);
    }
    return font && new Map([[answer, new TextEncoder().encode(`${font.path}\n`)], [font.path, font.bytes]]);
  }

  private make([script, ...words]: string[], now: number): Font | null {
    const name = words.at(-1)!;
    const option = (wanted: string) => words[words.indexOf(wanted) + 1];
    if (!/^[\w+-]+$/.test(name)) {
      return null;
    }
    if (script === "mktextfm") {
      const metrics = this.draw(name, "ljfour", "1", now)?.get(`${PROJECT}/${name}.tfm`);
      return metrics ? { path: `${FONTS}/tfm/${name}.tfm`, bytes: metrics } : null;
    }
    const printer = PRINTERS[option("--bdpi")];
    const file = `${name}.${option("--dpi")}`;
    const drawn = printer && this.draw(name, printer, option("--mag"), now)?.get(`${PROJECT}/${file}gf`);
    if (!drawn) {
      return null;
    }
    const { exitCode, outputs } = this.start("gftopk", [`${file}gf`, `${file}pk`], new Map([[`${PROJECT}/${file}gf`, drawn]]), now);
    const bytes = outputs.get(`${PROJECT}/${file}pk`);
    return exitCode === 0 && bytes?.length ? { path: `${FONTS}/pk/${printer}/${file}pk`, bytes } : null;
  }

  private draw(name: string, printer: string, magnification: string, now: number) {
    const { exitCode, outputs, terminal } = this.start(
      "mf", ["-progname=mf", `\\mode:=${printer}; mag:=${magnification}; nonstopmode; input ${name}`], new Map(), now
    );
    const errors = terminal.match(/^! .*$/gm) ?? [];
    return exitCode === 0 || (errors.length && errors.every((error) => HARMLESS.test(error))) ? outputs : null;
  }

  private start(program: string, words: string[], inputs: Map<string, Uint8Array>, now: number) {
    return runTex(this.module(program), this.library, {
      arguments: [`/bin/${program}`, ...words], environment: this.environment, inputs, now
    });
  }
}
