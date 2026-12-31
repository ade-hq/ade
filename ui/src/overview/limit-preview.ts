export const idlePreview = 3;

export interface LimitsInventory {
  count: number;
  active: number;
  windows: readonly number[];
}

export function previewStripRoom({
  count,
  active,
  windows,
}: LimitsInventory): "wide" | "narrow" | undefined {
  const idle = windows.length > active;
  const paired = windows.slice(0, count).filter((length) => length >= 2).length;
  if (paired >= 5 || (active >= 4 && paired >= 4 && idle)) return "wide";
  if ((active >= 4 && paired >= 4) || (active === 3 && paired === 3 && idle))
    return "narrow";
  return undefined;
}
