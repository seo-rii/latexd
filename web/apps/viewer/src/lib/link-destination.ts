/** A destination of the complete document that a link of a single page leads to. */
export function linkDestination(url: string, origin: string): string | null {
  let target: URL;
  try {
    target = new URL(url);
  } catch {
    return null;
  }
  if (target.origin !== origin || !target.pathname.endsWith(".pdf") || target.hash.length < 2) {
    return null;
  }
  const destination = target.hash.slice(1);
  try {
    return decodeURIComponent(destination);
  } catch {
    return destination;
  }
}
