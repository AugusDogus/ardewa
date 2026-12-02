import { useTheme } from "../ui/theme";
import { space } from "../ui/tokens";

const AGENT_INKS = {
  dark: ["#FF4F7B", "#FF9F43", "#A3D93A", "#3D9BFF"],
  light: ["#E8336A", "#E67E14", "#5C9A0F", "#1F7FEA"],
} as const;

export const agentInk = (dark: boolean, color: number): string => {
  const inks = AGENT_INKS[dark ? "dark" : "light"];
  return inks[((color % inks.length) + inks.length) % inks.length] ?? inks[0];
};

export const useAgentInk = (color: number) => agentInk(useTheme().dark, color);

export const AGENT_PULSE = { ms: 1400, low: 0.4 } as const;

export const AGENT_ROW = {
  dot: 5,
  dotLeft: 3,
  fill: { light: 0.07, dark: 0.12 },
  edge: { light: 0.42, dark: 0.5 },
  edgeWidth: 1,
} as const;

export const AGENT_SECTION = {
  rowHeight: 28,
  dot: 6,
  gapBelow: space.s,
  labelTop: space.xs,
  labelBottom: space.xxs,
} as const;

export const AGENT_GLOW = {
  rings: [
    { inset: 0, width: 2, alpha: 0.9 },
    { inset: 2, width: 2, alpha: 0.4 },
    { inset: 4, width: 3, alpha: 0.18 },
    { inset: 7, width: 4, alpha: 0.07 },
  ],
  pillHeight: 26,
  pillTop: space.m,
  dot: 7,
} as const;
