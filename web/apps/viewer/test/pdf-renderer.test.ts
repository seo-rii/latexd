import test from "node:test";
import assert from "node:assert/strict";

import { linkDestination } from "../src/lib/link-destination.ts";

test("links into the complete document are followed inside the preview", () => {
  const origin = "http://127.0.0.1:4380";
  assert.equal(linkDestination(`${origin}/artifacts/latest.pdf#cite.knuth84`, origin), "cite.knuth84");
  assert.equal(linkDestination(`${origin}/latexd/artifacts/rev/3/main.pdf#equation.2.1`, origin), "equation.2.1");
  assert.equal(linkDestination(`${origin}/artifacts/latest.pdf#caf%C3%A9`, origin), "café");
  assert.equal(linkDestination(`${origin}/artifacts/latest.pdf#100%`, origin), "100%");
});

test("other links are not taken for destinations", () => {
  const origin = "http://127.0.0.1:4380";
  assert.equal(linkDestination("https://arxiv.org/pdf/2606.09904.pdf#section.2", origin), null);
  assert.equal(linkDestination(`${origin}/artifacts/latest.pdf`, origin), null);
  assert.equal(linkDestination(`${origin}/artifacts/latest.pdf#`, origin), null);
  assert.equal(linkDestination("mailto:someone@example.org", origin), null);
  assert.equal(linkDestination("not a url", origin), null);
});
