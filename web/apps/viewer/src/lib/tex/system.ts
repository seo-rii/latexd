/**
 * The operating system that a TeX engine sees: WASI preview 1 on top of files in memory.
 *
 * Two things differ from a general WASI host. Source files are handed out line by line, so the
 * engine never holds text that it has not used yet. And before the main loop of TeX reads such a
 * line, the whole engine can be stopped, copied and continued later (see `Checkpoint`).
 */

import type { ImageStore } from "./images.ts";

/** Read-only files that are not part of the project, such as LaTeX packages. */
export interface TexLibrary {
  /** The size of a file, or null when there is no such file. */
  size(path: string): number | null;
  read(path: string): Uint8Array;
  isDirectory(path: string): boolean;
  /** Names in a folder, for programs that do not find packages and fonts by `ls-R`. */
  list?(path: string): string[];
}

/** Absolute path to contents. The engine never changes the arrays. */
export type TexInputs = ReadonlyMap<string, Uint8Array>;

type Output = { bytes: Uint8Array; size: number };
/** Some programs only look whether they can open a file, so it is not fetched before they read it. */
type Input = { size: number; bytes: () => Uint8Array };
type Read = { bytes: Uint8Array; until: number; toEnd: boolean };
type Descriptor =
  | { kind: "terminal" }
  | { kind: "folder"; path: string }
  | {
      kind: "file";
      path: string;
      input: Input | null;
      output: Output | null;
      position: number;
      byLine: boolean;
      append: boolean;
    };

/** Everything that decides how the engine goes on, except for input that it has not read. */
export type Checkpoint = {
  memory: Uint8Array[];
  /** The top of the stack for whoever continues. */
  stack: number;
  descriptors: (Descriptor | null)[];
  outputs: Map<string, { file: Output; size: number } | null>;
  /** Folders that the engine created. */
  folders: Set<string>;
  reads: Map<string, Read>;
  missing: Set<string>;
  /** Folders of the project that were searched for names in another case, with what was in them. */
  listed: Map<string, string>;
  terminal: string;
  /** Pages that are finished. */
  pages: number;
  /** The document has not begun, so the files of an earlier run have not been read. */
  preamble?: boolean;
  /** The line that is read next. */
  next: { path: string; position: number };
};

export type LineStart = {
  path: string;
  position: number;
  bytes: Uint8Array;
  /** Nothing is left of the line before. */
  finished: boolean;
  pages: number;
  /** How far the engine has read the files of the project. */
  readonly reads: ReadonlyMap<string, { until: number }>;
  /** Files that it writes. */
  readonly outputs: ReadonlyMap<string, unknown>;
};

export type TexRun = {
  arguments: string[];
  environment: Record<string, string>;
  inputs: TexInputs;
  /** Milliseconds since 1970, constant during a run. */
  now: number;
  images?: ImageStore;
  /** Called before the main loop reads a line of a source file. True asks for a checkpoint. */
  onLine?: (line: LineStart) => boolean;
  /** Called when a program has loaded what every run needs. True asks for a checkpoint. */
  onStart?: () => boolean;
  from?: Checkpoint;
  /** Takes the place of all text that the engine has not read yet. */
  ending?: Uint8Array;
  /**
   * Does what a command would do that the engine starts. Returns the files that the command writes, or
   * null when it fails. Without it, all commands do.
   */
  execute?: (command: string, read: (path: string) => Uint8Array | null, now: number) => Map<string, Uint8Array> | null;
  /** Lets the clock of the engine go on, and not stand still at `now`. */
  timed?: boolean;
};

export type TexRunResult = {
  exitCode: number;
  terminal: string;
  outputs: Map<string, Uint8Array>;
  /** Files of the project that were read. */
  reads: Set<string>;
  pages: number;
};

