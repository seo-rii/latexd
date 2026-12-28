// Which compiler the browser-only viewer uses. The engine is an experiment, so only
// an explicit choice selects it.
export type BrowserCompilerChoice = "wasi" | "engine";

const PARAMETER = "compiler";
const STORAGE_KEY = "latexd-browser-compiler";

// Even the access to the storage of the browser can fail.
type Store = () => Pick<Storage, "getItem" | "setItem" | "removeItem">;
const browserStore: Store = () => window.localStorage;

function parse(value: string | null): BrowserCompilerChoice | null {
  return value === "engine" || value === "wasi" ? value : null;
}

/** `?compiler=engine` or `?compiler=wasi` wins over the remembered choice. */
export function initialCompilerChoice(url: URL, store = browserStore): BrowserCompilerChoice {
  const fromUrl = parse(url.searchParams.get(PARAMETER));
  if (fromUrl) {
    rememberCompilerChoice(fromUrl, store);
    return fromUrl;
  }
  try {
    return parse(store().getItem(STORAGE_KEY)) ?? "wasi";
  } catch {
    return "wasi";
  }
}

export function rememberCompilerChoice(choice: BrowserCompilerChoice, store = browserStore) {
  try {
    if (choice === "wasi") store().removeItem(STORAGE_KEY);
    else store().setItem(STORAGE_KEY, choice);
  } catch {
    // The choice then holds for this page only.
  }
}

/** The address without a parameter that would undo a later choice. */
export function withoutCompilerChoice(url: URL) {
  const plain = new URL(url);
  plain.searchParams.delete(PARAMETER);
  return plain;
}
