import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

const keychain = new Map();
let unreadable = false;
let saveFails = false;
let deleteFails = false;
let onSet = null;
let onRead = null;
let onDelete = null;
globalThis.acTestNativeModules = {
  ArdiaKeychain: {
    get: async (account) => (unreadable ? null : (keychain.get(account) ?? null)),
    read: async (account) => {
      if (onRead) await onRead(account);
      return unreadable ? { status: "error", reason: "errSecInteractionNotAllowed" } : keychain.has(account) ? { status: "ok", value: keychain.get(account) } : { status: "missing" };
    },
    set: async (account, value) => {
      if (onSet) await onSet(account, value);
      if (saveFails) return false;
      keychain.set(account, value);
      return true;
    },
    delete: async (account) => {
      if (onDelete) await onDelete(account);
      if (deleteFails) return false;
      return keychain.delete(account);
    },
  },
};

const server = { accepted: new Set(), refreshToken: null, issued: 0, refreshCalls: [], graphqlTokens: [], graphqlStatus: null, graphqlHeaders: null, refreshStatus: 200, refuse: false, offline: false, refreshBody: null, onRefresh: null, onDeviceCode: null, onDevicePoll: null, onGraphql: null };

const reply = (status, body, headers) => {
  const text = JSON.stringify(body);
  return { status, ok: status >= 200 && status < 300, headers: new Headers(headers ?? undefined), text: async () => text, json: async () => JSON.parse(text) };
};

function issue() {
  const n = ++server.issued;
  server.accepted.add(`ghu_access${n}`);
  server.refreshToken = `ghr_refresh${n}`;
  return { access_token: `ghu_access${n}`, token_type: "bearer", expires_in: 28800, refresh_token: `ghr_refresh${n}`, refresh_token_expires_in: 15811200 };
}

globalThis.fetch = async (url, init = {}) => {
  const target = String(url);
  if (target.endsWith("/login/device/code")) {
    if (server.onDeviceCode) await server.onDeviceCode();
    return reply(200, { device_code: "device-1", user_code: "ABCD-1234", verification_uri: "https://github.com/login/device", expires_in: 900, interval: 1 });
  }
  if (target.endsWith("/login/oauth/access_token")) {
    const body = new URLSearchParams(String(init.body));
    if (body.get("grant_type") !== "refresh_token") {
      if (server.onDevicePoll) await server.onDevicePoll(body);
      return reply(200, issue());
    }
    server.refreshCalls.push(Object.fromEntries(body));
    if (server.onRefresh) await server.onRefresh(body);
    if (server.offline) throw new TypeError("network down");
    if (server.refreshBody !== null) return reply(server.refreshStatus, server.refreshBody);
    if (server.refuse || body.get("refresh_token") !== server.refreshToken) return reply(200, { error: "bad_refresh_token" });
    return reply(200, issue());
  }
  if (target.endsWith("/graphql")) {
    const token = String(init.headers.Authorization).replace("Bearer ", "");
    server.graphqlTokens.push(token);
    if (server.onGraphql) await server.onGraphql(token);
    if (server.graphqlStatus !== null) return reply(server.graphqlStatus, { message: "Forbidden" }, server.graphqlHeaders);
    if (!server.accepted.has(token)) return reply(401, { message: "Bad credentials" }, server.graphqlHeaders);
    return reply(200, { data: { rateLimit: null, search: { nodes: [] }, viewer: { login: token, name: null, avatarUrl: "" } } }, server.graphqlHeaders);
  }
  throw new Error(`unexpected request to ${target}`);
};

const { SOURCES, cancelGithubConnect, connectGithub, startGithubDeviceFlow, disconnect } = await import("../../../apps/browser/src/state/live/sources.ts");
const { createFolder, live, removeFolder, setAccount } = await import("../../../apps/browser/src/state/live/store.ts");
const { manualRefresh, refreshFolder } = await import("../../../apps/browser/src/state/live/engine.ts");
const { setConsentPeriod } = await import("../../../apps/browser/src/state/telemetry/consentPeriod.ts");
const { takeLiveGithubCounts } = await import("../../../apps/browser/src/state/telemetry/liveGithub.ts");

