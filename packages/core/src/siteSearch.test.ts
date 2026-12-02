import assert from "node:assert/strict";
import { test } from "node:test";
import { BUILT_IN_ENGINES } from "./engines.ts";
import { asksForBackspace, findScope, keywordBySpace, offeredSiteSearch, POPULAR_SITE_SEARCHES, scopedSearchUrl, siteSearchKey, type SearchScope, type SiteSearchKeyState } from "./siteSearch.ts";

const sources = { engines: BUILT_IN_ENGINES };

function bar(typed: string, completion = "", scope: SearchScope | null = null, scopeFrom = ""): SiteSearchKeyState {
  return { typed, completion, scope, offered: scope ? null : offeredSiteSearch(typed, completion, sources), scopeFrom };
}

test("Tab enters site search while inline completion is showing: 'google' + '.com'", () => {
  const state = bar("google", ".com");
  assert.equal(state.offered?.name, "Google");
  const action = siteSearchKey("Tab", {}, state);
  assert.equal(action?.kind, "enter");
  assert.equal(action?.kind === "enter" && action.scope.name, "Google");
  assert.equal(action?.kind === "enter" && action.from, "google.com");
});

test("Tab enters site search from a short prefix the completion finishes: 'goo' + 'gle.com'", () => {
  const action = siteSearchKey("Tab", {}, bar("goo", "gle.com"));
  assert.deepEqual(action?.kind === "enter" && [action.scope.name, action.from], ["Google", "goo" + "gle.com"]);
});

test("Tab enters site search for a typed site with no completion: 'x.com'", () => {
  const action = siteSearchKey("Tab", {}, bar("x.com"));
  assert.deepEqual(action?.kind === "enter" && [action.scope.kind, action.scope.name, action.from], ["site", "X", "x.com"]);
});

test("Tab enters a Google site's search from its one-word name: maps, drive, gmail, translate", () => {
  for (const [word, name] of [["maps", "Google Maps"], ["Maps", "Google Maps"], ["drive", "Google Drive"], ["gmail", "Gmail"], ["translate", "Google Translate"]]) {
    const action = siteSearchKey("Tab", {}, bar(word!));
    assert.deepEqual(action?.kind === "enter" && [action.scope.kind, action.scope.name, action.from], ["site", name, word], word);
  }
  assert.equal(bar("map").offered, null);
  assert.equal(bar("maps near me").offered, null);
});

test("Tab accepts the completion when the row offers no site search", () => {
  const state = bar("exampl", "e.org");
  assert.equal(state.offered, null);
  assert.deepEqual(siteSearchKey("Tab", {}, state), { kind: "accept", text: "example.org" });
});

test("Tab with nothing to enter or accept is left to the caller (it moves the selection)", () => {
  assert.equal(siteSearchKey("Tab", {}, bar("hello world")), null);
  assert.equal(siteSearchKey("Tab", {}, bar("")), null);
});

test("Shift+Tab never enters site search", () => {
  assert.equal(siteSearchKey("Tab", { shiftKey: true }, bar("google", ".com")), null);
});

test("Tab inside site search does not enter it again", () => {
  const google = bar("google", ".com").offered!;
  assert.equal(siteSearchKey("Tab", {}, bar("", "", google, "google.com")), null);
});

test("Backspace in an empty site search field leaves it and restores the text that was there", () => {
  const x = bar("x.com").offered!;
  const state = bar("", "", x, "x.com");
  assert.deepEqual(siteSearchKey("Backspace", {}, state), { kind: "leave", text: "x.com" });
});

test("site search entered by typing a space leaves with the space: 'x.com ' then Backspace gives 'x.com '", () => {
  const entry = keywordBySpace("x.com", "x.com ");
  assert.deepEqual(entry, { keyword: "x.com", from: "x.com " });
  const x = bar("x.com").offered!;
  assert.deepEqual(siteSearchKey("Backspace", {}, bar("", "", x, entry!.from)), { kind: "leave", text: "x.com " });
});

test("a space typed after the restored 'x.com ' is a plain space, it doesn't enter site search again", () => {
  assert.equal(keywordBySpace("x.com ", "x.com  "), null);
});

test("only a space typed at the end of the text enters site search by keyword", () => {
  assert.equal(keywordBySpace("x.com", "x.coma"), null);
  assert.equal(keywordBySpace("x.com", " x.com"), null);
  assert.equal(keywordBySpace("", " "), null);
});

