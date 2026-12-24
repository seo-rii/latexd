/** Compressed pictures that the engine keeps for later runs, up to a number of bytes. */
export class ImageStore {
  private readonly limit: number;
  /** The one that was not used for longest comes first. */
  private readonly files = new Map<string, Uint8Array>();
  private bytes = 0;

  constructor(limit = 128 << 20) {
    this.limit = limit;
  }

  size(name: string) {
    return this.files.get(name)?.length ?? null;
  }

  read(name: string) {
    const found = this.files.get(name)!;
    this.files.delete(name);
    this.files.set(name, found);
    return found;
  }

  write(name: string, bytes: Uint8Array) {
    this.remove(name);
    this.files.set(name, bytes);
    this.bytes += bytes.length;
    for (const oldest of this.files.keys()) {
      if (this.bytes <= this.limit) {
        break;
      }
      this.remove(oldest);
    }
  }

  remove(name: string) {
    this.bytes -= this.files.get(name)?.length ?? 0;
    this.files.delete(name);
  }
}