const folder = { id: "f", profileId: "default", kind: "pullRequests", sources: ["github"], filters: { authored: true, review: true, team: false }, name: "PRs" };
const fetchFolder = () => SOURCES.github.fetch(folder, { interactive: true });
const kindOf = (promise) => promise.then(() => "fetched", (error) => error.kind);

async function signIn() {
  const flow = await startGithubDeviceFlow("Iv1.clientid");
  await flow.done;
}

function seed(tokens) {
  const access = tokens.access_token ?? "ghu_seeded";
  server.accepted.add(access);
  server.refreshToken = tokens.refresh_token ?? null;
  keychain.set("github", JSON.stringify({ client_id: "Iv1.clientid", ...tokens, access_token: access }));
  setAccount("github", { login: "octo", name: null, avatar: null, connectedAt: 1 });
}

afterEach(async () => {
  unreadable = false;
  saveFails = false;
  deleteFails = false;
  onSet = null;
  onRead = null;
  onDelete = null;
  setConsentPeriod(false, null);
  takeLiveGithubCounts();
  await disconnect("github");
  keychain.clear();
  Object.assign(server, { accepted: new Set(), refreshToken: null, issued: 0, refreshCalls: [], graphqlTokens: [], graphqlStatus: null, graphqlHeaders: null, refreshStatus: 200, refuse: false, offline: false, refreshBody: null, onRefresh: null, onDeviceCode: null, onDevicePoll: null, onGraphql: null });
});

test("the device sign-in keeps GitHub's refresh token and the access token's expiry", async () => {
  await signIn();
  const stored = JSON.parse(keychain.get("github"));
  assert.equal(stored.access_token, "ghu_access1");
  assert.equal(stored.refresh_token, "ghr_refresh1", "the refresh token is saved next to the access token");
  assert.ok(stored.expires_at > Date.now() + 7 * 3600_000, "the expiry comes from expires_in");
  assert.equal(stored.client_id, "Iv1.clientid");
});

test("a 401 on an expired access token refreshes it once and the folder keeps updating", async () => {
  await signIn();
  server.accepted.delete("ghu_access1");
  assert.equal(await kindOf(fetchFolder()), "fetched", "the folder updates instead of asking to sign in again");
  assert.equal(server.refreshCalls.length, 1);
  assert.deepEqual(server.refreshCalls[0], { client_id: "Iv1.clientid", grant_type: "refresh_token", refresh_token: "ghr_refresh1" });
  const stored = JSON.parse(keychain.get("github"));
  assert.equal(stored.access_token, "ghu_access2", "the renewed access token is saved");
  assert.equal(stored.refresh_token, "ghr_refresh2", "GitHub's single-use refresh token is replaced by the new one");
  assert.equal(await kindOf(fetchFolder()), "fetched");
  assert.equal(server.refreshCalls.length, 1, "the renewed token is used without another refresh");
});

test("a token inside its last minute is renewed before GitHub refuses it", async () => {
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() + 20_000 });
  assert.equal(await kindOf(fetchFolder()), "fetched");
  assert.equal(server.refreshCalls.length, 1);
  assert.deepEqual([...new Set(server.graphqlTokens)], ["ghu_access1"], "the expired token is never sent");
});

test("folders that renew at the same moment share one refresh", async () => {
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() - 1000 });
  const kinds = await Promise.all([kindOf(fetchFolder()), kindOf(fetchFolder()), kindOf(SOURCES.github.resolveGone([{ source: "github", id: "github:PR_1", section: "authored" }], { interactive: true }))]);
  assert.deepEqual(kinds, ["fetched", "fetched", "fetched"]);
  assert.equal(server.refreshCalls.length, 1, "a refresh token works once, so a second refresh would sign the person out");
});

