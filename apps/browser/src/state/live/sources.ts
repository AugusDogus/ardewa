import { CONFLUENCE_CQL, DRIVE_QUERY, mapBitbucket, mapConfluence, mapDrive, mapNotion, NOTION_SEARCH_BODY, type BitbucketPR, type BitbucketStatuses, type ConfluenceSearch, type DriveFiles, type NotionSearch, type NotionUsers } from "./documents";
import { createGithubClient } from "./githubClient";
import { isRateLimitReply, nextPause } from "./githubLimits";
import { asSecret, sameSecret } from "@ardia/core";
import { basic, bearer, deleteSecret, endpoints, form, githubTokensOf, googleTokensOf, readSecret, request, requestJsonStatus, setSecret as keychainSaveToken, storedGithubTokens, storedGoogleTokens, type GithubTokens, type GoogleTokens, type LiveToken } from "./net";
import { live, setAccount, updateConfig } from "./store";
import { LiveError, type CompletionState, type LiveAccount, type LiveFolder, type LiveItem, type LiveSourceId } from "./types";
import { symbolIcon } from "../../lib/customIcon";
import { consentToken, type ConsentToken } from "../telemetry/choice";
import { noteLiveGithubKeychainUnreadable, noteLiveGithubRefresh } from "../telemetry/liveGithub";

export type LiveSource = {
  id: LiveSourceId;
  name: string;
  kind: LiveFolder["kind"];
  site: string;
  fetch(folder: LiveFolder, options?: FetchOptions): Promise<LiveItem[]>;
  resolveGone?(items: LiveItem[], options?: FetchOptions): Promise<Record<string, CompletionState>>;
  pausedUntil?(): number | null;
  warning?(): LiveError | null;
};

type FetchOptions = { interactive?: boolean; consent?: ConsentToken | null; githubGeneration?: number };

async function secret(source: LiveSourceId): Promise<LiveToken> {
  const read = await readSecret(source);
  if (read.status === "error") throw new LiveError("other", "The Keychain couldn't be read");
  if (read.status === "missing") throw new LiveError(live().accounts[source] ? "signedOut" : "notConfigured", "Not signed in");
  return read.value;
}

type GithubAccount = { scope: string; token: LiveToken; generation: number | null; busy: number };
type UnsavedGithub = { generation: number; tokens: GithubTokens; replaced: LiveToken[]; consent: ConsentToken | null };

const githubAccounts = new Map<string, GithubAccount>();
let githubAccountCount = 0;
let githubGeneration = 0;
let githubConnectSeq = 0;
let lastGithubConnectSeq = 0;
let keptGithub: { scope: string; generation: number } | null = null;
let unsavedGithub: UnsavedGithub | null = null;
let githubRenewPause: { attempt: number; until: number } | null = null;
let githubKeychainChain: Promise<unknown> = Promise.resolve();

