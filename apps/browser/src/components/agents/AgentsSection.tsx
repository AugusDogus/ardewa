import { memo } from "react";
import { Pressable, View } from "react-native";
import { useIsActiveTab, useTab } from "../../state/browser/hooks";
import { tabTitle } from "../../state/browser/model";
import { useControlIndicator } from "../../state/app/programControl";
import { activateAgentTab, useAgentSessionsIn, useNoteAgentSectionShown } from "../../state/tabs/agentHooks";
import { space, useHover } from "../ui";
import { layout, useTheme } from "../ui/theme";
import { SectionLabel } from "../sidebar/SectionLabel";
import { SidebarListRow, SidebarRowLabel } from "../sidebar/SidebarRow";
import { TabIcon } from "../sidebar/TabIcon";
import { ROW_GLYPH, TAB_ROW } from "../sidebar/tokens";
import { AgentDot } from "./AgentDot";
import { AGENT_SECTION } from "./tokens";

export function AgentsSection({ profileId }: { profileId: string }) {
  const sessions = useAgentSessionsIn(profileId);
  const caller = useControlIndicator((s) => s.caller);
  useNoteAgentSectionShown(sessions.length > 0);
  if (!sessions.length) return null;
  const title = caller ? `Agents · ${caller.name}` : "Agents";
  return (
    <View accessibilityRole="list" accessibilityLabel="Agents" style={SECTION}>
      <SectionLabel title={title} inset={TAB_ROW.contentLeft} top={AGENT_SECTION.labelTop} bottom={AGENT_SECTION.labelBottom} />
      {sessions.flatMap((session) => session.tabs.map((tabId) => <AgentTabRow key={`${session.session}:${tabId}`} tabId={tabId} color={session.color} />))}
    </View>
  );
}

const AgentTabRow = memo(function AgentTabRow({ tabId, color }: { tabId: string; color: number }) {
  const theme = useTheme();
  const tab = useTab(tabId);
  const active = useIsActiveTab(tabId);
  const { hovered, hoverProps } = useHover();
  if (!tab) return null;
  const title = tabTitle(tab);
  return (
    <Pressable {...hoverProps} onPress={() => activateAgentTab(tabId)} nativeID={`agent-tab-${tabId}`} tooltip={title}>
      {({ pressed }) => (
        <SidebarListRow height={AGENT_SECTION.rowHeight} padRight={space.m} fill={pressed ? theme.tabPressed : active ? theme.tabSelected : hovered ? theme.tabHover : undefined}>
          <View style={ICON_SLOT}>
            <TabIcon tabId={tab.id} url={tab.url} favicon={tab.favicon} icon={tab.customIcon} profileId={tab.profileId} />
          </View>
          <SidebarRowLabel text={title} color={active ? theme.rowSelectedText : theme.textTab} compact />
          <AgentDot color={color} size={AGENT_SECTION.dot} style={DOT} />
        </SidebarListRow>
      )}
    </Pressable>
  );
});

const SECTION = { gap: layout.rowGap, marginBottom: AGENT_SECTION.gapBelow } as const;
const DOT = { marginLeft: space.s } as const;
const ICON_SLOT = { width: ROW_GLYPH.box, height: ROW_GLYPH.box, alignItems: "center", justifyContent: "center" } as const;
