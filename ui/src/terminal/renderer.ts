export type TerminalRenderer = "dom" | "webgl";

export async function selectRenderer(
  override: string,
  enableWebgl: (onContextLoss: () => void) => Promise<void>,
  setRenderer: (renderer: TerminalRenderer) => void,
): Promise<void> {
  if (override === "dom") {
    setRenderer("dom");
    return;
  }
  let lost = false;
  try {
    await enableWebgl(() => {
      lost = true;
      setRenderer("dom");
    });
    if (!lost) setRenderer("webgl");
  } catch {
    setRenderer("dom");
  }
}
