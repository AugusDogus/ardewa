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
  "replaced-regexp-exec-with-rel-opener": `<!doctype html><html><head><script>
    const nativeExec = RegExp.prototype.exec;
    RegExp.prototype.exec = function (text) {
      return String(this.source).includes("opener") ? null : nativeExec.call(this, text);
    };
  </script></head><body><a id="app" href="ardia-fixture-app://album/1" target="_blank" rel="opener" style="${LINK_STYLE}">app</a></body></html>`,
  "namespaced-download-only": `<!doctype html><html><head></head><body><script>
    const link = document.createElement("a");
    link.id = "app";
    link.href = "ardia-fixture-app://album/1";
    link.style.cssText = "${LINK_STYLE}";
    link.textContent = "app";
    link.setAttribute("target", "_blank");
    link.setAttributeNS("urn:ardia-fixture", "download", "");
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

const NOTED = [{ url: "ardia-fixture-app://album/1" }];

const CASES = [
  ["an app link under an HTML <base target=_blank> is noted", "html-base-blank", NOTED],
  ["G13: an SVG base ahead of the HTML <base target=workspace> Chromium uses doesn't make the link _blank", "svg-base-before-html-base", []],
  ["G15: a namespaced target=_blank on the base isn't the target Chromium reads", "namespaced-base-target", []],
  ["G16: a namespaced rel ahead of rel=opener doesn't hide the opener", "namespaced-rel-before-opener", []],
  ["G18: a page's own RegExp.prototype.exec can't hide rel=opener", "replaced-regexp-exec-with-rel-opener", []],
  ["G19: a namespaced download attribute isn't the one Chromium reads", "namespaced-download-only", NOTED],
];

let browser;
test.before(async () => {
  if (!CHROMIUM_MISSING) browser = await launchChromium();
});
test.after(() => browser?.close());

for (const [name, page, expected] of CASES)
  test(name, { skip: CHROMIUM_MISSING, timeout: 30_000 }, async () => {
    assert.deepEqual(await appLinkNotesAfterRealClick(browser, page), expected);
  });
