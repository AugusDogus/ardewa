import { useEffect, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { useBrowser } from "../browser/store";
import { switchToTab } from "../browser/actions";
import { noteAgentSectionActivation, noteAgentSectionShown } from "../telemetry/cliCounts";
import { onCliHoldsChanged } from "./cliHolds";
import { agentColorOf, agentSessionsNow, sessionsShownIn, type ShownAgentSession } from "./agentSessions";

export const useAgentSessions = () => useSyncExternalStore(onCliHoldsChanged, agentSessionsNow);

export const useTabAgentColor = (tabId: string) => useSyncExternalStore(onCliHoldsChanged, () => agentColorOf(agentSessionsNow(), tabId));

export function useAgentSessionsIn(profileId: string): ShownAgentSession[] {
  const sessions = useAgentSessions();
  const ids = useBrowser(useShallow((s) => sessions.flatMap((session) => session.tabs.filter((id) => s.tabs[id]?.profileId === profileId))));
  const lookup = Object.fromEntries(ids.map((id) => [id, { profileId }]));
  return sessionsShownIn(sessions, lookup, profileId);
}

export function activateAgentTab(tabId: string) {
  noteAgentSectionActivation();
  switchToTab(tabId);
}

export function useNoteAgentSectionShown(shown: boolean) {
  useEffect(() => {
    if (shown) noteAgentSectionShown();
  }, [shown]);
}