const ERRNO = {
  success: 0, badf: 8, exist: 20, inval: 28, isdir: 31, noent: 44, nosys: 52, notdir: 54, notempty: 55, spipe: 70
};
const FILETYPE = { character: 2, directory: 3, regular: 4 };
export const SOURCE = /\.(tex|ltx|bbl|aux|toc|lof|lot|out|sty|cls|cfg|def|clo|fd|bbx|cbx|lbx|txt|tikz|pgf|ind|gls)$/i;
/** Files of one run that the next one reads. */
export const CARRIED = /\.(aux|toc|lof|lot|out|nav|snm|vrb|loa|lol|bcf|run\.xml|thm)$/;
const PAGE = 65536;
const EMPTY_PAGE = new Uint8Array(PAGE);
/** The folder that the engine is started in. */
export const PROJECT = "/work";
/** Folders with a file for each name of a package or font, which says where it is, and for each font, which has
    its lines of the font map. `web/tex/names.c` reads them. */
export const NAMES = "/names";
export const FONTS = "/map";
/** The folder of the pictures that are kept between runs. */
export const IMAGES = "/images";

class Exit extends Error {
  readonly code: number;
  constructor(code: number) {
    super(`exit ${code}`);
    this.code = code;
  }
}

/** Takes the engine out of its main loop. It keeps nothing on the stack there that it needs again. */
class Stopped extends Error {}

type EngineExports = {
  memory: WebAssembly.Memory;
  __stack_pointer: WebAssembly.Global;
  totalpages?: WebAssembly.Global;
  total_pages?: WebAssembly.Global;
  _start(): void;
  latexd_continue?(): void;
};

export function runTex(module: WebAssembly.Module, library: TexLibrary, run: TexRun): TexRunResult {
  const steps = startTex(module, library, run);
  for (;;) {
    const { done, value } = steps.next();
    if (done) {
      return value;
    }
  }
}

/** Stops at every checkpoint. The run goes on when the next step is asked for, and ends if it is not. */
export function startTex(module: WebAssembly.Module, library: TexLibrary, run: TexRun) {
  return new System(library, run).start(module);
}

class System {
  private readonly library: TexLibrary;
  private readonly run: TexRun;
  private engine!: EngineExports;
  private descriptors: (Descriptor | null)[];
  private outputs = new Map<string, Output | null>();
  private folders = new Set<string>();
  private reads = new Map<string, Read>();
  private missing = new Set<string>();
  private listed = new Map<string, string>();
  private terminal: string[] = [];
  /** The top of the stack in the main loop. */
  private stack: number | null = null;
  private next: Checkpoint["next"] | null = null;
  private lastMemory: Uint8Array[] | null = null;
  private readonly started = performance.now();

  constructor(library: TexLibrary, run: TexRun) {
    this.library = library;
    this.run = run;
    this.descriptors = [{ kind: "terminal" }, { kind: "terminal" }, { kind: "terminal" }, { kind: "folder", path: "/" }];
  }

  *start(module: WebAssembly.Module): Generator<Checkpoint, TexRunResult, void> {
    const instance = new WebAssembly.Instance(module, {
      wasi_snapshot_preview1: this.imports(),
      latexd: {
        checkpoint: (descriptor: number, finished: number) => this.beforeLine(descriptor, finished !== 0),
        system: (command: number) => this.execute(command)
      }
    });
    this.engine = instance.exports as unknown as EngineExports;
    const { engine, run } = this;
    if (run.from) {
      this.restore(run.from);
    }
    let step = run.from ? engine.latexd_continue! : engine._start;
    let exitCode: number | null = null;
    while (exitCode === null) {
      try {
        step();
        exitCode = 0;
      } catch (error) {
        if (error instanceof Stopped) {
          yield this.save();
          step = engine.latexd_continue!;
          engine.__stack_pointer.value = this.stack!;
        } else if (error instanceof Exit) {
          exitCode = error.code;
        } else {
          throw error;
        }
      }
    }
    const outputs = new Map<string, Uint8Array>();
    for (const [path, output] of this.outputs) {
      if (output) {
        outputs.set(path, output.bytes.slice(0, output.size));
      }
    }
    return { exitCode, terminal: this.terminal.join(""), outputs, reads: new Set(this.reads.keys()), pages: this.pages() };
  }

