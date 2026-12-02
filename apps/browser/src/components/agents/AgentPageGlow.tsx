import { memo } from "react";
import { StyleSheet, View } from "react-native";
import { space, Text, withAlpha } from "../ui";
import { useTheme } from "../ui/theme";
import { useControlIndicator } from "../../state/app/programControl";
import { useTabAgentColor } from "../../state/tabs/agentHooks";
import { HudPlate } from "../window/Hud";
import { AgentDot } from "./AgentDot";
import { AGENT_GLOW, agentInk } from "./tokens";

export const AgentPageGlow = memo(function AgentPageGlow({ tabId, corner, topCorner }: { tabId: string; corner: number; topCorner: number }) {
  const color = useTabAgentColor(tabId);
  const { dark } = useTheme();
  const caller = useControlIndicator((s) => s.caller);
  if (color === null) return null;
  const ink = agentInk(dark, color);
  const line = `${caller?.name ?? "An agent"} is working here`;
  return (
    <View pointerEvents="none" style={StyleSheet.absoluteFill}>
      {AGENT_GLOW.rings.map(({ inset, width, alpha }) => (
        <View
          key={inset}
          style={{
            position: "absolute",
            left: inset,
            top: inset,
            right: inset,
            bottom: inset,
            borderWidth: width,
            borderColor: withAlpha(ink, alpha),
            borderTopLeftRadius: Math.max(0, topCorner - inset),
            borderTopRightRadius: Math.max(0, topCorner - inset),
            borderBottomLeftRadius: Math.max(0, corner - inset),
            borderBottomRightRadius: Math.max(0, corner - inset),
          }}
        />
      ))}
      <View style={PILL_SLOT}>
        <HudPlate shape="capsule" height={AGENT_GLOW.pillHeight} accessibilityRole="text" accessibilityLabel={line}>
          <View style={PILL_ROW}>
            <AgentDot color={color} size={AGENT_GLOW.dot} />
            <Text numberOfLines={1} size="small" weight="semibold" style={SHRINK}>
              {line}
            </Text>
          </View>
        </HudPlate>
      </View>
    </View>
  );
});

const PILL_SLOT = { position: "absolute", top: AGENT_GLOW.pillTop, left: space.l, right: space.l, alignItems: "center" } as const;
const PILL_ROW = { height: AGENT_GLOW.pillHeight, flexDirection: "row", alignItems: "center", gap: space.s, paddingHorizontal: space.m, maxWidth: "100%" } as const;
const SHRINK = { flexShrink: 1 } as const;
