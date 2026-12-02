export const sidebarMoves = Symbol("sidebarMoves");

export type SidebarOrderEdits = { [sidebarMoves]?: ReadonlySet<string> };

export function withSidebarMove(s: SidebarOrderEdits, before: string[], after: string[], moved: readonly string[]): SidebarOrderEdits {
  return before.length === after.length && before.every((id, i) => after[i] === id)
    ? {}
    : { [sidebarMoves]: new Set([...(s[sidebarMoves] ?? []), ...moved]) };
}
