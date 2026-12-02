import assert from "node:assert/strict";
import { test } from "node:test";
import { HOSTILE_STRINGS, HOSTILE_VALUES, LINE_TERMINATORS } from "../../../../../scripts/security/hostile-inputs.mjs";

const { pageTextOf, indexableUrl, HINDSIGHT_LIMITS } = await import("./hindsightText.ts");
const { indexOf, parseQuery, searchIndex, storedPage } = await import("./hindsightIndex.ts");

const HIDDEN = /[\u0000-\u0009\u000b-\u001f\u007f-\u009f\u00ad\u061c\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/;
const LONE = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/;
const BREAKS_BUT_NEWLINE = /[\r\f\v\u0085\u2028\u2029]/;
const NOW = 1_800_000_000_000;

function cleanIndexText(text, where) {
  assert.equal(typeof text, "string", where);
  assert.ok(!HIDDEN.test(text), `${where}: no hidden or control characters`);
  assert.ok(!LONE.test(text), `${where}: no lone surrogates`);
  assert.ok(!BREAKS_BUT_NEWLINE.test(text), `${where}: lines end only with \\n`);
  assert.ok(text.length <= HINDSIGHT_LIMITS.pageChars, `${where}: capped`);
}

test("hostile page names reach the index only as clean, capped lines, and a positive control still lands", () => {
  for (const { id, value } of HOSTILE_VALUES) {
    const read = pageTextOf({ refs: [{ role: "text", name: value }, { role: "text", name: "control line" }] });
    assert.ok("text" in read, id);
    cleanIndexText(read.text, id);
    assert.ok(read.text.endsWith("control line"), `${id}: the control line is kept`);
    for (const line of read.text.split("\n")) assert.ok(line.length <= HINDSIGHT_LIMITS.refChars, `${id}: line capped`);
    assert.deepEqual(pageTextOf(value), { skip: "shape" }, `${id} as the whole snapshot`);
    assert.doesNotThrow(() => pageTextOf({ refs: [{ role: value, name: "x", redacted: value }] }), id);
    assert.doesNotThrow(() => pageTextOf({ refs: value }), id);
  }
});

test("hostile stored records become nothing or a clean page with a web URL", () => {
  const good = { url: "https://ardia-fixture.invalid/", title: "T", text: "body", profileId: "default", visitedAt: NOW };
  assert.ok(storedPage(good), "positive control");
  for (const { id, value } of HOSTILE_VALUES) {
    for (const field of ["url", "title", "text", "profileId", "visitedAt"]) {
      const page = storedPage({ ...good, [field]: value });
      if (!page) continue;
      assert.match(page.url, /^https?:\/\//, `${id} in ${field}`);
      assert.equal(indexableUrl(page.url), page.url, `${id} in ${field}`);
      cleanIndexText(page.text, `${id} in ${field}`);
      assert.ok(!HIDDEN.test(page.title) && !LINE_TERMINATORS.test(page.title) && page.title.length <= HINDSIGHT_LIMITS.titleChars, `${id} in ${field}: title`);
      assert.ok(Number.isFinite(page.visitedAt) && page.visitedAt >= 0, `${id} in ${field}: time`);
    }
    assert.equal(storedPage(value), null, `${id} as the record`);
  }
});

test("hostile queries parse to short clean terms and searching with them never breaks the rows", () => {
  const index = indexOf(HOSTILE_STRINGS.flatMap(({ value }, i) => storedPage({ url: `https://h${i}.invalid/`, title: value, text: `${value} marker`, profileId: "default", visitedAt: NOW - i }) ?? []));
  assert.ok(index.pages.size > 0, "positive control: hostile text still indexes");
  for (const { id, value } of HOSTILE_VALUES) {
    const terms = parseQuery(value);
    for (const term of terms) assert.ok(term.length <= 64 && !HIDDEN.test(term) && !LINE_TERMINATORS.test(term), id);
    for (const hit of searchIndex(index, typeof value === "string" ? value : "marker", { now: NOW, limit: 3 })) {
      assert.ok(!LINE_TERMINATORS.test(hit.snippet) && !HIDDEN.test(hit.snippet) && !LONE.test(hit.snippet), `${id}: snippet`);
      assert.ok(hit.snippet.length <= 130, `${id}: snippet length`);
    }
  }
  assert.ok(searchIndex(index, "marker", { now: NOW, limit: 3 }).length === 3, "positive control: search finds them");
});