  private beforeLine(descriptor: number, finished: boolean) {
    const { run } = this;
    if (descriptor < 0) {
      if (run.onStart?.()) {
        this.stop({ path: "", position: 0 });
      }
      return;
    }
    const file = this.file(descriptor);
    if (!file?.byLine || !file.input || !run.onLine) {
      return;
    }
    const { path, position, input } = file;
    if (run.onLine({ path, position, bytes: input.bytes(), finished, pages: this.pages(), reads: this.reads, outputs: this.outputs })) {
      this.stop({ path, position });
    }
  }

  /** Returns the exit code of a command. */
  private execute(address: number) {
    const { run } = this;
    const memory = new Uint8Array(this.engine.memory.buffer);
    const command = new TextDecoder().decode(memory.slice(address, memory.indexOf(0, address)));
    const written = run.execute?.(command, (name) => {
      const path = resolve(name);
      const size = this.find(path);
      const bytes = size === null ? null : this.outputs.get(path)?.bytes.slice(0, size) ?? this.contents(path);
      if (bytes && !this.outputs.has(path) && run.inputs.has(path)) {
        this.reads.set(path, { bytes, until: bytes.length, toEnd: true });
      }
      return bytes;
    }, run.now);
    for (const [name, bytes] of written ?? []) {
      this.outputs.set(resolve(name), { bytes, size: bytes.length });
    }
    return written ? 0 : 1;
  }

  private stop(next: Checkpoint["next"]) {
    this.next = next;
    this.stack ??= this.engine.__stack_pointer.value as number;
    throw new Stopped();
  }

  private save(): Checkpoint {
    const { buffer } = this.engine.memory;
    // Most of the memory is the same as before, so checkpoints share it. Each page is an array of its
    // own, which goes away with the last checkpoint that needs it.
    const memory = Array.from({ length: buffer.byteLength / PAGE }, (_, page) => {
      const current = new Uint8Array(buffer, page * PAGE, PAGE);
      const previous = this.lastMemory?.[page] ?? EMPTY_PAGE;
      return samePage(previous, current) ? previous : current.slice();
    });
    this.lastMemory = memory;
    return {
      memory,
      stack: this.stack!,
      descriptors: this.descriptors.map((descriptor) => descriptor && { ...descriptor }),
      outputs: new Map(Array.from(this.outputs, ([path, file]) => [path, file && { file, size: file.size }])),
      folders: new Set(this.folders),
      reads: new Map(Array.from(this.reads, ([path, read]) => [path, { ...read }])),
      missing: new Set(this.missing),
      listed: new Map(this.listed),
      terminal: this.terminal.join(""),
      pages: this.pages(),
      next: this.next!
    };
  }

  private pages() {
    const { totalpages, total_pages } = this.engine;
    const address = (totalpages ?? total_pages)?.value as number | undefined;
    return address === undefined ? 0 : this.view().getInt32(address, true);
  }

  private restore(from: Checkpoint) {
    const { memory } = this.engine;
    const pages = memory.buffer.byteLength / PAGE;
    if (from.memory.length > pages) {
      memory.grow(from.memory.length - pages);
    }
    const target = new Uint8Array(memory.buffer);
    from.memory.forEach((page, index) => target.set(page, index * PAGE));
    this.lastMemory = from.memory;
    this.stack = from.stack;
    this.engine.__stack_pointer.value = from.stack;
    // What is written from here on differs from what an earlier run wrote to the same file.
    const files = new Map<Output, Output>();
    this.outputs = new Map(Array.from(from.outputs, ([path, saved]) => {
      if (!saved) {
        return [path, null];
      }
      const file = { bytes: saved.file.bytes.slice(0, saved.size), size: saved.size };
      files.set(saved.file, file);
      return [path, file];
    }));
    this.folders = new Set(from.folders);
    this.reads = new Map(Array.from(from.reads, ([path, read]) => {
      const bytes = this.run.inputs.get(path) ?? read.bytes;
      return [path, { ...read, bytes }];
    }));
    this.missing = new Set(from.missing);
    this.listed = new Map(from.listed);
    this.terminal = [from.terminal];
    this.descriptors = from.descriptors.map((descriptor) => {
      if (descriptor?.kind !== "file") {
        return descriptor;
      }
      const changed = this.run.inputs.get(descriptor.path);
      const input = descriptor.input && (changed ? inputOf(changed) : descriptor.input);
      return {
        ...descriptor,
        input: input && descriptor.byLine && this.run.ending
          ? inputOf(joined(input.bytes().subarray(0, descriptor.position), this.run.ending))
          : input,
        output: descriptor.output && (files.get(descriptor.output) ?? descriptor.output)
      };
    });
  }

