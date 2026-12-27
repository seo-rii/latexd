// Collapse a burst into one save, but don't starve continuous typing. Native
// writes must finish in order. A single queued save reads the latest editor
// content when it starts, even when the preceding write is still in flight.
export class EditScheduler {
  private idle?: ReturnType<typeof setTimeout>;
  private deadline?: ReturnType<typeof setTimeout>;
  private due = false;
  private active?: Promise<void>;

  constructor(private readonly save: () => Promise<void>) {}

  get busy() {
    return !!this.active;
  }

  schedule(leading = false) {
    if (this.due) return;
    // A local compile can start on the task after Svelte's input binding
    // updates. Keep the trailing delay for bursts and ordered native writes.
    const delay = leading && !this.active && this.idle === undefined ? 0 : 40;
    clearTimeout(this.idle);
    this.idle = setTimeout(() => void this.flush(), delay);
    this.deadline ??= setTimeout(() => void this.flush(), 200);
  }

  cancel() {
    clearTimeout(this.idle);
    clearTimeout(this.deadline);
    this.idle = undefined;
    this.deadline = undefined;
    this.due = false;
  }

  flush() {
    if (this.active && this.idle === undefined) return this.active;
    this.cancel();
    this.due = true;
    return this.active ??= this.drain();
  }

  private async drain() {
    try {
      while (this.due) {
        this.due = false;
        await this.save();
      }
    } finally {
      this.active = undefined;
    }
  }
}
