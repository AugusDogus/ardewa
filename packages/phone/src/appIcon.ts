import { requireOptionalNativeModule } from "expo-modules-core";

type AppIconNative = {
  choices(): Promise<string[]>;
  current(): Promise<string>;
  inUse?(): Promise<string>;
  choose(id: string): Promise<string>;
};

const DEFAULT_APP_ICON = "default";

const native = requireOptionalNativeModule<AppIconNative>("ArdiaPhoneAppIcon");

export const appIcon = {
  choices: async (): Promise<string[]> => (native ? native.choices() : [DEFAULT_APP_ICON]),
  current: async (): Promise<string> => (native ? native.current() : DEFAULT_APP_ICON),
  inUse: async (): Promise<string> => (native ? (native.inUse ? native.inUse() : native.current()) : DEFAULT_APP_ICON),
  choose: async (id: string): Promise<string> => {
    if (!native) throw new Error("App icons can't be changed in this build");
    return native.choose(id);
  },
};
