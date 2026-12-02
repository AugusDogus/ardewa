import { blockedError, blockedNodes, changeKey, DETAILS_PAGE, detailNodes, GITHUB_DETAILS_QUERY, GITHUB_DIRECT_QUERY, GITHUB_SEARCH_QUERY, GITHUB_SEARCHES, GITHUB_STATE_QUERY, listingOf, prItem, sectioned, VIEWER_QUERY, withStacks, type DetailsResponse, type GithubResponse, type ListedPR, type Listing, type RateLimitInfo, type SearchResponse } from "./github";
import { createGithubLimits, graphqlRateLimited, retryAtFromHeaders, type GithubLimits, type HeaderReader } from "./githubLimits";
import { LiveError, type CompletionState, type LiveFolder, type LiveItem, type PullRequestSection } from "./types";
import { consentToken, type ConsentToken } from "../telemetry/choice";
import { noteLiveGithubBlocked, noteLiveGithubDetails, noteLiveGithubRequest } from "../telemetry/liveGithub";

export const LIST_SHARED_MS = 30_000;
export const DETAILS_FRESH_MS = 10 * 60_000;
export const PENDING_FRESH_MS = 60_000;

type GraphqlPayload = { query: string; variables: Record<string, unknown> };
type GithubSend = (scope: string, payload: GraphqlPayload, onHeaders: (headers: HeaderReader) => void, consent?: ConsentToken | null, interactive?: boolean) => Promise<unknown>;

type Reply = { data?: { rateLimit?: RateLimitInfo | null } | null; errors?: { type?: string; message: string }[] };
type Listed = Listing & { keys: Map<string, string | null>; blocked: LiveError | null };
type Searches = { authored: SearchResponse; review: SearchResponse; direct: SearchResponse };
type Detail = {
  key: string | null;
  at: number;
  item: LiveItem | null;
  bySection: Partial<Record<PullRequestSection, LiveItem>>;
  stacked: { from: LiveItem; item: LiveItem } | null;
};
type Account = {
  scope: string;
  list: { at: number; done: boolean; interactive: boolean; promise: Promise<Listed> } | null;
  details: Map<string, Detail>;
  pending: Map<string, { interactive: boolean; promise: Promise<void> }>;
  blocked: LiveError | null;
};

const sameJson = (a: unknown, b: unknown) => a === b || JSON.stringify(a) === JSON.stringify(b);
const heldForManual = (error: unknown) => error instanceof LiveError && "held" in error && !!error.held;

const unsettled = (item: LiveItem | null) => !!item?.pr?.checks.some((c) => c.state === "pending" || c.state === "queued");

function toListed({ authored, review, direct }: Searches, consent: ConsentToken | null): Listed {
  const nodes = (res: SearchResponse) => ({ nodes: res.data?.search.nodes ?? [] });
  const json: GithubResponse = { data: { authored: nodes(authored), review: nodes(review), direct: nodes(direct) } };
  const keys = new Map<string, string | null>();
  for (const n of [...json.data!.authored.nodes, ...json.data!.review.nodes]) if (n && "id" in n && n.id && !keys.has(n.id)) keys.set(n.id, changeKey(n as ListedPR));
  const blocked = blockedError([authored, review, direct].flatMap((res) => blockedNodes(res.errors)));
  if (blocked) noteLiveGithubBlocked(consent);
  return { ...listingOf(json), keys, blocked };
}