function withGithubKeychain<T>(run: () => Promise<T>): Promise<T> {
  const next = githubKeychainChain.then(run, run);
  githubKeychainChain = next.then(() => undefined, () => undefined);
  return next;
}
function ensureGithubGeneration(generation: number) {
  if (generation !== githubGeneration) throw new LiveError("signedOut", "Not signed in");
}
function releaseGithubAccounts() {
  if (keptGithub && keptGithub.generation !== githubGeneration) keptGithub = null;
  for (const [scope, account] of githubAccounts) if (!account.busy && scope !== keptGithub?.scope) githubAccounts.delete(scope);
}
function forgetGithubAccounts() {
  githubGeneration++;
  unsavedGithub = null;
  githubRenewPause = null;
  refusedRefresh = null;
  githubClient.forget();
  releaseGithubAccounts();
}
const noteRenewRateLimit = (headers: Headers) => { githubRenewPause = nextPause(githubRenewPause, headers, Date.now()); };
const PERMANENT_REFRESH_ERRORS = new Set(["bad_refresh_token", "invalid_grant", "incorrect_client_credentials", "access_denied", "unauthorized_client", "invalid_client", "invalid_request", "unsupported_grant_type"]);
const RENEW_BEFORE_EXPIRY_MS = 60_000;
const formPost = <T>(url: string, fields: Parameters<typeof form>[0]) => request<T>(url, { method: "POST", headers: { "Content-Type": "application/x-www-form-urlencoded" }, body: form(fields) });
async function storedGithubSignIn(consent: ConsentToken | null, expectedGeneration?: number): Promise<GithubTokens> {
  await githubKeychainChain;
  if (expectedGeneration !== undefined) ensureGithubGeneration(expectedGeneration);
  const read = await readSecret("github");
  if (read.status === "error") { noteLiveGithubKeychainUnreadable(consent); throw new LiveError("other", "The Keychain couldn't be read"); }
  if (read.status === "missing") throw new LiveError(live().accounts.github ? "signedOut" : "notConfigured", "Not signed in");
  return githubTokensOf(read.value);
}
const expiresSoon = (tokens: GithubTokens) => tokens.expires_at !== null && tokens.expires_at <= Date.now() + RENEW_BEFORE_EXPIRY_MS;
const textOf = (value: unknown) => (typeof value === "string" && value ? value : null);
const expiryOf = (seconds: unknown) => (typeof seconds === "number" && Number.isFinite(seconds) && seconds > 0 ? Date.now() + seconds * 1000 : null);
function adoptGithubToken(renewed: LiveToken, ...replaced: LiveToken[]) { for (const account of githubAccounts.values()) if (account.generation !== null && replaced.some((old) => sameSecret(account.token, old))) account.token = renewed; }

let renewing: { generation: number; interactive: boolean; promise: Promise<GithubTokens | null> } | null = null;
let refusedRefresh: { generation: number; token: LiveToken } | null = null;
const pausedRenewError = () => Object.assign(new LiveError("rateLimited", "Waiting for the GitHub rate limit to reset", 429), { held: true });
const pausedRefusedError = () => Object.assign(new LiveError("signedOut", "GitHub didn't renew the sign-in"), { held: true });
const isPausedRenewError = (error: unknown) => error instanceof LiveError && "held" in error && !!error.held;
function renewGithub(failed: LiveToken | null, generation: number, consent: ConsentToken | null, interactive: boolean): Promise<GithubTokens | null> {
  if (generation !== githubGeneration) return Promise.reject(new LiveError("signedOut", "Not signed in"));
  if (!interactive && githubPausedUntil() !== null) return Promise.reject(pausedRenewError());
  if (renewing && renewing.generation === generation) {
    if (interactive) renewing.interactive = true;
    return interactive ? renewing.promise.catch((error) => (isPausedRenewError(error) ? renewGithub(failed, generation, consent, true) : Promise.reject(error))) : renewing.promise;
  }
  const entry = { generation, interactive, promise: null as unknown as Promise<GithubTokens | null> };
  entry.promise = renewStoredGithub(failed, generation, consent, () => entry.interactive).finally(() => void (renewing === entry && (renewing = null)));
  return (renewing = entry).promise;
}

function saveUnsavedGithub(unsaved: UnsavedGithub): Promise<GithubTokens> {
  return withGithubKeychain(async () => {
    ensureGithubGeneration(unsaved.generation);
    await setSecret("github", storedGithubTokens(unsaved.tokens));
    ensureGithubGeneration(unsaved.generation);
    if (unsavedGithub === unsaved) unsavedGithub = null;
    adoptGithubToken(unsaved.tokens.access_token, ...unsaved.replaced);
    noteLiveGithubRefresh("renewed", unsaved.consent);
    return unsaved.tokens;
  });
}

