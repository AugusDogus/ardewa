import assert from "node:assert/strict";
import { test } from "node:test";

const { cleanLine, clipChars, HINDSIGHT_LIMITS, indexableUrl, pageTextOf } = await import("./hindsightText.ts");
const { emptyIndex, indexOf, parseQuery, putPage, scorePage, searchIndex, snippetOf, storedPage } = await import("./hindsightIndex.ts");

const DAY = 86_400_000;
const NOW = 1_800_000_000_000;
const page = (n, fields = {}) => ({ key: `https://site${n}.test/`, url: `https://site${n}.test/`, title: `Page ${n}`, text: `body ${n}`, profileId: "default", visitedAt: NOW - n * 1000, ...fields });

test("page text joins the readable names, drops input values and roles, and cleans hidden characters", () => {
  const read = pageTextOf({
    refs: [
      { role: "heading", name: "Ocean  Diary" },
      { role: "text", name: "Giant kelp\u200b forests\u0000 grow" },
      { role: "text", name: "Giant kelp forests grow" },
      { role: "textbox", name: "Search", value: "my secret query" },
      { role: "combobox", name: "Pick one" },
      { role: "link", name: "Read more\u202e" },
      null,
      { role: 3, name: "bad role" },
      { role: "text", name: 42 },
    ],
  });
  assert.deepEqual(read, { text: "Ocean Diary\nGiant kelp forests grow\nRead more" });
});

test("a page with a redacted field (a password) is skipped whole, even past the ref cap", () => {
  assert.deepEqual(pageTextOf({ refs: [{ role: "text", name: "hello" }, { role: "textbox", redacted: true }] }), { skip: "password" });
  const many = Array.from({ length: HINDSIGHT_LIMITS.refs + 5 }, (_, i) => ({ role: "text", name: `line ${i}` }));
  many.push({ role: "textbox", redacted: true });
  assert.deepEqual(pageTextOf({ refs: many }), { skip: "password" });
});

test("page text is capped, never splits a surrogate pair, and refuses wrong shapes", () => {
  const read = pageTextOf({ refs: Array.from({ length: 50 }, () => ({ role: "text", name: `${"x".repeat(999)}😀 ${Math.random()}` })) }, 5000);
  assert.ok("text" in read && read.text.length <= 5000);
  assert.ok(!/[\ud800-\udbff]$/.test(read.text));
  assert.equal(clipChars("ab😀", 3), "ab");
  for (const bad of [null, "text", [], { refs: "x" }, { refs: {} }]) assert.deepEqual(pageTextOf(bad), { skip: "shape" });
  assert.deepEqual(pageTextOf({ refs: [{ role: "textbox", name: "only an input" }] }), { skip: "empty" });
  assert.equal(cleanLine("a".repeat(500), 100).length, 100);
});

test("only http and https pages without credentials or hidden characters are indexable", () => {
  assert.equal(indexableUrl("https://example.com/a?b#c"), "https://example.com/a?b#c");
  assert.equal(indexableUrl("http://localhost:8771/kelp.html"), "http://localhost:8771/kelp.html");
  for (const bad of ["file:///etc/passwd", "chrome://ardia/", "javascript:alert(1)", "data:text/html,x", "https://user:pw@example.com/", "https://exa mple.com/", `https://example.com/${"a".repeat(3000)}`, 7, null]) assert.equal(indexableUrl(bad), null, String(bad).slice(0, 40));
});

test("putting a page over budget evicts the oldest visits first and reports them", () => {
  const index = emptyIndex();
  for (let n = 1; n <= 5; n++) assert.deepEqual(putPage(index, page(n), { pages: 5, totalChars: 1e6 }), []);
  const evicted = putPage(index, page(0, { visitedAt: NOW }), { pages: 5, totalChars: 1e6 });
  assert.deepEqual(evicted, ["https://site5.test/"]);
  assert.equal(index.pages.size, 5);
  const big = putPage(index, page(9, { visitedAt: NOW + 1, text: "z".repeat(60) }), { pages: 10, totalChars: 100 });
  assert.ok(big.length >= 3, "chars over budget evict too");
  assert.ok(index.pages.has("https://site9.test/"), "the page just put is never the one evicted");
  assert.ok(index.chars <= 100);
});

test("the same URL keeps only its latest visit and the char count follows", () => {
  const index = emptyIndex();
  putPage(index, page(1, { text: "old text here" }));
  putPage(index, page(1, { text: "new", visitedAt: NOW + 5 }));
  assert.equal(index.pages.size, 1);
  assert.equal(index.pages.get("https://site1.test/").text, "new");
  assert.equal(index.chars, "new".length + "Page 1".length);
  const rebuilt = indexOf([page(1), page(2), page(3)], { pages: 2, totalChars: 1e6 });
  assert.deepEqual([...rebuilt.pages.keys()].sort(), ["https://site1.test/", "https://site2.test/"]);
});

