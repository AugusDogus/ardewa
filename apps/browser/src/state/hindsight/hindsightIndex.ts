import { cleanLine, cleanText, clipChars, HINDSIGHT_LIMITS, hindsightKey, indexableUrl } from "./hindsightText";

export type HindsightPage = { key: string; url: string; title: string; text: string; profileId: string; visitedAt: number };

export type HindsightIndex = { pages: Map<string, HindsightPage>; chars: number };

export type HindsightBudget = { pages: number; totalChars: number };

export type HindsightHit = { page: HindsightPage; score: number; snippet: string };

const DAY_MS = 86_400_000;
const MAX_TERMS = 8;
const MAX_TERM_CHARS = 64;
const COUNT_CAP = 20;
const SNIPPET_CHARS = 120;
const SNIPPET_LEAD = 16;

const lowered = new WeakMap<HindsightPage, { title: string; text: string }>();

export const emptyIndex = (): HindsightIndex => ({ pages: new Map(), chars: 0 });

const sizeOf = (page: HindsightPage) => page.text.length + page.title.length;

const isFields = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);

export function storedPage(value: unknown): HindsightPage | null {
  if (!isFields(value)) return null;
  const url = indexableUrl(value.url);
  const visitedAt = value.visitedAt;
  if (!url || typeof visitedAt !== "number" || !Number.isFinite(visitedAt) || visitedAt < 0) return null;
  if (typeof value.text !== "string" || typeof value.profileId !== "string" || !value.profileId || value.profileId.length > 200) return null;
  const text = cleanText(value.text, HINDSIGHT_LIMITS.pageChars);
  if (!text) return null;
  return { key: hindsightKey(url), url, title: cleanLine(value.title, HINDSIGHT_LIMITS.titleChars), text, profileId: value.profileId, visitedAt };
}

function remove(index: HindsightIndex, key: string): boolean {
  const page = index.pages.get(key);
  if (!page) return false;
  index.pages.delete(key);
  index.chars -= sizeOf(page);
  return true;
}

export function dropPages(index: HindsightIndex, keys: Iterable<string>) {
  for (const key of keys) remove(index, key);
}

export function putPage(index: HindsightIndex, page: HindsightPage, budget: HindsightBudget = HINDSIGHT_LIMITS): string[] {
  remove(index, page.key);
  index.pages.set(page.key, page);
  index.chars += sizeOf(page);
  if (index.pages.size <= budget.pages && index.chars <= budget.totalChars) return [];
  const evicted: string[] = [];
  const oldestFirst = [...index.pages.values()].sort((a, b) => a.visitedAt - b.visitedAt);
  for (const old of oldestFirst) {
    if (index.pages.size <= budget.pages && index.chars <= budget.totalChars) break;
    if (old.key === page.key && index.pages.size > 1) continue;
    remove(index, old.key);
    evicted.push(old.key);
  }
  return evicted;
}

export function indexOf(pages: Iterable<HindsightPage>, budget: HindsightBudget = HINDSIGHT_LIMITS): HindsightIndex {
  const index = emptyIndex();
  for (const page of [...pages].sort((a, b) => a.visitedAt - b.visitedAt)) putPage(index, page, budget);
  return index;
}

export function parseQuery(text: unknown): string[] {
  if (typeof text !== "string") return [];
  const terms: string[] = [];
  const pattern = /"([^"]+)"|(\S+)/g;
  for (const match of clipChars(text, 1000).toLowerCase().matchAll(pattern)) {
    const term = cleanLine(match[1] ?? match[2], MAX_TERM_CHARS);
    if (!term || !/[\p{L}\p{N}]/u.test(term) || terms.includes(term)) continue;
    terms.push(term);
    if (terms.length >= MAX_TERMS) break;
  }
  return terms;
}

function lowerOf(page: HindsightPage) {
  let lower = lowered.get(page);
  if (!lower) lowered.set(page, (lower = { title: page.title.toLowerCase(), text: page.text.toLowerCase() }));
  return lower;
}

function occurrences(haystack: string, term: string): number {
  let count = 0;
  for (let at = haystack.indexOf(term); at >= 0 && count < COUNT_CAP; at = haystack.indexOf(term, at + term.length)) count++;
  return count;
}

export function scorePage(page: HindsightPage, terms: readonly string[], now: number): number {
  if (!terms.length) return 0;
  const lower = lowerOf(page);
  let score = 0;
  for (const term of terms) {
    const inTitle = lower.title.includes(term);
    const inText = occurrences(lower.text, term);
    if (!inTitle && !inText) return 0;
    score += (inTitle ? 3 : 0) + (inText ? 1 + Math.log2(1 + inText) : 0);
  }
  const ageDays = Math.max(0, now - page.visitedAt) / DAY_MS;
  return score * (1 + 2 / (1 + ageDays));
}

function snippetStart(text: string, at: number): number {
  if (at <= 0) return 0;
  const lineStart = text.lastIndexOf("\n", at - 1) + 1;
  if (at - lineStart <= SNIPPET_LEAD) return lineStart;
  const from = at - SNIPPET_LEAD;
  const space = text.indexOf(" ", from);
  return space >= 0 && space < at ? space + 1 : from;
}

export function snippetOf(page: HindsightPage, terms: readonly string[], max: number = SNIPPET_CHARS): string {
  const lower = lowerOf(page);
  const sameLength = lower.text.length === page.text.length;
  const source = sameLength ? page.text : lower.text;
  let at = -1;
  for (const term of [...terms].sort((a, b) => b.length - a.length)) {
    at = lower.text.indexOf(term);
    if (at >= 0) break;
  }
  const near = at < 0 ? 0 : snippetStart(source, at);
  const low = source.charCodeAt(near);
  const start = low >= 0xdc00 && low <= 0xdfff ? near + 1 : near;
  const end = Math.min(source.length, start + max);
  const body = clipChars(source.slice(start, end), max).replace(/\s+/g, " ").trim();
  return `${start > 0 ? "…" : ""}${body}${end < source.length ? "…" : ""}`;
}

export function searchIndex(index: HindsightIndex, query: string, options: { now: number; limit: number; profileId?: string }): HindsightHit[] {
  const terms = parseQuery(query);
  if (!terms.length || options.limit <= 0) return [];
  const hits: HindsightHit[] = [];
  for (const page of index.pages.values()) {
    if (options.profileId !== undefined && page.profileId !== options.profileId) continue;
    const score = scorePage(page, terms, options.now);
    if (score > 0) hits.push({ page, score, snippet: "" });
  }
  hits.sort((a, b) => b.score - a.score || b.page.visitedAt - a.page.visitedAt);
  return hits.slice(0, options.limit).map((hit) => ({ ...hit, snippet: snippetOf(hit.page, terms) }));
}
