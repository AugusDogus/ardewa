import { useContext, useEffect, useState } from "react";
import { Platform, Pressable, StyleSheet, Text, useWindowDimensions, View } from "react-native";
import { APP_ICON_COPY, APP_ICON_STYLE_NAMES, appIconAccessibilityLabel, appIconRows, appIconsInStyle, appIconStylesOffered, appIconSummary, nameOf, styleOf, type AppIconStyle } from "../../lib/appIcons";
import { chooseAppIcon, refreshAppIcon, useAppIcon, useAppIconOffered } from "../../state/settings/appIcon";
import { popSettings, pushSettings } from "../../state/settings/nav";
import { appIconPickerLayout, capsule, concentricRadius, controlSize, font, settingsLayout, space, stroke, Symbol, useDesign, usePressStyle, useTheme } from "../ui";
import { AppIconPicture, appIconPictureCorner } from "../ui/AppIconPicture";
import { useMaterialRipple } from "../ui/MaterialSurfaces";
import { useMaterialTheme } from "../ui/materialTheme";
import { materialShape, materialSize, materialType } from "../ui/materialTokens";
import { Group, NavRow, SettingsFormColorsContext, SettingsPage } from "./SettingsKit";

const RING_INSET = appIconPickerLayout.ringGap + appIconPickerLayout.ringStroke;
const RING_SIDE = appIconPickerLayout.tile + RING_INSET * 2;
const RING_CORNER = appIconPictureCorner(appIconPickerLayout.tile) + RING_INSET;
const CLASSIC_SEGMENT = appIconPickerLayout.segmentHeight - space.tight * 2;
const CLASSIC_SLOP = (controlSize.hitTarget - CLASSIC_SEGMENT) / 2;
const MATERIAL_SLOP = (materialSize.touchTarget - appIconPickerLayout.materialSegmentHeight) / 2;

export function AppIconGroup() {
  const offered = useAppIconOffered();
  const current = useAppIcon((s) => s.current);
  if (!offered) return null;
  return (
    <Group>
      <NavRow title={APP_ICON_COPY.title} value={appIconSummary(current)} onPress={() => pushSettings({ page: "appIcon" })} />
    </Group>
  );
}

export function useShownAppIconStyle(): [AppIconStyle, (style: AppIconStyle) => void, AppIconStyle[]] {
  const current = useAppIcon((s) => s.current);
  const offered = useAppIcon((s) => s.offered);
  const [picked, setPicked] = useState<AppIconStyle | null>(null);
  const styles = appIconStylesOffered(offered);
  const wanted = picked ?? styleOf(current);
  return [styles.includes(wanted) ? wanted : (styles[0] ?? "paint"), setPicked, styles];
}

export function AppIconPage() {
  const offered = useAppIcon((s) => s.offered);
  const current = useAppIcon((s) => s.current);
  const [style, setStyle, styles] = useShownAppIconStyle();
  const { fontScale } = useWindowDimensions();
  const perRow = fontScale >= settingsLayout.accessibilityFontScale ? appIconPickerLayout.roomyPerRow : appIconPickerLayout.perRow;
  useEffect(() => {
    void refreshAppIcon();
  }, []);
  return (
    <SettingsPage title={APP_ICON_COPY.title} onBack={popSettings}>
      <Group footer={Platform.OS === "android" ? APP_ICON_COPY.androidFooter : undefined}>
        {styles.length > 1 ? <StyleSwitch styles={styles} shown={style} onShow={setStyle} /> : null}
        <View accessibilityRole="radiogroup" style={grid.rows}>
          {appIconRows(appIconsInStyle(offered, style), perRow).map((row) => (
            <View key={row.join()} style={grid.row}>
              {row.map((id) => (
                <IconChoice key={id} id={id} selected={id === current} width={`${100 / perRow}%`} />
              ))}
            </View>
          ))}
        </View>
      </Group>
    </SettingsPage>
  );
}

function StyleSwitch(props: { styles: AppIconStyle[]; shown: AppIconStyle; onShow: (style: AppIconStyle) => void }) {
  return useDesign() === "material" ? <MaterialStyleSwitch {...props} /> : <ClassicStyleSwitch {...props} />;
}

function ClassicStyleSwitch({ styles, shown, onShow }: { styles: AppIconStyle[]; shown: AppIconStyle; onShow: (style: AppIconStyle) => void }) {
  const theme = useTheme();
  const thumb = theme.dark ? theme.tileFill : theme.groupFill;
  return (
    <View accessibilityRole="tablist" style={[classic.track, { backgroundColor: theme.tertiaryFill }]}>
      {styles.map((style) => {
        const selected = style === shown;
        return (
          <Pressable key={style} accessibilityRole="tab" accessibilityLabel={APP_ICON_STYLE_NAMES[style]} accessibilityState={{ selected }} hitSlop={{ top: CLASSIC_SLOP, bottom: CLASSIC_SLOP }} onPress={() => onShow(style)} style={classic.slot}>
            {selected ? <View key="thumb" testID="appIconStyleThumb" style={[StyleSheet.absoluteFill, classic.thumb, { backgroundColor: thumb }]} /> : null}
            <Text style={[font.subheadline, selected ? classic.selectedLabel : null, { color: selected ? theme.label : theme.secondaryLabel }]} numberOfLines={1}>
              {APP_ICON_STYLE_NAMES[style]}
            </Text>
          </Pressable>
        );
      })}
    </View>
  );
}

