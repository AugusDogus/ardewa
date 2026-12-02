import { create } from "zustand";
import { DEFAULT_APP_ICON, isAppIcon, offeredAppIcons } from "../../lib/appIcons.ts";

export type AppIconNative = {
  choices(): Promise<string[]>;
  current(): Promise<string>;
  choose(id: string): Promise<string>;
};

export type AppIconState = { offered: string[]; current: string; loaded: boolean };

export type AppIconEffects = { changed: (id: string) => void; failed: () => void };

const knownOr = (id: string, fallback: string) => (isAppIcon(id) ? id : fallback);

export function createAppIconStore(native: AppIconNative, effects: AppIconEffects) {
  const store = create<AppIconState>()(() => ({ offered: [], current: DEFAULT_APP_ICON, loaded: false }));
  let changing = 0;
  let unsettled = 0;
  let settled = 0;
  let confirmed = DEFAULT_APP_ICON;
  let turn: Promise<void> = Promise.resolve();

  async function load() {
    const seen = changing + settled;
    const quiet = unsettled === 0;
    const fresh = () => quiet && seen === changing + settled;
    try {
      const [choices, current] = await Promise.all([native.choices(), native.current()]);
      if (!fresh()) return;
      confirmed = knownOr(current, DEFAULT_APP_ICON);
      store.setState({ offered: offeredAppIcons(choices), current: confirmed, loaded: true });
    } catch {
      if (fresh()) store.setState({ loaded: true });
    }
  }

  async function apply(id: string, attempt: number) {
    try {
      confirmed = knownOr(await native.choose(id), id);
      unsettled -= 1;
      settled += 1;
      if (attempt === changing) store.setState({ current: confirmed });
      effects.changed(confirmed);
    } catch {
      unsettled -= 1;
      settled += 1;
      effects.failed();
      if (attempt !== changing) return;
      store.setState({ current: confirmed });
      confirmed = knownOr(await native.current().catch(() => confirmed), confirmed);
      if (attempt === changing) store.setState({ current: confirmed });
    }
  }

  function choose(id: string): Promise<void> {
    const { current: before, offered } = store.getState();
    if (id === before || !offered.includes(id)) return Promise.resolve();
    changing += 1;
    unsettled += 1;
    const attempt = changing;
    store.setState({ current: id });
    turn = turn.then(() => apply(id, attempt));
    return turn;
  }

  return { store, load, choose };
}