test("stored records are validated before they enter the index", () => {
  assert.equal(storedPage({ url: "https://a.test/", title: "T\u0000", text: "x", profileId: "default", visitedAt: NOW }).title, "T");
  for (const bad of [null, [], { url: "javascript:1", text: "x", profileId: "p", visitedAt: 1 }, { url: "https://a.test/", text: "", profileId: "p", visitedAt: 1 }, { url: "https://a.test/", text: "x", profileId: "p", visitedAt: -1 }, { url: "https://a.test/", text: "x", profileId: "", visitedAt: 1 }, { url: "https://a.test/", text: 5, profileId: "p", visitedAt: 1 }])
    assert.equal(storedPage(bad), null, JSON.stringify(bad));
});

test("a query splits into lower-case terms, keeps quoted phrases, drops punctuation-only and repeats", () => {
  assert.deepEqual(parseQuery("Sea  OTTER otter"), ["sea", "otter"]);
  assert.deepEqual(parseQuery('"kelp canopy" urchins -- !!'), ["kelp canopy", "urchins"]);
  assert.deepEqual(parseQuery("a b c d e f g h i j"), ["a", "b", "c", "d", "e", "f", "g", "h"]);
  assert.deepEqual(parseQuery(""), []);
  assert.deepEqual(parseQuery(null), []);
  assert.ok(parseQuery("x".repeat(500))[0].length <= 64);
});

test("every term must match, title and body both count, and recent visits rank higher", () => {
  const kelp = page(1, { title: "Ocean Diary", text: "Giant kelp forests. The sea otter protects the kelp canopy." });
  assert.ok(scorePage(kelp, ["kelp", "otter"], NOW) > 0);
  assert.equal(scorePage(kelp, ["kelp", "walrus"], NOW), 0);
  assert.ok(scorePage(kelp, ["ocean"], NOW) > 0, "a title match counts");
  const old = { ...kelp, key: "old", visitedAt: NOW - 60 * DAY };
  assert.ok(scorePage(kelp, ["kelp"], NOW) > scorePage(old, ["kelp"], NOW));
  const often = { ...kelp, key: "often", text: "kelp kelp kelp kelp kelp" };
  assert.ok(scorePage(often, ["kelp"], NOW) > scorePage({ ...kelp, text: "kelp once" }, ["kelp"], NOW));
});

test("search returns ranked hits for the window's profile, with a snippet around the match", () => {
  const index = indexOf([
    page(1, { title: "Field Notes", text: `${"Intro words. ".repeat(20)}The quokka migration across Rottnest happens every autumn. ${"Tail words. ".repeat(20)}` }),
    page(2, { title: "Ocean Diary", text: "Giant kelp forests sequester carbon." }),
    page(3, { title: "Work quokka", text: "quokka", profileId: "work" }),
  ]);
  const hits = searchIndex(index, "quokka migration", { now: NOW, limit: 5, profileId: "default" });
  assert.deepEqual(hits.map((h) => h.page.title), ["Field Notes"]);
  assert.match(hits[0].snippet, /^….*quokka migration across Rottnest.*…$/);
  assert.ok(hits[0].snippet.length <= 125);
  assert.equal(searchIndex(index, "quokka", { now: NOW, limit: 5 }).length, 2, "no profile filter searches every profile");
  assert.deepEqual(searchIndex(index, "  ", { now: NOW, limit: 5 }), []);
  assert.deepEqual(searchIndex(index, "quokka", { now: NOW, limit: 0 }), []);
});

test("a snippet falls back to the start of the text when only the title matched", () => {
  const p = page(1, { title: "Kelp", text: "Nothing about it here at all." });
  assert.equal(snippetOf(p, ["kelp"]), "Nothing about it here at all.");
  const lines = page(2, { text: "Field Notes One\nThe otter swims across Rottnest every autumn." });
  assert.equal(snippetOf(lines, ["otter"]), "…The otter swims across Rottnest every autumn.", "a match near its line's start shows the whole line");
  assert.equal(snippetOf(lines, ["autumn"]), "…Rottnest every autumn.", "a match deep in its line starts a few words before it");
  const long = page(3, { text: `${"word ".repeat(40)}target here` });
  assert.match(snippetOf(long, ["target"]), /^…word word word target here$/, "a match deep in a line starts at a whole word just before it");
});