test("site search asks for Backspace the whole time it is on, so typing never races the registration", () => {
  const x = bar("x.com").offered!;
  assert.equal(asksForBackspace(x), true);
  assert.equal(asksForBackspace(null), false);
});

test("a forwarded Backspace leaves even while JS still holds text the field already deleted", () => {
  const x = bar("x.com").offered!;
  assert.deepEqual(siteSearchKey("Backspace", {}, bar("a", "", x, "x.com")), { kind: "leave", text: "x.com" });
});

test("Backspace with a modifier never leaves site search: the field deletes as usual", () => {
  const state = bar("", "", bar("x.com").offered!, "x.com");
  for (const mods of [{ altKey: true }, { metaKey: true }, { shiftKey: true }, { ctrlKey: true }]) {
    assert.equal(siteSearchKey("Backspace", mods, state), null);
  }
});

test("Backspace outside site search is a plain delete", () => {
  assert.equal(siteSearchKey("Backspace", {}, bar("x.co")), null);
  assert.equal(siteSearchKey("Backspace", {}, bar("")), null);
});

test("Ctrl+Tab is left to the tab switcher", () => {
  assert.equal(siteSearchKey("Tab", { ctrlKey: true }, bar("google", ".com")), null);
});

test("no site search is offered for text with spaces", () => {
  assert.equal(offeredSiteSearch("google maps", "", sources), null);
  assert.equal(offeredSiteSearch("  ", ".com", sources), null);
});

test("Tab-to-search on claude.ai opens a prompt on Claude instead of falling back to site: search", () => {
  const withHistory = { engines: BUILT_IN_ENGINES, hosts: ["claude.ai"] };
  const scope = findScope("claude.ai", withHistory);
  assert.deepEqual(scope, {
    kind: "engine",
    name: "Claude",
    host: "claude.ai",
    url: "https://claude.ai/new?q=%s",
    engineId: "claude",
  });
  assert.equal(scopedSearchUrl(scope!, "hello world", BUILT_IN_ENGINES[0]!), "https://claude.ai/new?q=hello%20world");

  const action = siteSearchKey("Tab", {}, bar("cla", "ude.ai"));
  assert.deepEqual(action?.kind === "enter" && [action.scope.kind, action.scope.name, action.from], ["engine", "Claude", "claude.ai"]);
  assert.equal(findScope("claude", sources)?.engineId, "claude");
});

test("every built-in site search is https with one %s, and no host or keyword is listed twice", () => {
  const hosts = new Set<string>();
  const keywords = new Set<string>();
  for (const site of POPULAR_SITE_SEARCHES) {
    assert.ok(site.url.startsWith("https://"), site.url);
    assert.equal(site.url.split("%s").length, 2, site.url);
    assert.equal(site.host, site.host.toLowerCase(), site.host);
    assert.ok(!hosts.has(site.host) || site.host === "twitter.com", `${site.host} is listed twice`);
    hosts.add(site.host);
    if (site.keyword) {
      assert.ok(!keywords.has(site.keyword), `${site.keyword} is listed twice`);
      keywords.add(site.keyword);
    }
  }
  assert.ok(POPULAR_SITE_SEARCHES.length >= 250, `${POPULAR_SITE_SEARCHES.length} sites`);
});

test("a site's keyword never takes over a built-in engine's name", () => {
  for (const site of POPULAR_SITE_SEARCHES) {
    if (!site.keyword) continue;
    const scope = findScope(site.keyword, sources);
    assert.equal(scope?.kind, "site", site.keyword);
    assert.equal(scope?.name, site.name, site.keyword);
  }
});

test("Tab enters search on the added sites by host, by name and by keyword", () => {
  for (const [typed, name] of [["crates.io", "crates.io"], ["pypi", "PyPI"], ["steam", "Steam"], ["letterboxd.com", "Letterboxd"], ["archwiki", "ArchWiki"], ["aur", "AUR"], ["amazon.de", "Amazon.de"]]) {
    const action = siteSearchKey("Tab", {}, bar(typed!));
    assert.deepEqual(action?.kind === "enter" && [action.scope.kind, action.scope.name], ["site", name], typed);
  }
  assert.equal(scopedSearchUrl(findScope("pypi.org", sources)!, "rich text", BUILT_IN_ENGINES[0]!), "https://pypi.org/search/?q=rich%20text");
});
