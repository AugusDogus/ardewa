import { appIcon } from "../../platform/appIcon";
import { countUsage } from "../telemetry/telemetry";
import { showToast } from "../toasts/store";
import { APP_ICON_COPY, appIconPickerOffered } from "../../lib/appIcons";
import { createAppIconStore } from "./appIconRules";
import { offerAppIconPage } from "./nav";

const appIcons = createAppIconStore(appIcon, {
  changed: () => countUsage("app_icons_changed"),
  failed: () => {
    countUsage("app_icon_changes_failed");
    showToast(APP_ICON_COPY.failed, "warning");
  },
});

export const useAppIcon = appIcons.store;

export const refreshAppIcon = appIcons.load;

export const chooseAppIcon = (id: string) => void appIcons.choose(id);

export const useAppIconOffered = () => useAppIcon((s) => appIconPickerOffered(s.offered));

offerAppIconPage(() => appIconPickerOffered(useAppIcon.getState().offered));