async function renewStoredGithub(failed: LiveToken | null, generation: number, consent: ConsentToken | null, isInteractive: () => boolean): Promise<GithubTokens | null> {
  if (unsavedGithub?.generation === generation) {
    const saved = await saveUnsavedGithub(unsavedGithub);
    if (failed) adoptGithubToken(saved.access_token, failed);
    if ((!failed || !sameSecret(saved.access_token, failed)) && !expiresSoon(saved)) return saved;
  }
  const stored = await storedGithubSignIn(consent, generation);
  ensureGithubGeneration(generation);
  if (failed && !sameSecret(stored.access_token, failed) && !expiresSoon(stored)) {
    adoptGithubToken(stored.access_token, failed);
    return stored;
  }
  const clientId = stored.client_id ?? live().config.githubClientId;
  if (!stored.refresh_token || !clientId) return null;
  if (!isInteractive() && refusedRefresh?.generation === generation && sameSecret(refusedRefresh.token, stored.refresh_token)) throw pausedRefusedError();
  if (!isInteractive() && githubPausedUntil() !== null) throw pausedRenewError();
  const reply = await requestJsonStatus(`${endpoints.githubWeb}/login/oauth/access_token`, { method: "POST", headers: { "Content-Type": "application/x-www-form-urlencoded" }, body: form({ client_id: clientId, grant_type: "refresh_token", refresh_token: stored.refresh_token }) });
  const json = reply.body && typeof reply.body === "object" ? (reply.body as { access_token?: unknown; refresh_token?: unknown; expires_in?: unknown; error?: unknown; error_description?: unknown; message?: unknown }) : null;
  const access = reply.ok && json ? textOf(json.access_token) : null;
  if (!access) {
    ensureGithubGeneration(generation);
    const errorCode = json ? textOf(json.error) : null;
    if (isRateLimitReply(reply.status, reply.headers, textOf(json?.message), textOf(json?.error_description), typeof reply.body === "string" ? reply.body : null)) {
      noteRenewRateLimit(reply.headers);
      throw Object.assign(new LiveError("rateLimited", "Rate Limit Exceeded", reply.status), { oauth: true });
    }
    if (errorCode && PERMANENT_REFRESH_ERRORS.has(errorCode)) { refusedRefresh = { generation, token: stored.refresh_token }; noteLiveGithubRefresh("refused", consent); throw new LiveError("signedOut", "GitHub didn't renew the sign-in"); }
    throw new LiveError("other", errorCode ? "GitHub couldn't renew the sign-in right now" : reply.ok ? "The server's answer couldn't be read" : `The server answered ${reply.status}`, reply.status);
  }
  ensureGithubGeneration(generation);
  githubRenewPause = null;
  refusedRefresh = null;
  const rotated = textOf(json!.refresh_token);
  const renewed: GithubTokens = { access_token: asSecret("oauthToken", access), refresh_token: rotated ? asSecret("oauthToken", rotated) : stored.refresh_token, expires_at: expiryOf(json!.expires_in), client_id: clientId };
  const unsaved: UnsavedGithub = { generation, tokens: renewed, replaced: failed ? [stored.access_token, failed] : [stored.access_token], consent };
  unsavedGithub = unsaved;
  return saveUnsavedGithub(unsaved);
}

async function withStoredGithubAccount<T>(consent: ConsentToken | null, interactive: boolean, expectedGeneration: number | undefined, run: (scope: string, consent: ConsentToken | null) => Promise<T>): Promise<T> {
  const generation = expectedGeneration ?? githubGeneration;
  ensureGithubGeneration(generation);
  if (!interactive && githubRenewPause && githubRenewPause.until > Date.now()) throw pausedRenewError();
  let tokens = unsavedGithub?.generation === generation ? (await renewGithub(null, generation, consent, interactive)) ?? (await storedGithubSignIn(consent, generation)) : await storedGithubSignIn(consent, generation);
  ensureGithubGeneration(generation);
  if (!interactive && tokens.refresh_token && refusedRefresh?.generation === generation && sameSecret(refusedRefresh.token, tokens.refresh_token)) throw pausedRefusedError();
  if (expiresSoon(tokens)) { tokens = (await renewGithub(tokens.access_token, generation, consent, interactive)) ?? tokens; ensureGithubGeneration(generation); }
  return withGithubAccount(tokens.access_token, generation, (scope) => run(scope, consent));
}
async function withGithubAccount<T>(token: LiveToken, storedGeneration: number | null, run: (scope: string) => Promise<T>): Promise<T> {
  let account = storedGeneration !== null ? [...githubAccounts.values()].find((a) => a.generation === storedGeneration && sameSecret(a.token, token)) : undefined;
  if (!account) { account = { scope: `github-account-${++githubAccountCount}`, token, generation: storedGeneration, busy: 0 }; githubAccounts.set(account.scope, account); }
  if (storedGeneration === githubGeneration) keptGithub = { scope: account.scope, generation: storedGeneration };
  account.busy++;
  try { return await run(account.scope); } finally { account.busy--; releaseGithubAccounts(); }
}
async function setSecret(source: LiveSourceId, token: LiveToken) {
  if ((await keychainSaveToken(source, token)) === false) throw new LiveError("other", "The Keychain didn't save the sign-in");
}
function githubToken(scope: string): LiveToken {
  const token = githubAccounts.get(scope)?.token;
  if (!token) throw new LiveError("signedOut", "Not signed in");
  return token;
}