  private view() {
    return new DataView(this.engine.memory.buffer);
  }

  private bytes(start: number, length: number) {
    return new Uint8Array(this.engine.memory.buffer, start, length);
  }

  private path(start: number, length: number) {
    // The C library passes paths relative to the only folder that it was given, which is the root.
    return resolve(`/${new TextDecoder().decode(this.bytes(start, length))}`);
  }

  /** The size of a file, or null. A project file that is missing is remembered. */
  private find(path: string): number | null {
    const output = this.outputs.get(path);
    if (output !== undefined) {
      return output && output.size;
    }
    const input = this.run.inputs.get(path);
    if (input) {
      return input.length;
    }
    const image = imageName(path);
    if (image) {
      return this.run.images?.size(image) ?? null;
    }
    const size = this.library.size(path);
    if (size === null) {
      this.missing.add(path);
    }
    return size;
  }

  private isDirectory(path: string) {
    if (path === "/" || path === PROJECT || this.folders.has(path) || this.library.isDirectory(path)) {
      return true;
    }
    for (const files of [this.run.inputs, this.outputs]) {
      for (const name of files.keys()) {
        if (name.startsWith(`${path}/`)) {
          return true;
        }
      }
    }
    return false;
  }

  /** Names of the project files in a folder. Packages are found in `ls-R` instead. */
  private namesIn(folder: string) {
    if (folder !== PROJECT && !folder.startsWith(`${PROJECT}/`) && this.library.isDirectory(folder)) {
      return this.library.list?.(folder) ?? [];
    }
    this.listed.set(folder, listing(this.run.inputs, folder));
    const names = new Set([...this.run.inputs.keys(), ...this.outputs.keys()].filter((path) => (
      path.startsWith(folder === "/" ? folder : `${folder}/`) && !path.includes("/", folder.length + 1)
      && this.outputs.get(path) !== null
    )));
    return Array.from(names, (path) => path.slice(path.lastIndexOf("/") + 1)).sort();
  }

  private file(descriptor: number) {
    const found = this.descriptors[descriptor];
    return found?.kind === "file" ? found : null;
  }

  /** Fonts have no date, because LuaTeX keeps what it knows of them until they change. */
  private writeStat(address: number, type: number, size: number, path = "") {
    const view = this.view();
    this.bytes(address, 64).fill(0);
    view.setBigUint64(address, 1n, true);
    view.setUint8(address + 16, type);
    view.setBigUint64(address + 24, 1n, true);
    view.setBigUint64(address + 32, BigInt(size), true);
    const time = /\.(otf|ttf|ttc)$/i.test(path) ? 0n : BigInt(Math.floor(this.run.now / 1000)) * 1_000_000_000n;
    for (const field of [40, 48, 56]) {
      view.setBigUint64(address + field, time, true);
    }
  }

  private writeStrings(strings: string[], pointers: number, buffer: number) {
    const view = this.view();
    for (const [index, text] of strings.entries()) {
      const bytes = new TextEncoder().encode(`${text}\0`);
      view.setUint32(pointers + 4 * index, buffer, true);
      this.bytes(buffer, bytes.length).set(bytes);
      buffer += bytes.length;
    }
    return ERRNO.success;
  }

  private writeStringSizes(strings: string[], count: number, size: number) {
    this.view().setUint32(count, strings.length, true);
    this.view().setUint32(size, strings.reduce((sum, text) => sum + new TextEncoder().encode(text).length + 1, 0), true);
    return ERRNO.success;
  }