test("a refresh GitHub refuses signs the person out, and a refresh that can't connect doesn't", async () => {
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() - 1000 });
  server.offline = true;
  assert.equal(await kindOf(fetchFolder()), "network", "no connection is not a sign-out");
  assert.equal(JSON.parse(keychain.get("github")).refresh_token, "ghr_refresh0", "the refresh token is kept to try again");
  server.offline = false;
  server.refuse = true;
  assert.equal(await kindOf(fetchFolder()), "signedOut");
  server.refuse = false;
  assert.equal(await kindOf(fetchFolder()), "fetched", "the stored refresh token still works once GitHub accepts it");
});

test("a Keychain that can't be read is a retryable error, not a sign-out", async () => {
  await signIn();
  unreadable = true;
  assert.equal(await kindOf(fetchFolder()), "other");
  assert.equal(await kindOf(SOURCES.github.resolveGone([{ source: "github", id: "github:PR_1", section: "authored" }], { interactive: true })), "other");
  unreadable = false;
  assert.equal(await kindOf(fetchFolder()), "fetched", "the sign-in is still there once the Keychain reads again");
  assert.equal(server.refreshCalls.length, 0);
});

test("a token with no refresh token, a personal access token or one saved by an older build, signs out on a 401 without a refresh", async () => {
  keychain.set("github", "ghp_personalaccesstoken0123456789");
  setAccount("github", { login: "octo", name: null, avatar: null, connectedAt: 1 });
  assert.equal(await kindOf(fetchFolder()), "signedOut");
  assert.equal(server.refreshCalls.length, 0);
  server.accepted.add("ghp_personalaccesstoken0123456789");
  assert.equal(await kindOf(fetchFolder()), "fetched", "the plain token keeps working while GitHub accepts it");
});

test("a Keychain save failure after rotation keeps the rotated pair in memory and saves it before refreshing again", async () => {
  await signIn();
  server.accepted.delete("ghu_access1");
  saveFails = true;
  assert.equal(await kindOf(fetchFolder()), "other");
  assert.equal(server.refreshCalls.length, 1);
  assert.deepEqual([...new Set(server.graphqlTokens)], ["ghu_access1"], "the unsaved access token is not used before Keychain saves it");
  assert.equal(JSON.parse(keychain.get("github")).refresh_token, "ghr_refresh1");
  assert.equal(await kindOf(fetchFolder()), "other", "a second failure still does not reuse the spent refresh token");
  assert.equal(server.refreshCalls.length, 1);
  saveFails = false;
  assert.equal(await kindOf(fetchFolder()), "fetched", "once Keychain recovers, the pending rotated pair is saved and used");
  assert.equal(server.refreshCalls.length, 1, "no second refresh request is sent");
  const stored = JSON.parse(keychain.get("github"));
  assert.equal(stored.access_token, "ghu_access2");
  assert.equal(stored.refresh_token, "ghr_refresh2");
});

test("an in-flight renewal already writing to Keychain is serialized ahead of a newer connection and cannot overwrite it", async () => {
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() - 1000 });
  let releaseRenewalSave;
  const renewalSaveEntered = new Promise((r) => {
    onSet = (_account, value) => {
      if (value.includes("ghu_access1")) {
        r();
        return new Promise((done) => (releaseRenewalSave = done));
      }
    };
  });
  const renewal = fetchFolder();
  await renewalSaveEntered;
  server.accepted.add("ghp_new_connection_token");
  const reconnect = connectGithub("ghp_new_connection_token");
  for (let i = 0; i < 10; i++) await Promise.resolve();
  assert.equal(keychain.get("github")?.includes("ghp_new_connection_token"), false, "reconnect waits for the pending Keychain write");
  releaseRenewalSave();
  await Promise.all([kindOf(renewal), reconnect]);
  assert.equal(keychain.get("github"), "ghp_new_connection_token", "the newer connection lands last and is preserved");
});

