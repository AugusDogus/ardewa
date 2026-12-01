import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { CHROMIUM_MISSING, launchChromium } from "../../../../scripts/lib/test-chromium.mjs";

const pageScript = readFileSync(new URL("../../../../crates/ardia-engine/src/page_script.js", import.meta.url), "utf8");

const LINK_STYLE = "position:absolute;left:0;top:0;width:300px;height:60px;display:block";
const LINK = `<a id="app" href="ardia-fixture-app://album/1" style="${LINK_STYLE}">app</a>`;

const PAGES = {
  "html-base-blank": `<!doctype html><html><head><base target="_blank"></head><body>${LINK}</body></html>`,
  "svg-base-before-html-base": `<!doctype html><html><head></head><body><svg width="0" height="0"><base target="_blank"></base></svg><base target="workspace">${LINK}</body></html>`,
  "namespaced-base-target": `<!doctype html><html><head><script>
    const base = document.createElement("base");
    base.setAttributeNS("urn:ardia-fixture", "target", "_blank");
    base.setAttributeNS(null, "target", "workspace");
    document.head.append(base);
  </script></head><body>${LINK}</body></html>`,
  "namespaced-rel-before-opener": `<!doctype html><html><head></head><body><script>
    const link = document.createElement("a");
    link.id = "app";
    link.href = "ardia-fixture-app://album/1";
    link.style.cssText = "${LINK_STYLE}";
    link.textContent = "app";
    link.setAttribute("target", "_blank");
    link.setAttributeNS("urn:ardia-fixture", "rel", "nofollow");
    link.setAttributeNS(null, "rel", "opener");
    document.body.append(link);
  </script></body></html>`,
};

const CLICK_SETTLED = `addEventListener("click", () => setTimeout(() => { window.__clickSettled = true; }, 0));`;

async function appLinkNotesAfterRealClick(browser, page) {
  const context = await browser.newContext({ viewport: { width: 800, height: 600 } });
  try {
    await context.addInitScript(`window.__ardiaPosts = []; (${pageScript})((kind, json) => window.__ardiaPosts.push([kind, json])); ${CLICK_SETTLED}`);
    await context.route("https://page.test/**", (route) => route.fulfill({ contentType: "text/html", body: PAGES[page] }));
    const tab = await context.newPage();
    await tab.goto("https://page.test/");
    await tab.mouse.click(20, 20);
    await tab.waitForFunction(() => window.__clickSettled === true, null, { timeout: 5_000 });
    const posts = await tab.evaluate(() => window.__ardiaPosts);
    return posts.filter(([kind]) => kind === "appLinkTab").map(([, json]) => JSON.parse(json));
  } finally {
    await context.close();
  }
}

test("only the target and rel Chromium reads make an app link a _blank one without an opener", { skip: CHROMIUM_MISSING, timeout: 60_000 }, async (t) => {
  const browser = await launchChromium();
  t.after(() => browser.close());
  assert.deepEqual(await appLinkNotesAfterRealClick(browser, "html-base-blank"), [{ url: "ardia-fixture-app://album/1" }], "a real click on an app link under <base target=_blank> is noted");
  assert.deepEqual(await appLinkNotesAfterRealClick(browser, "svg-base-before-html-base"), [], "G13: an SVG base ahead of the HTML <base target=workspace> Chromium uses doesn't make the link _blank");
  assert.deepEqual(await appLinkNotesAfterRealClick(browser, "namespaced-base-target"), [], "G15: a namespaced target=_blank on the base isn't the target Chromium reads");
  assert.deepEqual(await appLinkNotesAfterRealClick(browser, "namespaced-rel-before-opener"), [], "G16: a namespaced rel ahead of rel=opener doesn't hide the opener");
});
