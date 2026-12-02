import assert from "node:assert/strict";
import { test } from "node:test";
const { pageTintFor, pageTintHex, pageTintLook, pageTintedProfile, pageTintLooksKept } = await import("./pageTint.ts");

test("page colours are read as #rrggbb, and anything else is no tint", () => {
  assert.equal(pageTintHex("#1A2B3C"), "#1a2b3c");
  assert.equal(pageTintHex("1a2b3c"), "#1a2b3c");
  assert.equal(pageTintHex("rgb(255, 0, 16)"), "#ff0010");
  assert.equal(pageTintHex("rgba(0,0,0,0.9)"), "#000000");
  assert.equal(pageTintHex("rgba(0,0,0,0.2)"), null, "a mostly transparent colour says nothing about the page");
  assert.equal(pageTintHex("rgb(300,0,0)"), null);
  assert.equal(pageTintHex("#abc"), null);
  assert.equal(pageTintHex("red"), null);
  assert.equal(pageTintHex(""), null);
  assert.equal(pageTintHex(null), null);
  assert.equal(pageTintHex(undefined), null);
});

test("the same page colour gives the same look object, so the theme cache doesn't grow per render", () => {
  const a = pageTintLook("#336699");
  const b = pageTintLook("#336699");
  assert.equal(a, b);
  assert.notEqual(pageTintLook("#336699", { stops: [], intensity: 1, grain: 0.4, texture: "sand", translucency: 0.5, mode: "auto" }), a);
});

test("the tint keeps the profile's texture, grain and translucency", () => {
  const base = { stops: [], intensity: 1, grain: 0.3, texture: "denim", translucency: 0.7, mode: "dark" };
  const look = pageTintLook("#ff8800", base);
  assert.equal(look.texture, "denim");
  assert.equal(look.grain, 0.3);
  assert.equal(look.translucency, 0.7);
  assert.equal(look.stops.length, 1);
  assert.ok(Math.abs(look.stops[0].color.r - 1) < 1e-9 && Math.abs(look.stops[0].color.g - 0x88 / 255) < 1e-9);
});

test("only a bounded number of looks is kept", () => {
  for (let i = 0; i < 300; i++) pageTintLook(`#${i.toString(16).padStart(6, "0")}`);
  assert.ok(pageTintLooksKept() <= 64);
});

test("a profile is shown with the page's colour only when there is one", () => {
  const profile = { color: "plum", theme: null, name: "Work" };
  assert.equal(pageTintedProfile(profile, null), profile);
  assert.equal(pageTintedProfile(profile, "not a colour"), profile);
  assert.equal(pageTintedProfile(undefined, "#ffffff"), undefined);
  const tinted = pageTintedProfile(profile, "#204080");
  assert.equal(tinted.name, "Work");
  assert.equal(tinted.theme, pageTintLook("#204080"));
});

test("only the window's own profile takes the page's colour; a neighbour shown while swiping keeps its look", () => {
  const work = { id: "work", color: "blue", theme: null };
  const home = { id: "home", color: "plum", theme: null };
  const tint = { profileId: "work", color: "#ff8800" };
  assert.equal(pageTintFor(tint, work).theme, pageTintLook("#ff8800"));
  assert.equal(pageTintFor(tint, home), home);
  assert.equal(pageTintFor(null, work), work);
  assert.equal(pageTintFor(tint, undefined), undefined);
});
