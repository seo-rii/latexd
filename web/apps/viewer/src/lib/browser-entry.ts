// A directory picker has no build manifest. Use these hints only for the
// initial selection. The VM still interprets the selected project's syntax.
export function initialBrowserEntry(files: Record<string, string>): string | undefined {
  const paths = Object.keys(files).filter((path) => /\.tex$/i.test(path)).sort();
  const completeCandidates: string[] = [];
  let best: string | undefined;
  let bestScore = -1;
  for (const path of paths) {
    const text = files[path];
    const declaration = /^[\t ]*\\document(?:class|style)\s*[\[{]/m.test(text);
    const document = /^[\t ]*\\begin\s*\{\s*document\s*\}/m.test(text);
    // A conventional main.tex can be a wrapper or itself an included chapter.
    if (path === "main.tex" && (declaration || document || /^[\t ]*\\(?:input|include)[\s{]/m.test(text))) {
      return path;
    }
    const location = path === "main.tex" ? 2 : path.includes("/") ? 0 : 1;
    const score = (declaration ? 8 : 0) + (document ? 4 : 0) + location;
    if (score > bestScore) {
      best = path;
      bestScore = score;
      completeCandidates.length = 0;
    }
    if (score === bestScore && declaration && document) {
      completeCandidates.push(path);
    }
  }
  // A compiled bibliography is evidence of a previous build. Use it only
  // to break a tie between complete documents of the same priority.
  if (completeCandidates.length > 1) {
    const bibliographies = new Set(
      Object.keys(files).filter((path) => /\.bbl$/i.test(path)).map((path) => path.slice(0, -4))
    );
    const matches = completeCandidates.filter((path) => bibliographies.has(path.slice(0, -4)));
    if (matches.length === 1) return matches[0];
  }
  return best;
}