export function createGithubClient(send: GithubSend, clock: () => number = Date.now, limits: GithubLimits = createGithubLimits(clock), backgroundHold?: (scope: string) => LiveError | null) {
  let current: Account | null = null;

  const account = (scope: string): Account => {
    if (current?.scope === scope) return current;
    if (current) limits.forget(current.scope);
    return (current = { scope, list: null, details: new Map(), pending: new Map(), blocked: null });
  };

  async function graphql<T extends Reply>(scope: string, interactive: boolean, query: string, variables: Record<string, unknown>, consent?: ConsentToken | null): Promise<T> {
    return limits.withSlot(async () => {
      const preHold = !interactive ? backgroundHold?.(scope) : null;
      if (preHold || limits.blockedUntil(scope, interactive) !== null) {
        noteLiveGithubRequest("held");
        throw preHold ?? Object.assign(new LiveError("rateLimited", "Waiting for the GitHub rate limit to reset"), { held: true });
      }
      let headers: HeaderReader | null = null;
      const limited = () => {
        noteLiveGithubRequest("rateLimited");
        limits.rateLimited(scope, retryAtFromHeaders(headers, clock()));
        return new LiveError("rateLimited", "Rate Limit Exceeded");
      };
      noteLiveGithubRequest("sent");
      let json: T;
      try {
        json = (await send(
          scope,
          { query, variables },
          (h) => {
            headers = h;
            limits.observe(scope, h);
          },
          consent,
          interactive,
        )) as T;
      } catch (error) {
        throw error instanceof LiveError && error.kind === "rateLimited" && !("held" in error && error.held) && !("oauth" in error && error.oauth) ? limited() : error;
      }
      limits.observeBody(scope, json.data?.rateLimit);
      if (graphqlRateLimited(json.errors, headers)) throw limited();
      limits.succeeded(scope);
      const error = json.errors?.[0];
      if (error && !json.data) throw new LiveError("other", "GitHub couldn't answer that request");
      return json;
    });
  }

  function list(a: Account, interactive: boolean, consent: ConsentToken | null): Promise<Listed> {
    const shared = a.list;
    if (shared && (!shared.done || (!interactive && clock() - shared.at < LIST_SHARED_MS))) {
      return interactive && !shared.done && !shared.interactive
        ? shared.promise.catch((error) => (heldForManual(error) ? list(a, true, consent) : Promise.reject(error)))
        : shared.promise;
    }
    const search = (query: string, q: string) => graphql<SearchResponse & Reply>(a.scope, interactive, query, { q }, consent);
    const searches = Promise.all([search(GITHUB_SEARCH_QUERY, GITHUB_SEARCHES.authored), search(GITHUB_SEARCH_QUERY, GITHUB_SEARCHES.review), search(GITHUB_DIRECT_QUERY, GITHUB_SEARCHES.direct)]);
    const entry = { at: clock(), done: false, interactive, promise: null as unknown as Promise<Listed> };
    entry.promise = searches
      .then(([authored, review, direct]) => {
        const listed = toListed({ authored, review, direct }, consent);
        entry.done = true;
        entry.at = clock();
        a.blocked = listed.blocked;
        for (const id of a.details.keys()) if (!listed.keys.has(id)) a.details.delete(id);
        return listed;
      })
      .catch((error) => {
        if (a.list === entry) a.list = null;
        throw error;
      });
    a.list = entry;
    return entry.promise;
  }

  function readPage(a: Account, interactive: boolean, listed: Listed, ids: string[], consent: ConsentToken | null): Promise<void> {
    const page = () => graphql<DetailsResponse & Reply>(a.scope, interactive, GITHUB_DETAILS_QUERY, { ids }, consent).then((res) => detailNodes(ids, res));
    const retried = page().catch((error: unknown) => (error instanceof LiveError && (error.kind === "other" || error.kind === "network") ? page() : Promise.reject(error)));
    const entry = { interactive, promise: null as unknown as Promise<void> };
    const settle = () => {
      for (const id of ids) if (a.pending.get(id) === entry) a.pending.delete(id);
    };
    entry.promise = retried
      .then((nodes) => {
        const at = clock();
        const byId = new Map(nodes.map((n) => [n.id, n]));
        for (const id of ids) {
          const node = byId.get(id);
          const item = node && node.state === "OPEN" ? prItem(node) : null;
          const previous = a.details.get(id);
          const key = listed.keys.get(id) ?? null;
          if (previous && sameJson(previous.item, item)) a.details.set(id, { ...previous, key, at });
          else a.details.set(id, { key, at, item, bySection: {}, stacked: null });
        }
      })
      .finally(settle);
    for (const id of ids) a.pending.set(id, entry);
    return entry.promise;
  }

  async function ensureDetails(a: Account, interactive: boolean, listed: Listed, ids: string[], consent: ConsentToken | null) {
    const now = clock();
    const stale: string[] = [];
    const waits = new Set<Promise<void>>();
    const bgPending = new Map<Promise<void>, string[]>();
    let joined = 0;
    for (const id of ids) {
      const detail = a.details.get(id);
      const key = listed.keys.get(id) ?? null;
      if (detail && key !== null && detail.key === key && now - detail.at < (unsettled(detail.item) ? PENDING_FRESH_MS : DETAILS_FRESH_MS)) continue;
      const pending = a.pending.get(id);
      if (pending) {
        joined++;
        if (interactive && !pending.interactive) {
          const group = bgPending.get(pending.promise) ?? [];
          group.push(id);
          bgPending.set(pending.promise, group);
        } else waits.add(pending.promise);
      } else stale.push(id);
    }
    for (const [promise, retryIds] of bgPending) {
      waits.add(promise.catch((error) => (heldForManual(error) ? ensureDetails(a, true, listed, retryIds, consent) : Promise.reject(error))));
    }
    for (let i = 0; i < stale.length; i += DETAILS_PAGE) waits.add(readPage(a, interactive, listed, stale.slice(i, i + DETAILS_PAGE), consent));
    noteLiveGithubDetails(stale.length, ids.length - stale.length - joined);
    await Promise.all(waits);
  }

  function itemsFor(a: Account, listed: Listed, filters: LiveFolder["filters"]): LiveItem[] {
    const items: LiveItem[] = [];
    for (const { id, section } of sectioned(listed, filters)) {
      const detail = a.details.get(id);
      if (!detail?.item) continue;
      items.push((detail.bySection[section] ??= { ...detail.item, section }));
    }
    const stacked = withStacks(items);
    for (let i = 0; i < stacked.length; i++) {
      const from = items[i]!;
      const out = stacked[i]!;
      if (out === from) continue;
      const detail = a.details.get(from.id.slice("github:".length));
      if (!detail) continue;
      const memo = detail.stacked;
      if (memo && memo.from === from && sameJson(memo.item.pr?.stack, out.pr?.stack)) stacked[i] = memo.item;
      else detail.stacked = { from, item: out };
    }
    return stacked;
  }

  async function fetchFolder(scope: string, folder: LiveFolder, interactive: boolean, consent?: ConsentToken | null): Promise<LiveItem[]> {
    const token = consent === undefined ? consentToken() : consent;
    const a = account(scope);
    const listed = await list(a, interactive, token);
    await ensureDetails(a, interactive, listed, sectioned(listed, folder.filters).map((s) => s.id), token);
    return itemsFor(a, listed, folder.filters);
  }

  async function resolveGone(scope: string, items: LiveItem[], interactive: boolean, consent?: ConsentToken | null): Promise<Record<string, CompletionState>> {
    const token = consent === undefined ? consentToken() : consent;
    const byId = new Map(items.filter((it) => it.source === "github").map((it) => [it.id.slice("github:".length), it]));
    if (!byId.size) return {};
    account(scope);
    const json = await graphql<{ data?: { nodes: ({ id: string; state: string } | null)[] } } & Reply>(scope, interactive, GITHUB_STATE_QUERY, { ids: [...byId.keys()] }, token);
    const out: Record<string, CompletionState> = {};
    for (const n of json.data?.nodes ?? []) {
      const item = n && byId.get(n.id);
      if (!n || !item) continue;
      if (n.state === "MERGED") out[item.id] = "merged";
      else if (n.state === "CLOSED") out[item.id] = "closed";
      else if (item.section === "review" || item.section === "team") out[item.id] = "reviewed";
    }
    return out;
  }

  async function viewer(scope: string) {
    const json = await graphql<{ data?: { viewer: { login: string; name: string | null; avatarUrl: string } } } & Reply>(scope, true, VIEWER_QUERY, {});
    return json.data?.viewer ?? null;
  }

  const blockedUntil = (scope: string, interactive: boolean) => limits.blockedUntil(scope, interactive);
  const pausedUntil = () => (current ? limits.blockedUntil(current.scope, false) : null);
  const forget = () => { if (current) { limits.forget(current.scope); current = null; } };
  const warning = () => current?.blocked ?? null;

  return { fetchFolder, resolveGone, viewer, blockedUntil, pausedUntil, forget, warning };
}

