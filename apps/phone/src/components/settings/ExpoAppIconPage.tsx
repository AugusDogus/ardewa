import { useEffect } from "react";
import { PlatformColor, useWindowDimensions } from "react-native";
import { Button, Form, HStack, LabeledContent, NavigationLink, Picker, Section, Spacer, Text, VStack } from "@expo/ui/swift-ui";
import { accessibilityAddTraits, accessibilityLabel, buttonStyle, frame, navigationBarTitleDisplayMode, navigationTitle, pickerStyle, tag, tint } from "@expo/ui/swift-ui/modifiers";
import { APP_ICON_COPY, APP_ICON_STYLE_NAMES, appIconAccessibilityLabel, appIconRows, appIconsInStyle, appIconSummary, nameOf, type AppIconStyle } from "../../lib/appIcons";
import { chooseAppIcon, refreshAppIcon, useAppIcon, useAppIconOffered } from "../../state/settings/appIcon";
import { settingsRouteKey } from "../../state/settings/nav";
import { AppIconChoice, appIconPickerLayout, contentMargins, controlSize, modifierList, neverBounces, settingsChrome, settingsLayout, settingsUIAvailable, space } from "../ui";
import { useShownAppIconStyle } from "./AppIconPage";

const FILL = Number.MAX_SAFE_INTEGER;
const TINT = PlatformColor("systemBlue");

export function ExpoAppIconLink() {
  const offered = useAppIconOffered();
  const current = useAppIcon((s) => s.current);
  if (!offered) return null;
  return (
    <Section>
      <NavigationLink value={settingsRouteKey({ page: "appIcon" })}>
        <LabeledContent label={APP_ICON_COPY.title}>
          <Text>{appIconSummary(current)}</Text>
        </LabeledContent>
      </NavigationLink>
    </Section>
  );
}

export function ExpoAppIconPage() {
  const offered = useAppIcon((s) => s.offered);
  const current = useAppIcon((s) => s.current);
  const [style, setStyle, styles] = useShownAppIconStyle();
  const { fontScale } = useWindowDimensions();
  const perRow = fontScale >= appIconPickerLayout.scaledTileRoomyFontScale ? appIconPickerLayout.roomyPerRow : appIconPickerLayout.perRow;
  useEffect(() => {
    void refreshAppIcon();
  }, []);
  return (
    <Form modifiers={modifierList(navigationTitle(APP_ICON_COPY.title), navigationBarTitleDisplayMode("inline"), tint(TINT), settingsChrome(), neverBounces(), contentMargins({ edges: "top", length: settingsLayout.expoListTop }))}>
      <Section>
        {styles.length > 1 ? (
          <Picker selection={style} onSelectionChange={(next: AppIconStyle) => setStyle(next)} modifiers={[pickerStyle("segmented")]}>
            {styles.map((choice) => (
              <Text key={choice} modifiers={[tag(choice)]}>
                {APP_ICON_STYLE_NAMES[choice]}
              </Text>
            ))}
          </Picker>
        ) : null}
        <VStack spacing={space.m}>
          {appIconRows(appIconsInStyle(offered, style), perRow).map((row) => (
            <HStack key={row.join()} spacing={0}>
              {row.map((id) => (
                <IconChoice key={id} id={id} selected={id === current} />
              ))}
              {Array.from({ length: perRow - row.length }, (_, index) => (
                <Spacer key={`gap${index}`} modifiers={[frame({ maxWidth: FILL })]} />
              ))}
            </HStack>
          ))}
        </VStack>
      </Section>
    </Form>
  );
}

function IconChoice({ id, selected }: { id: string; selected: boolean }) {
  return (
    <Button
      onPress={() => chooseAppIcon(id)}
      modifiers={[buttonStyle("plain"), frame({ maxWidth: FILL, minHeight: controlSize.hitTarget }), accessibilityLabel(appIconAccessibilityLabel(id)), accessibilityAddTraits(selected ? ["isButton", "isSelected"] : ["isButton"])]}
    >
      {settingsUIAvailable() ? <AppIconChoice icon={id} title={nameOf(id)} side={appIconPickerLayout.tile} isSelected={selected} /> : <Text>{nameOf(id)}</Text>}
    </Button>
  );
}
