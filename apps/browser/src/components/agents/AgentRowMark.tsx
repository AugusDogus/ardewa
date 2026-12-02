import { memo } from "react";
import { StyleSheet, View } from "react-native";
import { radius, withAlpha } from "../ui";
import { useTheme } from "../ui/theme";
import { useTabAgentColor } from "../../state/tabs/agentHooks";
import { AgentDot } from "./AgentDot";
import { AGENT_ROW, agentInk } from "./tokens";

export const AgentRowMark = memo(function AgentRowMark({ tabId }: { tabId: string }) {
  const color = useTabAgentColor(tabId);
  const { dark } = useTheme();
  if (color === null) return null;
  const ink = agentInk(dark, color);
  const look = dark ? "dark" : "light";
  return (
    <View pointerEvents="none" style={StyleSheet.absoluteFill}>
      <View
        style={[
          StyleSheet.absoluteFill,
          {
            borderRadius: radius.chrome,
            borderWidth: AGENT_ROW.edgeWidth,
            borderColor: withAlpha(ink, AGENT_ROW.edge[look]),
            backgroundColor: withAlpha(ink, AGENT_ROW.fill[look]),
          },
        ]}
      />
      <View style={DOT_SLOT}>
        <AgentDot color={color} size={AGENT_ROW.dot} />
      </View>
    </View>
  );
});

const DOT_SLOT = { position: "absolute", left: AGENT_ROW.dotLeft, top: 0, bottom: 0, justifyContent: "center" } as const;
