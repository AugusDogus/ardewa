import { presetStartingTheme } from "./presetLook";
import type { ProfileLookFields, ProfileTheme } from "./profileLook";

const HEX = /^#?([0-9a-f]{6})$/i;
const RGB = /^rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*(?:,\s*([\d.]+)\s*)?\)$/i;
const KEEP = 64;

export function pageTintHex(color: string | null | undefined): string | null {
  if (typeof color !== "string") return null;
  const value = color.trim();
  const hex = HEX.exec(value);
  if (hex) return `#${hex[1]!.toLowerCase()}`;
  const rgb = RGB.exec(value);
  if (!rgb) return null;
  const channels = rgb.slice(1, 4).map(Number);
  if (channels.some((c) => c > 255)) return null;
  if (rgb[4] !== undefined && !(Number(rgb[4]) >= 0.5)) return null;
  return `#${channels.map((c) => c.toString(16).padStart(2, "0")).join("")}`;
}

const looks = new Map<string, ProfileTheme>();
export function pageTintLook(hex: string, base?: ProfileTheme | null): ProfileTheme {
  const grain = base?.grain ?? 0;
  const texture = base?.texture ?? "grain";
  const translucency = base?.translucency ?? 1;
  const key = `${hex}|${texture}|${grain}|${translucency}`;
  const kept = looks.get(key);
  if (kept) {
    looks.delete(key);
    looks.set(key, kept);
    return kept;
  }
  const look: ProfileTheme = { ...presetStartingTheme(hex), grain, texture, translucency };
  looks.set(key, look);
  while (looks.size > KEEP) looks.delete(looks.keys().next().value!);
  return look;
}

export function pageTintedProfile<T extends ProfileLookFields>(profile: T | undefined, color: string | null | undefined): T | undefined {
  const hex = pageTintHex(color);
  if (!profile || !hex) return profile;
  return { ...profile, theme: pageTintLook(hex, profile.theme) };
}

export function pageTintFor<T extends ProfileLookFields & { id: string }>(tint: { profileId: string; color: string } | null, profile: T | undefined): T | undefined {
  return tint && profile?.id === tint.profileId ? pageTintedProfile(profile, tint.color) : profile;
}

export const pageTintLooksKept = () => looks.size;
