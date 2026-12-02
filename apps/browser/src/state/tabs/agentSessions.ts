import { cliHoldSessions, onCliHoldsChanged, type CliHoldSession } from "./cliHolds";

export const AGENT_COLOR_COUNT = 4;

export type AgentSession = { session: string; tabs: readonly string[]; live: boolean; color: number };
export type AgentTabLookup = Readonly<Record<string, { profileId: string } | undefined>>;
export type ShownAgentSession = { session: string; color: number; tabs: string[] };

export function sessionColorIndex(session: string, count = AGENT_COLOR_COUNT): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < session.length; i++) hash = Math.imul(hash ^ session.charCodeAt(i), 0x01000193);
  return (hash >>> 0) % count;
}

export function colorSessions(sessions: readonly CliHoldSession[], count = AGENT_COLOR_COUNT): AgentSession[] {
  const ordered = [...sessions].sort((a, b) => (a.session < b.session ? -1 : a.session > b.session ? 1 : 0));
  const taken = new Set<number>();
  return ordered.map(({ session, tabs, live }) => {
    let color = sessionColorIndex(session, count);
    for (let step = 0; step < count && taken.has(color); step++) color = (color + 1) % count;
    taken.add(color);
    return { session, tabs, live, color };
  });
}

export function agentColorOf(sessions: readonly AgentSession[], tabId: string): number | null {
  for (const session of sessions) if (session.tabs.includes(tabId)) return session.color;
  return null;
}

export function sessionsShownIn(sessions: readonly AgentSession[], tabs: AgentTabLookup, profileId: string): ShownAgentSession[] {
  const seen = new Set<string>();
  const shown: ShownAgentSession[] = [];
  for (const { session, color, tabs: held } of sessions) {
    const own = held.filter((id) => tabs[id]?.profileId === profileId && !seen.has(id));
    for (const id of own) seen.add(id);
    if (own.length) shown.push({ session, color, tabs: own });
  }
  return shown;
}

let snapshot: readonly AgentSession[] = [];
let stale = true;
onCliHoldsChanged(() => void (stale = true));

const sameTabs = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((tab, i) => tab === b[i]);
const sameSession = (a: AgentSession, b: AgentSession | undefined) => !!b && a.session === b.session && a.color === b.color && a.live === b.live && sameTabs(a.tabs, b.tabs);
const sameSessions = (a: readonly AgentSession[], b: readonly AgentSession[]) => a.length === b.length && a.every((s, i) => sameSession(s, b[i]));

export function agentSessionsNow(): readonly AgentSession[] {
  if (!stale) return snapshot;
  stale = false;
  const next = colorSessions(cliHoldSessions());
  if (!sameSessions(next, snapshot)) snapshot = next;
  return snapshot;
}