export function githubAccountsHeld() { return githubAccounts.size; }
export const githubAccountGeneration = () => githubGeneration;

const backgroundGithubHold = (generation: number | null): LiveError | null =>
  generation === null ? null : githubRenewPause && githubRenewPause.until > Date.now() ? pausedRenewError() : refusedRefresh?.generation === generation ? pausedRefusedError() : null;

const githubClient = createGithubClient(async (scope, payload, onHeaders, consent, interactive) => {
  const activeConsent = consent ?? null;
  const attempt = (token: LiveToken) =>
    request<unknown>(endpoints.githubGraphql, { method: "POST", headers: { Authorization: bearer(token), "Content-Type": "application/json" }, body: JSON.stringify(payload) }, onHeaders);
  const sent = githubToken(scope);
  const startAccount = githubAccounts.get(scope);
  if (startAccount && startAccount.generation !== null && startAccount.generation !== githubGeneration) throw new LiveError("signedOut", "Not signed in");
  try {
    return await attempt(sent);
  } catch (error) {
    const account = githubAccounts.get(scope);
    if (!(error instanceof LiveError) || error.kind !== "signedOut" || error.status !== 401 || !account || account.generation !== githubGeneration) throw error;
    const renewedTokens = sameSecret(account.token, sent) ? await renewGithub(sent, account.generation, activeConsent, interactive ?? true) : null;
    if (account.generation !== githubGeneration) throw error;
    if (renewedTokens) adoptGithubToken(renewedTokens.access_token, sent);
    const renewed = githubToken(scope);
    if (sameSecret(renewed, sent)) throw error;
    const isInteractive = interactive ?? true;
    const held = !isInteractive ? backgroundGithubHold(account.generation) : null;
    if (held) throw held;
    if (githubClient.blockedUntil(scope, isInteractive) !== null || (!isInteractive && githubPausedUntil() !== null)) throw pausedRenewError();
    const out = await attempt(renewed);
    if (account.generation !== githubGeneration) throw error;
    return out;
  }
}, undefined, undefined, (scope) => backgroundGithubHold(githubAccounts.get(scope)?.generation ?? null));