  private readInto(descriptor: Descriptor & { kind: "file" }, vectors: number, count: number) {
    const source = descriptor.output
      ? descriptor.output.bytes.subarray(0, descriptor.output.size)
      : descriptor.input!.bytes();
    let limit = source.length;
    if (descriptor.byLine) {
      const end = source.indexOf(10, descriptor.position);
      limit = end < 0 ? source.length : end + 1;
    }
    const view = this.view();
    const start = descriptor.position;
    for (let index = 0; index < count && descriptor.position < limit; index += 1) {
      const address = view.getUint32(vectors + 8 * index, true);
      const length = Math.min(view.getUint32(vectors + 8 * index + 4, true), limit - descriptor.position);
      this.bytes(address, length).set(source.subarray(descriptor.position, descriptor.position + length));
      descriptor.position += length;
    }
    if (!descriptor.output && this.run.inputs.has(descriptor.path)) {
      const read = this.reads.get(descriptor.path) ?? { bytes: source, until: 0, toEnd: false };
      read.until = Math.max(read.until, descriptor.position);
      read.toEnd ||= descriptor.position === start;
      this.reads.set(descriptor.path, read);
    }
    return descriptor.position - start;
  }

  private write(output: Output, position: number, bytes: Uint8Array) {
    const end = position + bytes.length;
    if (end > output.bytes.length) {
      const grown = new Uint8Array(Math.max(end, output.bytes.length * 2, 16384));
      grown.set(output.bytes.subarray(0, output.size));
      output.bytes = grown;
    }
    output.bytes.set(bytes, position);
    output.size = Math.max(output.size, end);
  }