test("failed reconnect or disconnect preserves an unsaved rotated token pair", async () => {
  await signIn();
  server.accepted.delete("ghu_access1");
  saveFails = true;
  assert.equal(await kindOf(fetchFolder()), "other");
  assert.equal(server.refreshCalls.length, 1);

  server.accepted.add("ghp_failed_reconnect");
  assert.equal(await kindOf(connectGithub("ghp_failed_reconnect")), "other");
  deleteFails = true;
  assert.equal(await disconnect("github"), false);

  saveFails = false;
  deleteFails = false;
  assert.equal(await kindOf(fetchFolder()), "fetched", "the pending rotated pair survived failed reconnect and disconnect");
  assert.equal(server.refreshCalls.length, 1, "no second refresh was sent");
  assert.equal(JSON.parse(keychain.get("github")).refresh_token, "ghr_refresh2");
});

test("generic 403 responses and malformed refresh payloads do not rotate or discard credentials", async () => {
  await signIn();
  server.graphqlStatus = 403;
  assert.equal(await kindOf(fetchFolder()), "signedOut");
  assert.equal(server.refreshCalls.length, 0, "a 403 never triggers token refresh");
  server.graphqlStatus = null;

  server.accepted.delete("ghu_access1");
  server.refreshBody = {};
  assert.equal(await kindOf(fetchFolder()), "other", "an empty 200 refresh reply is retryable, not a sign-out");
  server.refreshBody = { error: "temporarily_unavailable" };
  assert.equal(await kindOf(fetchFolder()), "other", "a transient OAuth error is retryable, not a permanent refusal");
  server.refreshStatus = 401;
  server.refreshBody = { message: "Unauthorized" };
  assert.equal(await kindOf(fetchFolder()), "other", "a bare 401 without an OAuth refusal code is retryable");
  setConsentPeriod(true, "epoch-400-refusal");
  takeLiveGithubCounts();
  server.refreshStatus = 400;
  server.refreshBody = { error: "invalid_grant" };
  assert.equal(await kindOf(fetchFolder()), "signedOut", "HTTP 400 with invalid_grant is a permanent refusal");
  assert.equal(takeLiveGithubCounts().live_github_refreshes_refused, 1);
  server.refreshStatus = 200;
  server.refreshBody = null;
  assert.equal(await kindOf(fetchFolder()), "fetched", "once GitHub answers normally the refresh succeeds");
});

test("manual sign-in with an expired access token never renews through a cached or concurrent renewable account", async () => {
  seed({ access_token: "ghu_expired", refresh_token: "ghr_refresh0", expires_at: Date.now() + 7 * 3600_000 });
  server.accepted.delete("ghu_expired");
  let releaseViewer;
  let viewerCalls = 0;
  const viewerEntered = new Promise((r) => {
    server.onGraphql = (token) => {
      if (token !== "ghu_expired") return;
      if (++viewerCalls === 1) {
        r();
        return new Promise((done) => (releaseViewer = done));
      }
    };
  });
  const manual = connectGithub("ghu_expired");
  await viewerEntered;
  const concurrent = fetchFolder();
  assert.equal(await kindOf(concurrent), "fetched", "the folder fetch renews the stored pair");
  releaseViewer();
  assert.equal(await kindOf(manual), "signedOut", "the concurrent folder fetch never promotes candidate validation to renewable");
  assert.equal(JSON.parse(keychain.get("github")).refresh_token, "ghr_refresh1", "the rotated renewable pair stays intact");
});

test("cancelling a device flow while a poll or viewer request is in flight never saves credentials or overwrites a newer sign-in", async () => {
  let releasePoll;
  const pollEntered = new Promise((r) => {
    server.onDevicePoll = () => {
      r();
      return new Promise((done) => (releasePoll = done));
    };
  });
  const flow = await startGithubDeviceFlow("Iv1.clientid");
  await pollEntered;
  flow.cancel();
  releasePoll();
  assert.equal(await kindOf(flow.done), "signedOut");
  assert.equal(keychain.has("github"), false);
  server.onDevicePoll = null;

  let releaseViewer;
  const viewerEntered = new Promise((r) => {
    server.onGraphql = (token) => {
      if (token !== "ghu_access2") return;
      r();
      return new Promise((done) => (releaseViewer = done));
    };
  });
  const flow2 = await startGithubDeviceFlow("Iv1.clientid");
  await viewerEntered;
  flow2.cancel();
  server.accepted.add("ghp_newer");
  await connectGithub("ghp_newer");
  releaseViewer();
  assert.equal(await kindOf(flow2.done), "signedOut");
  assert.equal(keychain.get("github"), "ghp_newer", "a cancelled flow finishing viewer never overwrites a newer connection");
});

