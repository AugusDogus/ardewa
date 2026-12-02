#!/usr/bin/env node
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

await import("../src/test-loader.mjs");
const { COMMANDS } = await import("../src/state/commands/commandCatalog.ts");

export const TABLE_FILES = {
  union: new URL("../../../packages/shell/src/browserCommand.ts", import.meta.url),
};

export function renderUnion() {
  return `export type BrowserCommand =\n${Object.keys(COMMANDS)
    .map((command) => `  | "${command}"`)
    .join("\n")};\n`;
}

const HELP = `Writes the table generated from apps/browser/src/state/commands/commandCatalog.ts:
packages/shell/src/browserCommand.ts (the BrowserCommand union). commandCatalog.test.mjs fails when it drifts
from the catalog.

  node apps/browser/scripts/command-tables.mjs`;

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.argv.includes("--help") || process.argv.includes("-h")) {
    console.log(HELP);
    process.exit(0);
  }
  for (const [file, text] of [
    [TABLE_FILES.union, renderUnion()],
  ]) {
    let current = "";
    try {
      current = readFileSync(file, "utf8");
    } catch {}
    if (current !== text) writeFileSync(file, text);
  }
}