  private imports(): WebAssembly.ModuleImports {
    const { run } = this;
    const environment = Object.entries(run.environment).map(([name, value]) => `${name}=${value}`);
    const system = {
      args_get: (pointers: number, buffer: number) => this.writeStrings(run.arguments, pointers, buffer),
      args_sizes_get: (count: number, size: number) => this.writeStringSizes(run.arguments, count, size),
      environ_get: (pointers: number, buffer: number) => this.writeStrings(environment, pointers, buffer),
      environ_sizes_get: (count: number, size: number) => this.writeStringSizes(environment, count, size),
      clock_time_get: (_clock: number, _precision: bigint, result: number) => {
        const passed = run.timed ? performance.now() - this.started : 0;
        this.view().setBigUint64(result, BigInt(Math.floor((run.now + passed) * 1000)) * 1000n, true);
        return ERRNO.success;
      },
      fd_prestat_get: (descriptor: number, result: number) => {
        if (this.descriptors[descriptor]?.kind !== "folder") {
          return ERRNO.badf;
        }
        this.view().setUint32(result, 0, true);
        this.view().setUint32(result + 4, 1, true);
        return ERRNO.success;
      },
      fd_prestat_dir_name: (_descriptor: number, address: number) => {
        this.bytes(address, 1)[0] = 47;
        return ERRNO.success;
      },
      fd_fdstat_get: (descriptor: number, result: number) => {
        const found = this.descriptors[descriptor];
        if (!found) {
          return ERRNO.badf;
        }
        this.bytes(result, 24).fill(0);
        this.view().setUint8(result, {
          terminal: FILETYPE.character, folder: FILETYPE.directory, file: FILETYPE.regular
        }[found.kind]);
        this.view().setBigUint64(result + 8, 0x1fffffffn, true);
        this.view().setBigUint64(result + 16, 0x1fffffffn, true);
        return ERRNO.success;
      },
      fd_fdstat_set_flags: () => ERRNO.success,
      fd_close: (descriptor: number) => {
        if (!this.descriptors[descriptor]) {
          return ERRNO.badf;
        }
        this.descriptors[descriptor] = null;
        return ERRNO.success;
      },
      fd_renumber: (from: number, to: number) => {
        if (!this.descriptors[from]) {
          return ERRNO.badf;
        }
        this.descriptors[to] = this.descriptors[from];
        this.descriptors[from] = null;
        return ERRNO.success;
      },
      fd_sync: () => ERRNO.success,
      fd_seek: (descriptor: number, offset: bigint, whence: number, result: number) => {
        const file = this.file(descriptor);
        if (!file) {
          return ERRNO.spipe;
        }
        const { size } = file.output ?? file.input!;
        const position = Number(offset) + [0, file.position, size][whence];
        if (position < 0) {
          return ERRNO.inval;
        }
        file.position = position;
        this.view().setBigUint64(result, BigInt(position), true);
        return ERRNO.success;
      },
      fd_tell: (descriptor: number, result: number) => {
        const file = this.file(descriptor);
        if (!file) {
          return ERRNO.spipe;
        }
        this.view().setBigUint64(result, BigInt(file.position), true);
        return ERRNO.success;
      },
      fd_read: (descriptor: number, vectors: number, count: number, result: number) => {
        const file = this.file(descriptor);
        if (!this.descriptors[descriptor]) {
          return ERRNO.badf;
        }
        // Nobody answers questions of the engine.
        this.view().setUint32(result, file ? this.readInto(file, vectors, count) : 0, true);
        return ERRNO.success;
      },
      fd_write: (descriptor: number, vectors: number, count: number, result: number) => {
        const found = this.descriptors[descriptor];
        if (!found || (found.kind === "file" && !found.output)) {
          return ERRNO.badf;
        }
        const view = this.view();
        let written = 0;
        for (let index = 0; index < count; index += 1) {
          const bytes = this.bytes(
            view.getUint32(vectors + 8 * index, true), view.getUint32(vectors + 8 * index + 4, true)
          );
          written += bytes.length;
          if (found.kind === "file") {
            const position = found.append ? found.output!.size : found.position;
            this.write(found.output!, position, bytes);
            found.position = position + bytes.length;
          } else {
            this.terminal.push(latin1(bytes));
          }
        }
        view.setUint32(result, written, true);
        return ERRNO.success;
      },
      fd_pread: (descriptor: number, vectors: number, count: number, offset: bigint, result: number) => (
        this.at(descriptor, offset, () => system.fd_read(descriptor, vectors, count, result))
      ),
      fd_pwrite: (descriptor: number, vectors: number, count: number, offset: bigint, result: number) => (
        this.at(descriptor, offset, () => system.fd_write(descriptor, vectors, count, result))
      ),
      // The engine lists a folder when a name in it may be written in another case.
      fd_readdir: (descriptor: number, buffer: number, length: number, cookie: bigint, result: number) => {
        const folder = this.descriptors[descriptor];
        if (folder?.kind !== "folder") {
          return ERRNO.badf;
        }
        const names = this.namesIn(folder.path);
        const target = this.bytes(buffer, length);
        let used = 0;
        for (let index = Number(cookie); index < names.length && used < length; index += 1) {
          const name = new TextEncoder().encode(names[index]);
          const entry = new Uint8Array(24 + name.length);
          const view = new DataView(entry.buffer);
          view.setBigUint64(0, BigInt(index + 1), true);
          view.setBigUint64(8, 1n, true);
          view.setUint32(16, name.length, true);
          view.setUint8(20, FILETYPE.regular);
          entry.set(name, 24);
          target.set(entry.subarray(0, length - used), used);
          used += Math.min(entry.length, length - used);
        }
        this.view().setUint32(result, used, true);
        return ERRNO.success;
      },
      fd_filestat_get: (descriptor: number, result: number) => {
        const found = this.descriptors[descriptor];
        if (!found) {
          return ERRNO.badf;
        }
        const size = found.kind === "file" ? (found.output ?? found.input!).size : 0;
        this.writeStat(result, {
          terminal: FILETYPE.character, folder: FILETYPE.directory, file: FILETYPE.regular
        }[found.kind], size, found.kind === "file" ? found.path : "");
        return ERRNO.success;
      },
      fd_filestat_set_size: (descriptor: number, size: bigint) => {
        const output = this.file(descriptor)?.output;
        if (!output) {
          return ERRNO.badf;
        }
        if (Number(size) > output.size) {
          this.write(output, output.size, new Uint8Array(Number(size) - output.size));
        }
        output.size = Number(size);
        return ERRNO.success;
      },
      path_filestat_get: (_directory: number, _flags: number, start: number, length: number, result: number) => {
        const path = this.path(start, length);
        const size = this.find(path);
        if (size !== null) {
          this.writeStat(result, FILETYPE.regular, size, path);
          return ERRNO.success;
        }
        if (this.isDirectory(path)) {
          this.writeStat(result, FILETYPE.directory, 0);
          return ERRNO.success;
        }
        return ERRNO.noent;
      },
      path_open: (
        _directory: number, _lookup: number, start: number, length: number, flags: number,
        rights: bigint, _inheriting: bigint, descriptorFlags: number, result: number
      ) => {
        const path = this.path(start, length);
        const [create, directory, exclusive, truncate] = [1, 2, 4, 8].map((flag) => (flags & flag) !== 0);
        const writing = (rights & 64n) !== 0n;
        const [, original] = /^\/dev\/fd\/(\d+)$/.exec(path) ?? [];
        if (original) {
          const found = this.descriptors[Number(original)];
          return found ? this.open(found, result) : ERRNO.badf;
        }
        if (path === "/dev/null") {
          // TeX looks for it before it asks for a font.
          const output = { bytes: new Uint8Array(), size: 0 };
          return this.open({ kind: "file", path, input: null, output, position: 0, byLine: false, append: false }, result);
        }
        const size = this.find(path);
        if (size === null && this.isDirectory(path)) {
          if (writing) {
            return ERRNO.isdir;
          }
          return this.open({ kind: "folder", path }, result);
        }
        if (directory) {
          return size === null ? ERRNO.noent : ERRNO.notdir;
        }
        if (size === null && !create) {
          return ERRNO.noent;
        }
        if (size !== null && exclusive) {
          return ERRNO.exist;
        }
        let output = this.outputs.get(path) ?? null;
        let input: Input | null = null;
        if (writing && (truncate || !output)) {
          const old = truncate || size === null ? new Uint8Array() : this.contents(path).slice();
          output = { bytes: old, size: old.length };
          this.outputs.set(path, output);
        } else if (!output) {
          input = run.inputs.has(path) || imageName(path)
            ? inputOf(this.contents(path)) : packedInput(this.library, path, size!);
        }
        return this.open({
          kind: "file",
          path,
          input,
          output,
          position: 0,
          byLine: input !== null && run.inputs.has(path) && SOURCE.test(path),
          append: (descriptorFlags & 1) !== 0
        }, result);
      },
      path_readlink: (_directory: number, start: number, length: number) => (
        this.find(this.path(start, length)) === null ? ERRNO.noent : ERRNO.inval
      ),
      path_create_directory: (_directory: number, start: number, length: number) => {
        const path = this.path(start, length);
        if (this.isDirectory(path) || this.find(path) !== null) {
          return ERRNO.exist;
        }
        this.folders.add(path);
        return ERRNO.success;
      },
      path_filestat_set_times: () => ERRNO.success,
      path_link: () => ERRNO.nosys,
      path_symlink: () => ERRNO.nosys,
      poll_oneoff: () => ERRNO.nosys,
      path_remove_directory: (_directory: number, start: number, length: number) => {
        const path = this.path(start, length);
        if (this.folders.has(path) && this.namesIn(path).length) {
          return ERRNO.notempty;
        }
        return this.folders.delete(path) ? ERRNO.success : ERRNO.noent;
      },
      path_rename: (_from: number, start: number, length: number, _to: number, newStart: number, newLength: number) => {
        const from = this.path(start, length);
        if (this.find(from) === null) {
          return ERRNO.noent;
        }
        const old = this.outputs.get(from);
        const bytes = old ? old.bytes.slice(0, old.size) : this.contents(from).slice();
        const to = this.path(newStart, newLength);
        const image = imageName(to);
        if (image) {
          run.images?.write(image, bytes);
          this.outputs.delete(from);
          return ERRNO.success;
        }
        this.outputs.set(to, { bytes, size: bytes.length });
        this.outputs.set(from, null);
        return ERRNO.success;
      },
      path_unlink_file: (_directory: number, start: number, length: number) => {
        const path = this.path(start, length);
        if (this.find(path) === null) {
          return ERRNO.noent;
        }
        const image = imageName(path);
        if (image) {
          run.images?.remove(image);
          this.outputs.delete(path);
          return ERRNO.success;
        }
        this.outputs.set(path, null);
        return ERRNO.success;
      },
      proc_exit: (code: number) => {
        throw new Exit(code);
      }
    };
    return system;
  }