const githubPausedUntil = () => { const until = Math.max(githubClient.pausedUntil() ?? 0, githubRenewPause?.until ?? 0); return until > Date.now() ? until : null; };
const github: LiveSource = {
  id: "github", name: "GitHub", kind: "pullRequests", site: "https://github.com",
  async fetch(folder, options) {
    const consent = options?.consent !== undefined ? options.consent : consentToken();
    return withStoredGithubAccount(consent, !!options?.interactive, options?.githubGeneration, (scope, c) => githubClient.fetchFolder(scope, folder, !!options?.interactive, c));
  },
  async resolveGone(items, options) {
    if (!items.some((it) => it.source === "github")) return {};
    const consent = options?.consent !== undefined ? options.consent : consentToken();
    return withStoredGithubAccount(consent, !!options?.interactive, options?.githubGeneration, (scope, c) => githubClient.resolveGone(scope, items, !!options?.interactive, c));
  },
  pausedUntil: githubPausedUntil,
  warning: () => githubClient.warning(),
};
const BITBUCKET_STATE_BATCH = 10;
const bitbucketAuth = async () => basic(live().config.bitbucketUser, await secret("bitbucket"));
const bitbucket: LiveSource = {
  id: "bitbucket", name: "Bitbucket", kind: "pullRequests", site: "https://bitbucket.org",
  async fetch(folder) {
    if (!folder.filters.authored) return [];
    const auth = await bitbucketAuth();
    const me = live().accounts.bitbucket;
    if (!me) throw new LiveError("signedOut", "Not signed in");
    const page = await request<{ values: BitbucketPR[] }>(`${endpoints.bitbucket}/pullrequests/${encodeURIComponent(me.login)}?state=OPEN&pagelen=50`, { headers: { Authorization: auth } });
    return Promise.all(
      page.values.map(async (pr) => {
        const repo = pr.destination.repository.full_name;
        const statuses = await request<BitbucketStatuses>(`${endpoints.bitbucket}/repositories/${repo}/pullrequests/${pr.id}/statuses?pagelen=50`, { headers: { Authorization: auth } }).catch(() => null);
        return mapBitbucket(pr, statuses);
      }),
    );
  },
  async resolveGone(items) {
    const auth = await bitbucketAuth();
    const out: Record<string, CompletionState> = {};
    const prs = items.flatMap((it) => (it.pr ? [{ id: it.id, repo: it.pr.repo, number: it.pr.number }] : []));
    for (let i = 0; i < prs.length; i += BITBUCKET_STATE_BATCH) {
      await Promise.all(prs.slice(i, i + BITBUCKET_STATE_BATCH).map(async ({ id, repo, number }) => {
        const pr = await request<{ state: string }>(`${endpoints.bitbucket}/repositories/${repo}/pullrequests/${number}`, { headers: { Authorization: auth } }).catch(() => null);
        if (pr?.state === "MERGED") out[id] = "merged";
        else if (pr?.state === "DECLINED" || pr?.state === "SUPERSEDED") out[id] = "closed";
      }));
    }
    return out;
  },
};
const notionHeaders = (token: LiveToken) => ({ Authorization: bearer(token), "Notion-Version": "2022-06-28", "Content-Type": "application/json" });
const notion: LiveSource = {
  id: "notion", name: "Notion", kind: "documents", site: "https://www.notion.so",
  async fetch() {
    const token = await secret("notion");
    const [pages, users] = await Promise.all([
      request<NotionSearch>(`${endpoints.notion}/search`, { method: "POST", headers: notionHeaders(token), body: JSON.stringify(NOTION_SEARCH_BODY) }),
      request<NotionUsers>(`${endpoints.notion}/users?page_size=100`, { headers: notionHeaders(token) }).catch(() => null),
    ]);
    return mapNotion(pages, users, live().accounts.notion?.name ?? null);
  },
};

const confluence: LiveSource = {
  id: "confluence", name: "Confluence", kind: "documents", site: "https://www.atlassian.com",
  async fetch() {
    const { confluenceSite, confluenceEmail } = live().config;
    if (!confluenceSite) throw new LiveError("notConfigured", "No Confluence site");
    const auth = basic(confluenceEmail, await secret("confluence"));
    const url = `${endpoints.confluence(confluenceSite)}/wiki/rest/api/content/search?limit=30&expand=space,history.lastUpdated&cql=${encodeURIComponent(CONFLUENCE_CQL)}`;
    return mapConfluence(await request<ConfluenceSearch>(url, { headers: { Authorization: auth } }), confluenceSite);
  },
};
async function googleAccessToken(): Promise<LiveToken> {
  const stored = googleTokensOf(await secret("gdrive"));
  if (stored.expires_at > Date.now() + 60_000) return stored.access_token;
  const json = await formPost<{ access_token: string; expires_in: number }>(endpoints.googleToken, { client_id: live().config.googleClientId, client_secret: stored.client_secret, refresh_token: stored.refresh_token, grant_type: "refresh_token" });
  const access = asSecret("oauthToken", json.access_token);
  await keychainSaveToken("gdrive", storedGoogleTokens({ ...stored, access_token: access, expires_at: Date.now() + json.expires_in * 1000 }));
  return access;
}
const gdrive: LiveSource = {
  id: "gdrive", name: "Google Drive", kind: "documents", site: "https://drive.google.com",
  async fetch() {
    const token = await googleAccessToken();
    const query = Object.entries(DRIVE_QUERY).map(([k, v]) => `${k}=${encodeURIComponent(v)}`).join("&");
    return mapDrive(await request<DriveFiles>(`${endpoints.drive}/files?${query}`, { headers: { Authorization: bearer(token) } }));
  },
};

