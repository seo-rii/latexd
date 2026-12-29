// Exercise exactly the in-browser interpreter and encoders, with no GF or
// prebuilt fonts available. Keep the reference compiler's files separate.
import { readFileSync, writeFileSync } from "node:fs";
import { executeMetafont } from "../src/lib/metafont.ts";
import { buildMetafont } from "../src/lib/metafont-font.ts";

const [source, resolution, prefix] = process.argv.slice(2);
if (process.argv.length !== 5 || !source || !prefix || !/^\d+$/.test(resolution)) {
  throw new Error("usage: node --experimental-strip-types metafont-check.mts SOURCE.mf DPI OUTPUT_PREFIX");
}
const dpi = Number(resolution);
const font = executeMetafont(readFileSync(source, "utf8"), dpi);
const { tfm, pk } = buildMetafont(font, dpi);
writeFileSync(prefix + ".tfm", tfm, { flag: "wx" });
writeFileSync(prefix + "." + dpi + "pk", pk, { flag: "wx" });