  private contents(path: string) {
    const image = imageName(path);
    return this.run.inputs.get(path) ?? (image ? this.run.images!.read(image) : this.library.read(path));
  }

  /** Reads or writes in another place of a file. */
  private at(descriptor: number, offset: bigint, act: () => number) {
    const file = this.file(descriptor);
    if (!file) {
      return ERRNO.spipe;
    }
    const { position } = file;
    file.position = Number(offset);
    const status = act();
    file.position = position;
    return status;
  }

  private open(descriptor: Descriptor, result: number) {
    let free = this.descriptors.indexOf(null, 3);
    if (free < 0) {
      free = this.descriptors.length;
    }
    this.descriptors[free] = descriptor;
    this.view().setUint32(result, free, true);
    return ERRNO.success;
  }
}

function inputOf(bytes: Uint8Array): Input {
  return { size: bytes.length, bytes: () => bytes };
}

function packedInput(library: TexLibrary, path: string, size: number): Input {
  let read: Uint8Array | null = null;
  return { size, bytes: () => (read ??= library.read(path)) };
}

function imageName(path: string) {
  return path.startsWith(`${IMAGES}/`) ? path.slice(IMAGES.length + 1) : null;
}

function joined(start: Uint8Array, end: Uint8Array) {
  const both = new Uint8Array(start.length + end.length);
  both.set(start);
  both.set(end, start.length);
  return both;
}

