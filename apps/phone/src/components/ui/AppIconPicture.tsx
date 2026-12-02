import { Image, View } from "react-native";
import { appIconLayout } from "./tokens";

const PICTURES: Record<string, number> = {
  default: require("../../../assets/appIcons/default.png") as number,
  midnight: require("../../../assets/appIcons/midnight.png") as number,
  daylight: require("../../../assets/appIcons/daylight.png") as number,
  plum: require("../../../assets/appIcons/plum.png") as number,
  ocean: require("../../../assets/appIcons/ocean.png") as number,
  mono: require("../../../assets/appIcons/mono.png") as number,
  noir: require("../../../assets/appIcons/noir.png") as number,
  "default-flat": require("../../../assets/appIcons/default-flat.png") as number,
  "midnight-flat": require("../../../assets/appIcons/midnight-flat.png") as number,
  "daylight-flat": require("../../../assets/appIcons/daylight-flat.png") as number,
  "plum-flat": require("../../../assets/appIcons/plum-flat.png") as number,
  "ocean-flat": require("../../../assets/appIcons/ocean-flat.png") as number,
  "mono-flat": require("../../../assets/appIcons/mono-flat.png") as number,
  "noir-flat": require("../../../assets/appIcons/noir-flat.png") as number,
};

export const appIconPictureCorner = (side: number) => side * appIconLayout.corner;

export function AppIconPicture({ icon, side }: { icon: string; side: number }) {
  const corner = appIconPictureCorner(side);
  const picture = PICTURES[icon] ?? PICTURES.default;
  return (
    <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={{ width: side, height: side, borderRadius: corner, backgroundColor: appIconLayout.fill, overflow: "hidden" }}>
      <Image source={picture} resizeMode="cover" style={{ width: side, height: side }} />
    </View>
  );
}