test("counts from a refresh or Keychain read use the consent period active when each operation started", async () => {
  setConsentPeriod(true, "epoch-same");
  takeLiveGithubCounts();
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() - 1000 });
  assert.equal(await kindOf(fetchFolder()), "fetched");
  assert.equal(takeLiveGithubCounts().live_github_token_refreshes, 1, "same-period refresh is counted");

  unreadable = true;
  assert.equal(await kindOf(fetchFolder()), "other");
  assert.equal(takeLiveGithubCounts().live_github_keychain_unreadable, 1, "same-period Keychain error is counted");
  unreadable = false;

  setConsentPeriod(false, null);
  seed({ access_token: "ghu_old2", refresh_token: "ghr_refresh2", expires_at: Date.now() - 1000 });
  let releaseRefresh;
  const refreshEntered = new Promise((r) => {
    server.onRefresh = () => {
      r();
      return new Promise((done) => (releaseRefresh = done));
    };
  });
  const renewal = fetchFolder();
  await refreshEntered;
  setConsentPeriod(true, "epoch-later-1");
  takeLiveGithubCounts();
  releaseRefresh();
  assert.equal(await kindOf(renewal), "fetched");
  assert.equal(takeLiveGithubCounts().live_github_token_refreshes, 0, "a refresh begun while sharing was off is not counted after opt-in");
  server.onRefresh = null;

  setConsentPeriod(false, null);
  unreadable = true;
  let releaseRead;
  const readEntered = new Promise((r) => {
    onRead = () => {
      r();
      return new Promise((done) => (releaseRead = done));
    };
  });
  const failedRead = fetchFolder();
  await readEntered;
  setConsentPeriod(true, "epoch-later-2");
  takeLiveGithubCounts();
  releaseRead();
  assert.equal(await kindOf(failedRead), "other");
  assert.equal(takeLiveGithubCounts().live_github_keychain_unreadable, 0, "a Keychain read begun while sharing was off is not counted after opt-in");
  unreadable = false;
  onRead = null;

  setConsentPeriod(false, null);
  seed({ access_token: "ghu_old3", refresh_token: "ghr_refresh3", expires_at: Date.now() - 1000 });
  let releaseProactiveRead;
  const proactiveReadGate = new Promise((done) => (releaseProactiveRead = done));
  const proactiveReadEntered = new Promise((r) => {
    onRead = () => {
      r();
      return proactiveReadGate;
    };
  });
  const proactiveFetch = fetchFolder();
  await proactiveReadEntered;
  setConsentPeriod(true, "epoch-later-3");
  takeLiveGithubCounts();
  releaseProactiveRead();
  assert.equal(await kindOf(proactiveFetch), "fetched");
  assert.equal(takeLiveGithubCounts().live_github_token_refreshes, 0, "a proactive renewal after an awaited read keeps the fetch's starting consent");
  onRead = null;

  setConsentPeriod(false, null);
  seed({ access_token: "ghu_revoked_in_flight", refresh_token: "ghr_refresh4", expires_at: Date.now() + 7 * 3600_000 });
  server.accepted.delete("ghu_revoked_in_flight");
  let releaseGraphql;
  const graphqlGate = new Promise((done) => (releaseGraphql = done));
  const graphqlEntered = new Promise((r) => {
    server.onGraphql = (token) => {
      if (token !== "ghu_revoked_in_flight") return;
      r();
      return graphqlGate;
    };
  });
  const retryFetch = fetchFolder();
  await graphqlEntered;
  setConsentPeriod(true, "epoch-later-4");
  takeLiveGithubCounts();
  releaseGraphql();
  assert.equal(await kindOf(retryFetch), "fetched");
  assert.equal(takeLiveGithubCounts().live_github_token_refreshes, 0, "a 401 retry after an awaited GraphQL reply keeps the fetch's starting consent");
});

