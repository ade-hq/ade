// What the desktop window's Rust side puts in place before the interface
// loads (app/src-tauri/src/window_frame.rs). The browser has none of it.

export interface DesktopWindow {
  /** The system messages locale as a BCP 47 tag; null when unset or C. */
  locale: string | null;
  /** The window has no system title bar: the top bar is its header. */
  ownFrame: boolean;
  /** macOS (ADE-199): the system's traffic lights sit at the start of that
   *  header, so the page draws no window buttons and leaves them room. */
  trafficLights: boolean;
  editorSupported: boolean;
  /**
   * The colour scheme the system states, `none` when it states no preference;
   * null where only the page's media query tells it.
   */
  colorScheme: StatedScheme | null;
}

export type StatedScheme = "dark" | "light" | "none";

export function isStatedScheme(value: unknown): value is StatedScheme {
  return value === "dark" || value === "light" || value === "none";
}

export function desktopWindow(): DesktopWindow | null {
  const facts: unknown = Reflect.get(globalThis, "__ADE_DESKTOP__");
  if (typeof facts !== "object" || facts === null) return null;
  const locale: unknown = Reflect.get(facts, "locale");
  const colorScheme: unknown = Reflect.get(facts, "colorScheme");
  return {
    locale: typeof locale === "string" && locale ? locale : null,
    ownFrame: Reflect.get(facts, "ownFrame") === true,
    trafficLights: Reflect.get(facts, "trafficLights") === true,
    editorSupported: Reflect.get(facts, "editorSupported") === true,
    colorScheme: isStatedScheme(colorScheme) ? colorScheme : null,
  };
}
