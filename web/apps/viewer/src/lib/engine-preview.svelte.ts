// The state of the preview when the viewer compiles with the TeX engine. The page
// loads this module only when the engine is chosen.
import { tick } from "svelte";
import { reconcileBrowserPages, type BrowserPageSlot } from "./display-list-renderer";
import EnginePage from "./EnginePage.svelte";
import { createTexEngine } from "./tex-engine";
import { engineDiagnosticText, type EngineBuild, type EngineDrawing } from "./tex-engine-protocol";

export { engineSourceSelection } from "./engine-source";
export { EnginePage };

export type EnginePageView = { page_id: string; width_pt: number; height_pt: number };

export class EnginePreview {
  slots = $state.raw<BrowserPageSlot<EnginePageView>[]>([]);
  build = $state.raw<EngineBuild | null>(null);
  revision = $state(0);
  private readonly client = createTexEngine();
  private readonly drawings = new Set<Promise<EngineDrawing>>();

  readonly diagnostics = $derived(
    this.build?.diagnostics.map((item) => `${item.level}: ${engineDiagnosticText(item)}`) ?? []
  );

  compile(files: Record<string, Uint8Array>, entry: string) {
    return this.client.compile(files, entry);
  }

  /** The next build is of another project. */
  startAfresh() {
    this.client.startAfresh();
  }

  show(build: EngineBuild) {
    this.slots = reconcileBrowserPages(this.slots, build.pages.map(
      ({ id, width, height }) => ({ page_id: id, width_pt: width, height_pt: height })
    ));
    this.build = build;
    this.revision += 1;
  }

  /** The text that the running build typesets is not the newest any more. */
  supersede() {
    this.client.supersede();
  }

  readonly draw = (page: string, width: number) => {
    const drawing = this.client.draw(page, width);
    this.drawings.add(drawing);
    const done = () => { this.drawings.delete(drawing); };
    drawing.then(done, done);
    return drawing;
  };

  /** Resolves when the pages near the window show the last build. */
  async drawn() {
    // The pages ask for their drawings in tasks of their own.
    await tick();
    await new Promise((resolve) => setTimeout(resolve, 0));
    await Promise.allSettled(this.drawings);
    await tick();
  }

  readonly sourceMap = (page: string) => this.client.sourceMap(page);

  async download(name: string) {
    const url = URL.createObjectURL(new Blob(
      [await this.client.documentFile() as BlobPart], { type: "application/pdf" }
    ));
    const link = document.createElement("a");
    link.href = url;
    link.download = name;
    link.click();
    // The browser has to read the address first.
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  }

  dispose() {
    this.client.dispose();
  }
}