/** Whether a run on `inputs` would have come to the checkpoint in the same state. */
export function stillValid(checkpoint: Checkpoint, inputs: TexInputs) {
  for (const path of checkpoint.missing) {
    if (inputs.has(path)) {
      return false;
    }
  }
  for (const [folder, names] of checkpoint.listed) {
    if (listing(inputs, folder) !== names) {
      return false;
    }
  }
  for (const [path, read] of checkpoint.reads) {
    const now = inputs.get(path);
    if (now === read.bytes) {
      continue;
    }
    if (!now || now.length < read.until || (read.toEnd && now.length !== read.until)
      || !sameBytes(now, read.bytes, read.until)) {
      return false;
    }
  }
  return true;
}

/** What a search in another case can find. Files of the previous run do not count, or every second run would start again. */
function listing(inputs: TexInputs, folder: string) {
  const start = folder === "/" ? folder : `${folder}/`;
  return Array.from(inputs.keys()).filter((path) => (
    path.startsWith(start) && !path.includes("/", start.length) && !CARRIED.test(path)
  )).sort().join("\n");
}

/** The absolute form of a path that is relative to the folder of the engine. */
export function resolve(path: string) {
  const parts: string[] = [];
  for (const part of (path.startsWith("/") ? path : `${PROJECT}/${path}`).split("/")) {
    if (part === "..") {
      parts.pop();
    } else if (part && part !== ".") {
      parts.push(part);
    }
  }
  return `/${parts.join("/")}`;
}

function sameBytes(left: Uint8Array, right: Uint8Array, length: number) {
  for (let index = 0; index < length; index += 1) {
    if (left[index] !== right[index]) {
      return false;
    }
  }
  return true;
}

function samePage(left: Uint8Array, right: Uint8Array) {
  const a = new BigInt64Array(left.buffer, left.byteOffset, PAGE / 8);
  const b = new BigInt64Array(right.buffer, right.byteOffset, PAGE / 8);
  for (let index = 0; index < a.length; index += 1) {
    if (a[index] !== b[index]) {
      return false;
    }
  }
  return true;
}

function latin1(bytes: Uint8Array) {
  let text = "";
  for (let start = 0; start < bytes.length; start += 4096) {
    text += String.fromCharCode(...bytes.subarray(start, start + 4096));
  }
  return text;
}
