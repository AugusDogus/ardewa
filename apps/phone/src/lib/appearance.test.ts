import assert from "node:assert/strict";
import { test } from "node:test";
import { appearanceSummary, appearanceTelemetry, appliedDark, barMatchOffered, chromeStyle, glassClarityOffer, glassRenderTelemetry, macInterfaceStyleTelemetry, macLookOf, preferredScheme, type MacLook } from "./appearance.ts";

const classicDarkMac: MacLook = { interfaceStyle: "classic", appearance: "dark" };
const glassLightMac: MacLook = { interfaceStyle: "glass", appearance: "light" };
const autoMac: MacLook = { interfaceStyle: null, appearance: "auto" };

test("the Mac's look counts only while sync is on, and an absent look is none", () => {
  assert.equal(macLookOf(false, classicDarkMac), null);
  assert.equal(macLookOf(true, classicDarkMac), classicDarkMac);
  assert.equal(macLookOf(true, undefined), null);
  assert.equal(macLookOf(true, null), null);
});

test("the redesign's surfaces are Glass only when the phone's style is Glass and Reduce Transparency is off", () => {
  assert.equal(chromeStyle("redesigned", "glass", false), "glass");
  assert.equal(chromeStyle("redesigned", "glass", true), "classic");
  assert.equal(chromeStyle("redesigned", "classic", false), "classic");
});

test("the original design ignores both choices: its surfaces stay as they were and it follows the system's light or dark", () => {
  assert.equal(chromeStyle("original", "classic", true), "glass");
  assert.equal(preferredScheme("original", "dark", null), null);
  assert.equal(preferredScheme("original", "matchMac", classicDarkMac), null);
});

test("Light or Dark: a fixed choice wins, System follows the device, Match My Mac takes the Mac's light or dark and the device's when the Mac is on auto or absent", () => {
  assert.equal(preferredScheme("redesigned", "light", classicDarkMac), "light");
  assert.equal(preferredScheme("redesigned", "dark", null), "dark");
  assert.equal(preferredScheme("redesigned", "system", classicDarkMac), null);
  assert.equal(preferredScheme("redesigned", "matchMac", classicDarkMac), "dark");
  assert.equal(preferredScheme("redesigned", "matchMac", glassLightMac), "light");
  assert.equal(preferredScheme("redesigned", "matchMac", autoMac), null);
  assert.equal(preferredScheme("redesigned", "matchMac", null), null);
  assert.equal(preferredScheme("material", "dark", null), "dark");
  assert.equal(preferredScheme("material", "light", classicDarkMac), "light");
  assert.equal(appliedDark(null, true), true);
  assert.equal(appliedDark(null, false), false);
  assert.equal(appliedDark("light", true), false);
  assert.equal(appliedDark("dark", false), true);
});

test("the Appearance row's summary lists the chosen colour, a Classic style and the scheme, and reads Match My Mac when nothing is chosen", () => {
  assert.equal(appearanceSummary(null, "glass", "matchMac"), "Match My Mac");
  assert.equal(appearanceSummary("Blue", "glass", "matchMac"), "Blue");
  assert.equal(appearanceSummary(null, "classic", "matchMac"), "Classic");
  assert.equal(appearanceSummary("Green", "glass", "dark"), "Green, Dark");
  assert.equal(appearanceSummary("Green", "classic", "dark"), "Green, Classic, Dark");
  assert.equal(appearanceSummary(null, "glass", "system"), "System");
  assert.equal(appearanceSummary(null, "glass", "matchMac", false), "System");
});

test("telemetry carries the two choices and the synced Mac's style as fixed words", () => {
  assert.deepEqual(appearanceTelemetry("glass", "matchMac", classicDarkMac), { interface_style: "glass", mac_interface_style: "classic", color_scheme: "match_mac" });
  assert.deepEqual(appearanceTelemetry("classic", "system", null), { interface_style: "classic", mac_interface_style: "none", color_scheme: "system" });
  assert.deepEqual(appearanceTelemetry("glass", "dark", glassLightMac), { interface_style: "glass", mac_interface_style: "glass", color_scheme: "dark" });
  assert.equal(macInterfaceStyleTelemetry(autoMac), "none");
});

test("each launch says how the glass is drawn: Android's lens, frost or solid, Classic, iPhone's own, or no glass in Material You", () => {
  assert.equal(glassRenderTelemetry("android", "redesigned", "glass", "lens"), "lens");
  assert.equal(glassRenderTelemetry("android", "redesigned", "glass", "frost"), "frost");
  assert.equal(glassRenderTelemetry("android", "redesigned", "glass", "solid"), "solid");
  assert.equal(glassRenderTelemetry("android", "redesigned", "glass", null), "solid", "no native look module draws the flat fallback");
  assert.equal(glassRenderTelemetry("android", "redesigned", "classic", "lens"), "classic");
  assert.equal(glassRenderTelemetry("ios", "redesigned", "glass", "lens"), "lens");
  assert.equal(glassRenderTelemetry("ios", "redesigned", "glass", "solid"), "solid");
  assert.equal(glassRenderTelemetry("ios", "redesigned", "glass", "clear"), "clear", "a failed shader draws clear glass on iPhone");
  assert.equal(glassRenderTelemetry("ios", "redesigned", "glass", null), "native", "a build without the native glassRender still drew Apple's glass");
  assert.equal(glassRenderTelemetry("ios", "redesigned", "classic", null), "classic");
  assert.equal(glassRenderTelemetry("android", "material", "glass", "lens"), "none");
});

test("Glass Clarity is offered only where the native glass draws: the style is Glass, disabled under Reduce Transparency, and hidden for Classic, Material You, the original design and phones without the glass", () => {
  assert.equal(glassClarityOffer("redesigned", "glass", false, true), "adjustable");
  assert.equal(glassClarityOffer("redesigned", "classic", false, true), "hidden");
  assert.equal(glassClarityOffer("redesigned", "classic", true, true), "hidden");
  assert.equal(glassClarityOffer("redesigned", "glass", true, true), "reduced");
  assert.equal(glassClarityOffer("redesigned", "glass", false, false), "hidden");
  assert.equal(glassClarityOffer("material", "glass", false, true), "hidden");
  assert.equal(glassClarityOffer("original", "glass", false, true), "hidden");
});

test("Match Bar to Page is offered across the redesign, under Glass and Classic alike, and never in the original design or Material You", () => {
  assert.equal(barMatchOffered("redesigned"), true);
  assert.equal(barMatchOffered("original"), false);
  assert.equal(barMatchOffered("material"), false);
});
