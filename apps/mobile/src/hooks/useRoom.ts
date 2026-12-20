// How much space a page has. On a phone that is the screen. In a wide window (the Windows app) the sidebar and the
// panel beside the page take some of it, and pages show more at once.
import { createContext, useContext } from "react";
import { Platform, useWindowDimensions } from "react-native";

export const SIDEBAR = 264, PANEL = 372;
/** What stands beside the pages. */
export const BesideContext = createContext(0);
export const useWide = () => useWindowDimensions().width >= 860 && Platform.OS === "web";
export function useRoom() {
  const { width, height } = useWindowDimensions(), beside = useContext(BesideContext), wide = useWide();
  // A computer's scroll bar takes some of the page too.
  return { width: width - beside - (wide ? 12 : 0), height, wide };
}
/** As many columns as fit, and how wide each is; a phone keeps two. `edges` is what the page leaves free at its sides. */
export function useColumns(ideal: number, edges = 40, gap = 12) {
  const { width, wide } = useRoom(), columns = wide ? Math.max(2, Math.floor((width - edges + gap) / (ideal + gap))) : 2;
  return { columns, size: (width - edges - gap * (columns - 1)) / columns };
}
/** Colours what the mouse is over. Phones never say `hovered`. */
export const over = (state: object) => !!(state as { hovered?: boolean }).hovered;
/** Opens the same menu as holding does, for the right mouse button. */
export const onRightClick = (open: () => void) => Platform.OS === "web" ? { onContextMenu: (event: { preventDefault(): void }) => { event.preventDefault(); open(); } } as object : {};
