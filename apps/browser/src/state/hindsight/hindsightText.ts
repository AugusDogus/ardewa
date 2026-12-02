import { pageKey, providerUrl } from "@ardia/core";

export const HINDSIGHT_LIMITS = {
  pageChars: 32_000,
  titleChars: 300,
  urlChars: 2048,
  pages: 2000,
  totalChars: 6_000_000,
  refs: 2000,
  refChars: 4000,
} as const;

const HIDDEN = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u061c\u180e\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff\ufff9-\ufffb]/g;
const LONE_SURROGATE = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g;
const SPACES = /[\s\u0085\u00a0\u2028\u2029]+/g;
const INPUT_ROLES: ReadonlySet<string> = new Set(["textbox", "searchbox", "combobox", "spinbutton", "slider", "listbox", "option", "switch", "checkbox", "radio"]);

export function clipChars(text: string, max: number): string {
  if (text.length <= max) return text;
  const last = text.charCodeAt(max - 1);
  return text.slice(0, last >= 0xd800 && last <= 0xdbff ? max - 1 : max);
}

export function cleanLine(value: unknown, max: number): string {
  if (typeof value !== "string" || !value) return "";
  return clipChars(clipChars(value, max * 2).replace(HIDDEN, " ").replace(LONE_SURROGATE, " ").replace(SPACES, " ").trim(), max);
}

export function cleanText(value: unknown, max: number): string {
  if (typeof value !== "string" || !value) return "";
  const lines = clipChars(value, max).split("\n").map((line) => cleanLine(line, max)).filter(Boolean);
  return clipChars(lines.join("\n"), max);
}

export function indexableUrl(value: unknown): string | null {
  if (typeof value !== "string" || value.length > HINDSIGHT_LIMITS.urlChars) return null;
  return providerUrl(value);
}

export const hindsightKey = (url: string) => pageKey(url);

export type PageTextResult = { text: string } | { skip: "password" | "empty" | "shape" };

const isFields = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);

export function pageTextOf(snapshot: unknown, maxChars: number = HINDSIGHT_LIMITS.pageChars): PageTextResult {
  if (!isFields(snapshot) || !Array.isArray(snapshot.refs)) return { skip: "shape" };
  const refs = snapshot.refs as unknown[];
  const lines: string[] = [];
  let length = 0;
  let previous = "";
  for (let i = 0; i < refs.length && i < HINDSIGHT_LIMITS.refs; i++) {
    const ref = refs[i];
    if (!isFields(ref)) continue;
    if (ref.redacted === true) return { skip: "password" };
    if (length >= maxChars || typeof ref.role !== "string" || INPUT_ROLES.has(ref.role)) continue;
    const line = cleanLine(ref.name, HINDSIGHT_LIMITS.refChars);
    if (!line || line === previous) continue;
    previous = line;
    lines.push(line);
    length += line.length + 1;
  }
  for (let i = HINDSIGHT_LIMITS.refs; i < refs.length; i++) {
    const ref = refs[i];
    if (isFields(ref) && ref.redacted === true) return { skip: "password" };
  }
  const text = clipChars(lines.join("\n"), maxChars).trim();
  return text ? { text } : { skip: "empty" };
}
