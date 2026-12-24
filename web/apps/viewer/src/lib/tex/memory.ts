/** The memory of an engine in pages. Checkpoints share the ones that are the same. */

/** The size of a page of WebAssembly. */
const PAGE = 65536;
const EMPTY_PAGE = new Uint8Array(PAGE);

/**
 * Compares a page with the first one. In JavaScript, no way to do that is fast in all browsers: with
 * `BigInt64Array`, Safari takes 20 times as long. This is
 *
 * ```wat
 * (module
 *   (import "latexd" "memory" (memory 0))
 *   (func (export "same") (param $page i32) (result i32) (local $at i32)
 *     (loop $next
 *       (if (i64.ne (i64.const 0) (i64.or
 *           (i64.or
 *             (i64.xor (i64.load (local.get $at)) (i64.load (local.get $page)))
 *             (i64.xor (i64.load offset=8 (local.get $at)) (i64.load offset=8 (local.get $page))))
 *           (i64.or
 *             (i64.xor (i64.load offset=16 (local.get $at)) (i64.load offset=16 (local.get $page)))
 *             (i64.xor (i64.load offset=24 (local.get $at)) (i64.load offset=24 (local.get $page))))))
 *         (then (return (i32.const 0))))
 *       (local.set $page (i32.add (local.get $page) (i32.const 32)))
 *       (br_if $next (i32.lt_u (local.tee $at (i32.add (local.get $at) (i32.const 32))) (i32.const 65536))))
 *     (i32.const 1)))
 * ```
 */
const COMPARE = "AGFzbQEAAAABBgFgAX8BfwISAQZsYXRleGQGbWVtb3J5AgAAAwIBAAcIAQRzYW1lAAAKWAFWAQF/A0BCACABKQMAIAApAwCFIAEpAwgg"
  + "ACkDCIWEIAEpAxAgACkDEIUgASkDGCAAKQMYhYSEUgRAQQAPCyAAQSBqIQAgAUEgaiIBQYCABEkNAAtBAQs=";
let compiled: WebAssembly.Module | null = null;

/** Copies the memory. A page that is the same as in `last` is the one of `last`. */
export function pagesOf(memory: WebAssembly.Memory, last: readonly Uint8Array[]): Uint8Array[] {
  compiled ??= new WebAssembly.Module(Uint8Array.from(atob(COMPARE), (character) => character.charCodeAt(0)));
  const instance = new WebAssembly.Instance(compiled, { latexd: { memory } });
  const same = instance.exports.same as (page: number) => number;
  const all = new Uint8Array(memory.buffer);
  const first = all.subarray(0, PAGE);
  // The first page makes place for the one that another page is compared with.
  const kept = first.slice();
  let shown: Uint8Array | null = null;
  const pages = Array.from({ length: all.length / PAGE }, (_, page) => {
    if (page === 0) {
      return kept;
    }
    const previous = last[page] ?? EMPTY_PAGE;
    if (previous !== shown) {
      first.set(previous);
      shown = previous;
    }
    return same(page * PAGE) ? previous : all.slice(page * PAGE, (page + 1) * PAGE);
  });
  first.set(kept);
  return pages;
}

export function restorePages(memory: WebAssembly.Memory, pages: readonly Uint8Array[]) {
  const missing = pages.length - memory.buffer.byteLength / PAGE;
  if (missing > 0) {
    memory.grow(missing);
  }
  const all = new Uint8Array(memory.buffer);
  for (const [index, page] of pages.entries()) {
    all.set(page, index * PAGE);
  }
}