test("a stalled device code request cancelled before returning never supersedes a newer connection", async () => {
  let releaseCode;
  const codeEntered = new Promise((r) => {
    server.onDeviceCode = () => {
      r();
      return new Promise((done) => (releaseCode = done));
    };
  });
  const stalled = startGithubDeviceFlow("Iv1.old");
  await codeEntered;
  cancelGithubConnect();
  server.accepted.add("ghp_after_cancel");
  await connectGithub("ghp_after_cancel");
  releaseCode();
  assert.equal(await kindOf(stalled), "signedOut");
  assert.equal(keychain.get("github"), "ghp_after_cancel");
});

test("an older disconnect paused in Keychain delete never cancels a newer sign-in", async () => {
  await signIn();
  let releaseDelete;
  const deleteEntered = new Promise((r) => {
    onDelete = () => {
      r();
      return new Promise((done) => (releaseDelete = done));
    };
  });
  const disconnecting = disconnect("github");
  await deleteEntered;
  server.accepted.add("ghp_fresh");
  const connecting = connectGithub("ghp_fresh");
  releaseDelete();
  assert.equal(await disconnecting, true);
  await connecting;
  assert.equal(keychain.get("github"), "ghp_fresh");
});

test("a manual refresh joining a background renewal during a cooldown still renews and succeeds", async () => {
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() + 7 * 3600_000 });
  server.accepted.delete("ghu_old");
  let reads = 0;
  let releaseRenewRead;
  const renewReadGate = new Promise((done) => (releaseRenewRead = done));
  const renewReadEntered = new Promise((r) => {
    onRead = () => {
      if (++reads === 2) {
        r();
        return renewReadGate;
      }
    };
  });
  const bg = SOURCES.github.resolveGone([{ id: "github:PR_1", source: "github" }], { interactive: false });
  await renewReadEntered;
  server.graphqlStatus = 429;
  assert.equal(await kindOf(SOURCES.github.resolveGone([{ id: "github:PR_2", source: "github" }], { interactive: true })), "rateLimited");
  server.graphqlStatus = null;
  const manualHit = new Promise((r) => {
    server.onGraphql = () => {
      server.onGraphql = null;
      r();
    };
  });
  const manual = SOURCES.github.resolveGone([{ id: "github:PR_3", source: "github" }], { interactive: true });
  await manualHit;
  for (let i = 0; i < 8; i++) await Promise.resolve();
  releaseRenewRead();
  assert.equal(await kindOf(manual), "fetched");
  assert.equal(await kindOf(bg), "rateLimited");
  assert.equal(server.refreshCalls.length, 1);
});

test("a background GraphQL 401 retry stays held if a cooldown starts while renewal is in flight", async () => {
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() + 7 * 3600_000 });
  server.accepted.delete("ghu_old");
  let releaseRefresh;
  const refreshEntered = new Promise((r) => {
    server.onRefresh = () => {
      r();
      return new Promise((done) => (releaseRefresh = done));
    };
  });
  const bg = SOURCES.github.resolveGone([{ id: "github:PR_1", source: "github" }], { interactive: false });
  await refreshEntered;
  server.graphqlStatus = 429;
  assert.equal(await kindOf(SOURCES.github.resolveGone([{ id: "github:PR_2", source: "github" }], { interactive: true })), "rateLimited");
  server.graphqlStatus = null;
  const tokensBeforeRelease = server.graphqlTokens.length;
  releaseRefresh();
  assert.equal(await kindOf(bg), "rateLimited");
  assert.equal(server.graphqlTokens.length, tokensBeforeRelease, "the background caller does not retry GraphQL while the cooldown is active");
  assert.equal(server.refreshCalls.length, 1);
});