export const SOURCES: Record<LiveSourceId, LiveSource> = { github, bitbucket, notion, confluence, gdrive };
const account = (login: string, name: string | null, avatar: string | null): LiveAccount => ({ login, name, avatar, connectedAt: Date.now() });

async function connectGithubTokens(tokens: GithubTokens, seq: number, cancelled?: () => boolean) {
  const ensureActive = () => { if (cancelled?.()) throw new LiveError("signedOut", "Cancelled"); };
  ensureActive();
  const viewer = await withGithubAccount(tokens.access_token, null, (scope) => githubClient.viewer(scope));
  ensureActive();
  if (!viewer) throw new LiveError("signedOut", "GitHub didn't accept the token");
  await withGithubKeychain(async () => {
    ensureActive();
    const previous = await readSecret("github");
    ensureActive();
    await setSecret("github", tokens.refresh_token ? storedGithubTokens(tokens) : tokens.access_token);
    if (cancelled?.()) {
      await (previous.status === "ok" ? keychainSaveToken("github", previous.value) : previous.status === "missing" ? deleteSecret("github") : Promise.resolve());
      throw new LiveError("signedOut", "Cancelled");
    }
    lastGithubConnectSeq = Math.max(lastGithubConnectSeq, seq);
    forgetGithubAccounts();
    setAccount("github", account(viewer.login, viewer.name, viewer.avatarUrl));
  });
}
export const connectGithub = (typed: string) => { const seq = ++githubConnectSeq; return connectGithubTokens({ access_token: asSecret("oauthToken", typed.trim()), refresh_token: null, expires_at: null, client_id: null }, seq, () => seq !== githubConnectSeq); };
export type DeviceFlow = { userCode: string; verificationUri: string; expiresAt: number; done: Promise<void>; cancel(): void };
export const cancelGithubConnect = () => { githubConnectSeq++; };
export async function startGithubDeviceFlow(clientId: string): Promise<DeviceFlow> {
  const seq = ++githubConnectSeq;
  const code = await formPost<{ device_code: string; user_code: string; verification_uri: string; expires_in: number; interval: number }>(`${endpoints.githubWeb}/login/device/code`, { client_id: clientId, scope: "repo read:org" });
  if (seq !== githubConnectSeq) throw new LiveError("signedOut", "Cancelled");
  const deviceCode = asSecret("oauthToken", code.device_code);
  let cancelled = false;
  const isCancelled = () => cancelled || seq !== githubConnectSeq;
  let interval = Math.max(code.interval, 1) * 1000;
  const expiresAt = Date.now() + code.expires_in * 1000;
  const done = (async () => {
    while (!isCancelled() && Date.now() < expiresAt) {
      await new Promise((r) => setTimeout(r, interval));
      if (isCancelled()) break;
      const json = await formPost<{ access_token?: string; refresh_token?: string; expires_in?: number; error?: string; interval?: number }>(`${endpoints.githubWeb}/login/oauth/access_token`, { client_id: clientId, device_code: deviceCode, grant_type: "urn:ietf:params:oauth:grant-type:device_code" });
      if (isCancelled()) break;
      const access = textOf(json.access_token);
      if (access) {
        const refresh = textOf(json.refresh_token);
        return connectGithubTokens({ access_token: asSecret("oauthToken", access), refresh_token: refresh ? asSecret("oauthToken", refresh) : null, expires_at: expiryOf(json.expires_in), client_id: clientId }, seq, isCancelled);
      }
      if (json.error === "slow_down") interval = (json.interval ?? interval / 1000 + 5) * 1000;
      else if (json.error && json.error !== "authorization_pending") throw new LiveError("signedOut", json.error === "access_denied" ? "Access was denied" : "GitHub didn't finish signing in");
    }
    throw new LiveError("signedOut", isCancelled() ? "Cancelled" : "The code expired");
  })();
  return { userCode: code.user_code, verificationUri: code.verification_uri, expiresAt, done, cancel: () => (cancelled = true) };
}

