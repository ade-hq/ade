import { createEffect, createMemo } from "solid-js";
import type { ModelsPlacement } from "./layout";

export type ModelsPreview<Inventory = undefined> =
  | {
      count: number;
      fitsModels: boolean;
      cached?: boolean;
      opening?: object;
      inventory?: Inventory;
    }
  | "failed"
  | undefined;

export function watchModelsPlacement<
  Inventory extends LimitsInventory | undefined,
>(
  projectId: () => string,
  preview: () => ModelsPreview<Inventory>,
  onPlacement: (projectId: string, place: ModelsPlacement) => void,
  expanded?: () => boolean,
) {
  const decision = createMemo<
    | {
        projectId: string;
        count: number | null;
        place: ModelsPlacement;
        locked: boolean;
        opening?: object;
        inventory?: Inventory;
      }
    | undefined
  >((previous) => {
    const id = projectId();
    const last = previous?.projectId === id ? previous : undefined;
    const reading = preview();
    if (reading === undefined) return last;
    if (reading === "failed")
      return (
        last ?? { projectId: id, count: null, place: "below", locked: true }
      );
    if (last && reading.cached) return last;

    const { count, fitsModels, opening, inventory } = reading;
    // Status rows can gain quota windows after the first reply. They can move
    // Models beside Deploy once, while a failed first read stays below.
    if (last?.count === count && (last.locked || !fitsModels)) {
      return last.opening === opening ? last : { ...last, opening, inventory };
    }
    const beside = last?.count !== null && fitsModels;
    const place = beside ? "beside" : "below";
    return {
      projectId: id,
      count,
      place,
      locked: last?.count === null || beside,
      opening,
      // The reply cannot say when the first numbers will be complete. Expense
      // uses the inventory from the Models move or the first answer of a visit.
      inventory:
        last?.place === place && last.opening === opening
          ? last.inventory
          : inventory,
    };
  });

  const place = createMemo(() => {
    const kept = decision();
    const inventory = kept?.inventory;
    // The user's press can make room for both cards with two working rows.
    // Use the same held answer as Expense, even while a new reply is pending.
    if (
      expanded?.() &&
      inventory?.active === 2 &&
      previewSpendRoom(inventory, true) === "wide"
    )
      return "beside";
    return kept?.place ?? "below";
  });
  createEffect(
    () => [projectId(), place()] as const,
    ([id, next]) => {
      onPlacement(id, next);
    },
  );
  return () => decision()?.inventory;
}

export const idlePreview = 3;

export interface LimitsInventory {
  count: number;
  active: number;
  windows: readonly number[];
}

export function previewSpendRoom(
  { count, active, windows }: LimitsInventory,
  expanded: boolean,
): "wide" | "narrow" | undefined {
  const idle = windows.length > active;
  if (expanded) {
    const quotaRows = windows.filter((length) => length > 0).length;
    if (
      quotaRows > idlePreview + 1 ||
      (quotaRows > idlePreview && active >= idlePreview && idle)
    )
      return "wide";
  }

  const paired = windows.slice(0, count).filter((length) => length >= 2).length;
  if (paired >= 5 || (active >= 4 && paired >= 4 && idle)) return "wide";
  if ((active >= 4 && paired >= 4) || (active === 3 && paired === 3 && idle))
    return "narrow";
  return undefined;
}
