import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { CHROMIUM_MISSING, launchChromium } from "../../../../scripts/lib/test-chromium.mjs";

const pageScript = readFileSync(new URL("../../../../crates/ardia-engine/src/page_script.js", import.meta.url), "utf8");

const LINK = `<a id="app" href="ardia-fixture-app://album/1" style="position:absolute;left:0;top:0;width:300px;height:60px;display:block">app</a>`;

const PAGES = {
  "html-base-blank": `<!doctype html><html><head><base target="_blank"></head><body>${LINK}</body></html>`,
  "svg-base-before-html-base": `<!doctype html><html><head></head><body><svg width="0" height="0"><base target="_blank"></base></svg><base target="workspace">${LINK}</body></html>`,
};

async function appLinkNotesAfterRealClick(browser, page) {
  const context = await browser.newContext({ viewport: { width: 800, height: 600 } });
  try {
    await context.addInitScript(`window.__ardiaPosts = []; (${pageScript})((kind, json) => window.__ardiaPosts.push([kind, json]));`);
    await context.route("https://page.test/**", (route) => route.fulfill({ contentType: "text/html", body: PAGES[page] }));
    const tab = await context.newPage();
    await tab.goto("https://page.test/");
    await tab.mouse.click(20, 20);
    await tab.waitForTimeout(150);
    const posts = await tab.evaluate(() => window.__ardiaPosts);
    return posts.filter(([kind]) => kind === "appLinkTab").map(([, json]) => JSON.parse(json));
  } finally {
    await context.close();
  }
}

test("G13: only an HTML <base target> makes an app link a _blank one", { skip: CHROMIUM_MISSING, timeout: 30_000 }, async (t) => {
  const browser = await launchChromium();
  t.after(() => browser.close());
  assert.deepEqual(await appLinkNotesAfterRealClick(browser, "html-base-blank"), [{ url: "ardia-fixture-app://album/1" }], "a real click on an app link under <base target=_blank> is noted");
  assert.deepEqual(await appLinkNotesAfterRealClick(browser, "svg-base-before-html-base"), [], "an SVG base ahead of the HTML <base target=workspace> Chromium uses doesn't make the link _blank");
});
