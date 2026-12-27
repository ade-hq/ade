import { createEffect, createMemo } from "solid-js";
import type { ModelsPlacement } from "./layout";

export type ModelsPreview =
  | { count: number; fitsModels: boolean; cached?: boolean }
  | "failed"
  | undefined;

export function watchModelsPlacement(
  projectId: () => string,
  preview: () => ModelsPreview,
  onPlacement: (projectId: string, place: ModelsPlacement) => void,
): void {
  const decision = createMemo<
    | {
        projectId: string;
        count: number | null;
        place: ModelsPlacement;
      }
    | undefined
  >((previous) => {
    const id = projectId();
    const last = previous?.projectId === id ? previous : undefined;
    const reading = preview();
    if (reading === undefined) return last;
    if (reading === "failed")
      return last ?? { projectId: id, count: null, place: "below" };

    const { count, fitsModels } = reading;
    if (last?.count === count) return last;
    const beside = last?.count !== null && fitsModels;
    return {
      projectId: id,
      count,
      place: beside ? "beside" : "below",
    };
  });

  createEffect(
    () => [projectId(), decision()?.place ?? "below"] as const,
    ([id, next]) => {
      onPlacement(id, next);
    },
  );
}