test("a manual folder refresh started during a held automatic renewal succeeds on the first click", async () => {
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() + 7 * 3600_000 });
  server.accepted.delete("ghu_old");
  const id = createFolder("default", "pullRequests", ["github"]);
  try {
    let reads = 0;
    let releaseRenewRead;
    const renewReadGate = new Promise((done) => (releaseRenewRead = done));
    const renewReadEntered = new Promise((r) => {
      onRead = () => {
        if (++reads === 2) {
          r();
          return renewReadGate;
        }
      };
    });
    const automatic = refreshFolder(id);
    await renewReadEntered;
    server.graphqlStatus = 429;
    assert.equal(await kindOf(SOURCES.github.resolveGone([{ id: "github:PR_9", source: "github" }], { interactive: true })), "rateLimited");
    server.graphqlStatus = null;
    const manual = manualRefresh(id);
    releaseRenewRead();
    await Promise.all([automatic, manual]);
    assert.equal(server.refreshCalls.length, 1);
    assert.equal(live().status[id]?.state, "idle");
    assert.equal(live().status[id]?.error, null);
  } finally {
    removeFolder(id);
  }
});

test("an interactive 401 retry does not send a second GraphQL request when primary quota is exhausted", async () => {
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() + 7 * 3600_000 });
  server.accepted.delete("ghu_old");
  server.graphqlHeaders = {
    "x-ratelimit-limit": "5000",
    "x-ratelimit-remaining": "0",
    "x-ratelimit-reset": String(Math.floor(Date.now() / 1000) + 300),
  };
  assert.equal(await kindOf(SOURCES.github.resolveGone([{ id: "github:PR_1", source: "github" }], { interactive: true })), "rateLimited");
  assert.equal(server.refreshCalls.length, 1, "the token still renews once");
  assert.equal(server.graphqlTokens.length, 1, "the retry stays held while primary quota is exhausted");
});

test("a 403 renewal reply with Forbidden message and secondary rate limit error_description is rateLimited, not refused", async () => {
  seed({ access_token: "ghu_old", refresh_token: "ghr_refresh0", expires_at: Date.now() - 1000 });
  server.refreshStatus = 403;
  server.refreshBody = { error: "invalid_request", message: "Forbidden", error_description: "You have exceeded a secondary rate limit" };
  assert.equal(await kindOf(fetchFolder()), "rateLimited");
  assert.equal(server.refreshCalls.length, 1);
  assert.ok(SOURCES.github.pausedUntil() > Date.now(), "cooldown is recorded");
  assert.equal(await kindOf(SOURCES.github.fetch(folder, { interactive: false })), "rateLimited", "background fetch sees rateLimited rather than signedOut");
});

test("cancelling a GitHub sign-in while Keychain save is pending rolls back credentials and leaves the account unchanged", async () => {
  server.accepted.add("ghp_old");
  server.accepted.add("ghp_new");
  await connectGithub("ghp_old");
  assert.equal(live().accounts.github?.login, "ghp_old");
  let releaseSave;
  let saveCalls = 0;
  const saveEntered = new Promise((r) => {
    onSet = () => {
      if (++saveCalls === 1) {
        r();
        return new Promise((done) => (releaseSave = done));
      }
    };
  });
  const replacement = connectGithub("ghp_new");
  await saveEntered;
  cancelGithubConnect();
  releaseSave();
  assert.equal(await kindOf(replacement), "signedOut");
  assert.equal(keychain.get("github"), "ghp_old", "previous credentials are restored");
  assert.equal(live().accounts.github?.login, "ghp_old", "existing account stays connected");

  await disconnect("github");
  saveCalls = 0;
  const freshEntered = new Promise((r) => {
    onSet = () => {
      if (++saveCalls === 1) {
        r();
        return new Promise((done) => (releaseSave = done));
      }
    };
  });
  const fresh = connectGithub("ghp_new");
  await freshEntered;
  cancelGithubConnect();
  releaseSave();
  assert.equal(await kindOf(fresh), "signedOut");
  assert.equal(keychain.has("github"), false, "cancelled fresh sign-in removes the written credential");
  assert.equal(live().accounts.github ?? null, null, "no account is installed after cancellation");
});
