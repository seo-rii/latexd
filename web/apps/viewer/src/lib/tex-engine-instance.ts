// Calls the functions of crates/tex-engine-wasi in one WebAssembly instance.
import { ConsoleStdout, File, OpenFile, WASI } from "@bjorn3/browser_wasi_shim";
import type { EngineReport, EngineSourceMap } from "./tex-engine-protocol.ts";

/** What the engine asks for while it runs. All answers are synchronous. */
export type TexEngineHost = {
  find(kind: string, name: string): { path: string; data: Uint8Array } | null;
  shouldPause(): boolean;
};

/** The instance has stopped and can not be used any more. */
export class TexEngineCrash extends Error {}

/** An error of the host that ends the run of the engine. */
export class TexFileError extends Error {}

type Exports = {
  memory: WebAssembly.Memory;
  allocate(length: number): number;
  answer_start(): number;
  answer_length(): number;
};

type FunctionName = "format_key" | "open_document" | "set_file" | "remove_file"
  | "build_document" | "page_files" | "source_map" | "document_file" | "transcript";

const encoder = new TextEncoder();
const decoder = new TextDecoder();
const MAX_STDERR_LINES = 50;

export class TexEngineInstance {
  private constructor(
    private readonly exports: Exports,
    private readonly stderr: string[]
  ) {}

  static async start(module: WebAssembly.Module, host: TexEngineHost) {
    const stderr: string[] = [];
    const wasi = new WASI([], [], [
      new OpenFile(new File([])),
      ConsoleStdout.lineBuffered(() => {}),
      ConsoleStdout.lineBuffered((line) => {
        if (stderr.length < MAX_STDERR_LINES) stderr.push(line);
      })
    ]);
    let exports: Exports;
    let found = new Uint8Array();
    const text = (start: number, length: number) => decoder.decode(
      new Uint8Array(exports.memory.buffer, start >>> 0, length >>> 0)
    );
    const instance = await WebAssembly.instantiate(module, {
      wasi_snapshot_preview1: wasi.wasiImport,
      tex_files: {
        find_file(kind: number, kindLength: number, name: number, nameLength: number) {
          const file = host.find(text(kind, kindLength), text(name, nameLength));
          if (!file) return -1;
          // One message: the path, a line end and the contents.
          const path = encoder.encode(`${file.path}\n`);
          found = new Uint8Array(path.length + file.data.length);
          found.set(path);
          found.set(file.data, path.length);
          return found.length;
        },
        take_file(target: number) {
          new Uint8Array(exports.memory.buffer).set(found, target >>> 0);
          found = new Uint8Array();
        },
        should_pause: () => host.shouldPause() ? 1 : 0
      }
    });
    exports = instance.exports as unknown as Exports;
    wasi.initialize(instance as WebAssembly.Instance & {
      exports: { memory: WebAssembly.Memory; _initialize?: () => unknown };
    });
    return new TexEngineInstance(exports, stderr);
  }

  private call(name: FunctionName, ...buffers: Uint8Array[]): Uint8Array {
    let failed: number;
    let answer: Uint8Array;
    try {
      const args: number[] = [];
      for (const buffer of buffers) {
        const start = this.exports.allocate(buffer.length) >>> 0;
        new Uint8Array(this.exports.memory.buffer).set(buffer, start);
        args.push(start, buffer.length);
      }
      const run = (this.exports as unknown as Record<FunctionName, (...args: number[]) => number>)[name];
      failed = run(...args);
      const start = this.exports.answer_start() >>> 0;
      answer = new Uint8Array(this.exports.memory.buffer)
        .slice(start, start + (this.exports.answer_length() >>> 0));
    } catch (error) {
      throw new TexEngineCrash(describeCrash(error, this.stderr), { cause: error });
    }
    if (failed) throw new Error(decoder.decode(answer));
    return answer;
  }

  private json<T>(name: FunctionName, ...buffers: Uint8Array[]): T {
    return JSON.parse(decoder.decode(this.call(name, ...buffers))) as T;
  }

  formatKey() {
    return decoder.decode(this.call("format_key"));
  }

  /** Starts a document. `format` may be compressed. The project files stay. */
  open(entry: string, epochSeconds: number, format: Uint8Array) {
    const settings = JSON.stringify({ entry, epoch_seconds: epochSeconds });
    this.call("open_document", encoder.encode(settings), format);
  }

  setFile(name: string, data: Uint8Array) {
    this.call("set_file", encoder.encode(name), data);
  }

  removeFile(name: string) {
    this.call("remove_file", encoder.encode(name));
  }

  build() {
    return this.json<EngineReport>("build_document");
  }

  /** PDF files with one page each. */
  pageFiles(ids: string[]) {
    const answer = this.call("page_files", encoder.encode(JSON.stringify(ids)));
    const lengths = new DataView(answer.buffer, answer.byteOffset);
    let at = 4 * ids.length;
    return ids.map((_, index) => {
      const end = at + lengths.getUint32(4 * index, true);
      const file = answer.slice(at, end);
      at = end;
      return file;
    });
  }

  sourceMap(id: string) {
    return this.json<EngineSourceMap>("source_map", encoder.encode(id));
  }

  documentFile() {
    return this.call("document_file");
  }

  transcript() {
    return this.call("transcript");
  }
}

function describeCrash(error: unknown, stderr: string[]) {
  if (error instanceof TexFileError) return error.message;
  const { name, message } = error instanceof Error ? error : { name: "", message: String(error) };
  // The stack of the browser, or the one in the linear memory, is used up. Safe Rust
  // has no other access out of bounds.
  if (name === "RangeError" || name === "InternalError" || /out of bounds/i.test(message)) {
    return "The document is nested too deeply for the browser engine";
  }
  const log = stderr.join("\n");
  if (/memory allocation of \d+ bytes failed/.test(log)) {
    return "The document needs more memory than the browser engine can use";
  }
  // `thread '...' panicked at FILE:\nMESSAGE`
  const reason = /panicked at [^\n]*\n([^\n]+)/.exec(log)?.[1] ?? message;
  return `The browser engine has stopped: ${reason}`;
}
