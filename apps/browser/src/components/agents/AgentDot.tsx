import { useEffect, useMemo, useState } from "react";
import { Animated, type StyleProp, type ViewStyle } from "react-native";
import { Dot, reduceMotion } from "../ui";
import { curve, nativeLoop } from "../ui/motion";
import { AGENT_PULSE, useAgentInk } from "./tokens";

export function AgentDot({ color, size, style }: { color: number; size: number; style?: StyleProp<ViewStyle> }) {
  const ink = useAgentInk(color);
  const [pulse] = useState(() => new Animated.Value(0));
  const opacity = useMemo(() => pulse.interpolate({ inputRange: [0, 1], outputRange: [1, AGENT_PULSE.low] }), [pulse]);
  useEffect(() => {
    if (reduceMotion() !== false) return pulse.setValue(0);
    const half = AGENT_PULSE.ms / 2;
    const loop = nativeLoop(pulse, [
      { to: 1, ms: half, easing: curve.pulse },
      { to: 0, ms: half, easing: curve.pulse },
    ]);
    loop.start();
    return () => loop.stop();
  }, [pulse]);
  return <Dot size={size} color={ink} style={style ? [style, { opacity }] : { opacity }} />;
}
