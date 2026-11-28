import { useCallback, useState } from "react";
import type { LayoutChangeEvent } from "react-native";

export function useMeasuredWidth() {
  const [width, setWidth] = useState<number | null>(null);
  const measure = useCallback((e: LayoutChangeEvent) => setWidth(e.nativeEvent.layout.width), []);
  return [width, measure] as const;
}