function MaterialStyleSwitch({ styles, shown, onShow }: { styles: AppIconStyle[]; shown: AppIconStyle; onShow: (style: AppIconStyle) => void }) {
  const { scheme } = useMaterialTheme();
  const ripple = useMaterialRipple();
  return (
    <View accessibilityRole="tablist" style={[material.track, { borderColor: scheme.outline }]}>
      {styles.map((style, index) => {
        const selected = style === shown;
        const ink = selected ? scheme.onSecondaryContainer : scheme.onSurface;
        return (
          <Pressable
            key={style}
            accessibilityRole="tab"
            accessibilityLabel={APP_ICON_STYLE_NAMES[style]}
            accessibilityState={{ selected }}
            android_ripple={ripple}
            hitSlop={{ top: MATERIAL_SLOP, bottom: MATERIAL_SLOP }}
            onPress={() => onShow(style)}
            style={[material.segment, index > 0 ? [material.divided, { borderColor: scheme.outline }] : null, selected ? { backgroundColor: scheme.secondaryContainer } : null]}
          >
            {selected ? <Symbol name="checkmark" size={materialSize.icon * 0.75} color={ink} /> : null}
            <Text style={[materialType.labelLarge, { color: ink }]} numberOfLines={1}>
              {APP_ICON_STYLE_NAMES[style]}
            </Text>
          </Pressable>
        );
      })}
    </View>
  );
}

function IconChoice({ id, selected, width }: { id: string; selected: boolean; width: `${number}%` }) {
  const isMaterial = useDesign() === "material";
  const theme = useTheme();
  const { scheme } = useMaterialTheme();
  const formAccent = useContext(SettingsFormColorsContext)?.formAccent ?? theme.formAccent;
  const ring = isMaterial ? scheme.primary : formAccent;
  const label = isMaterial ? scheme.onSurface : theme.label;
  const pressStyle = usePressStyle("icon", { style: [grid.cell, { width }] });
  const ripple = useMaterialRipple(true);
  return (
    <Pressable
      testID={`appIconChoice:${id}`}
      accessibilityRole="radio"
      accessibilityLabel={appIconAccessibilityLabel(id)}
      accessibilityState={{ selected, checked: selected }}
      android_ripple={isMaterial ? ripple : undefined}
      onPress={() => chooseAppIcon(id)}
      style={isMaterial ? [grid.cell, { width }] : pressStyle}
    >
      <View style={grid.ringBox}>
        {selected ? <View testID="appIconRing" style={[StyleSheet.absoluteFill, grid.ring, { borderColor: ring }]} /> : null}
        <AppIconPicture icon={id} side={appIconPickerLayout.tile} />
      </View>
      <Text style={[isMaterial ? materialType.bodyMedium : font.footnote, grid.name, selected ? grid.selectedName : null, { color: label }]} numberOfLines={2}>
        {nameOf(id)}
      </Text>
    </Pressable>
  );
}

const grid = StyleSheet.create({
  rows: { paddingVertical: space.m, gap: space.m },
  row: { flexDirection: "row", paddingHorizontal: space.s },
  cell: { alignItems: "center", gap: space.xs, minHeight: settingsLayout.rowMinHeight, paddingVertical: space.xs },
  ringBox: { width: RING_SIDE, height: RING_SIDE, alignItems: "center", justifyContent: "center" },
  ring: { borderWidth: appIconPickerLayout.ringStroke, borderRadius: RING_CORNER },
  name: { textAlign: "center", paddingHorizontal: space.xs },
  selectedName: { fontWeight: "600" },
});

const classic = StyleSheet.create({
  track: { flexDirection: "row", marginHorizontal: settingsLayout.rowInset, marginTop: space.m, padding: space.tight, borderRadius: capsule(appIconPickerLayout.segmentHeight) },
  slot: { flex: 1, minHeight: CLASSIC_SEGMENT, alignItems: "center", justifyContent: "center" },
  thumb: { borderRadius: capsule(concentricRadius(appIconPickerLayout.segmentHeight, space.tight * 2)) },
  selectedLabel: { fontWeight: "600" },
});

const material = StyleSheet.create({
  track: { flexDirection: "row", marginHorizontal: space.l, marginTop: space.l, borderWidth: stroke.field, borderRadius: materialShape.full, overflow: "hidden" },
  segment: { flex: 1, flexDirection: "row", gap: space.s, minHeight: appIconPickerLayout.materialSegmentHeight, alignItems: "center", justifyContent: "center", paddingHorizontal: space.m },
  divided: { borderLeftWidth: stroke.field },
});