export async function connectBitbucket(user: string, typed: string) {
  const token = asSecret("apiToken", typed.trim());
  const me = await request<{ account_id: string; display_name: string; links?: { avatar?: { href: string } } }>(`${endpoints.bitbucket}/user`, { headers: { Authorization: basic(user.trim(), token) } });
  await setSecret("bitbucket", token);
  updateConfig({ bitbucketUser: user.trim() });
  setAccount("bitbucket", account(me.account_id, me.display_name, me.links?.avatar?.href ?? null));
}

export async function connectNotion(typed: string) {
  const token = asSecret("apiToken", typed.trim());
  const me = await request<{ name?: string; bot?: { workspace_name?: string } }>(`${endpoints.notion}/users/me`, { headers: notionHeaders(token) });
  await setSecret("notion", token);
  setAccount("notion", account(me.bot?.workspace_name ?? me.name ?? "Notion", me.bot?.workspace_name ?? null, null));
}

export async function connectConfluence(site: string, email: string, typed: string) {
  const token = asSecret("apiToken", typed.trim());
  const base = site.trim().replace(/\/+$/, "").replace(/^(?!https?:\/\/)/, "https://");
  const me = await request<{ accountId: string; displayName: string }>(`${endpoints.confluence(base)}/wiki/rest/api/user/current`, { headers: { Authorization: basic(email.trim(), token) } });
  await setSecret("confluence", token);
  updateConfig({ confluenceSite: base, confluenceEmail: email.trim() });
  setAccount("confluence", account(me.accountId, me.displayName, null));
}

export async function connectGoogle(clientId: string, typedClientSecret: string, code: LiveToken, verifier: LiveToken, redirectUri: string) {
  const clientSecret = asSecret("oauthClientSecret", typedClientSecret);
  const json = await formPost<{ access_token: string; refresh_token?: string; expires_in: number }>(endpoints.googleToken, { client_id: clientId, client_secret: clientSecret, code, code_verifier: verifier, grant_type: "authorization_code", redirect_uri: redirectUri });
  if (!json.refresh_token) throw new LiveError("signedOut", "Google didn't return a refresh token");
  const tokens: GoogleTokens = { access_token: asSecret("oauthToken", json.access_token), refresh_token: asSecret("oauthToken", json.refresh_token), expires_at: Date.now() + json.expires_in * 1000, client_secret: clientSecret };
  await setSecret("gdrive", storedGoogleTokens(tokens));
  const about = await request<{ user?: { displayName: string; emailAddress: string; photoLink?: string } }>(`${endpoints.drive}/about?fields=user`, { headers: { Authorization: bearer(tokens.access_token) } }).catch(() => null);
  updateConfig({ googleClientId: clientId });
  setAccount("gdrive", account(about?.user?.emailAddress ?? "Google Drive", about?.user?.displayName ?? null, about?.user?.photoLink ?? null));
}

export async function disconnect(source: LiveSourceId): Promise<boolean> {
  if (source !== "github") {
    if ((await deleteSecret(source)) === false) return false;
    setAccount(source, null);
    return true;
  }
  const disconnectSeq = ++githubConnectSeq;
  return withGithubKeychain(async () => {
    if (lastGithubConnectSeq > disconnectSeq || (await deleteSecret("github")) === false) return false;
    forgetGithubAccounts();
    setAccount("github", null);
    return true;
  });
}
export function liveFolderIcon(folder: LiveFolder): { site: string; icon: string | null } { return { site: SOURCES[folder.sources[0] ?? "github"].site, icon: folder.icon ?? (folder.sources.length > 1 && folder.kind === "documents" ? symbolIcon("doc.text") : null) }; }
