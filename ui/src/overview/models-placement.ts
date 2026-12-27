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
        locked: boolean;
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

    const { count, fitsModels } = reading;
    // Status rows can gain quota windows after the first reply. They can move
    // Models beside Deploy once, while a failed first read stays below.
    if (last?.count === count && (last.locked || !fitsModels)) return last;
    const beside = last?.count !== null && fitsModels;
    return {
      projectId: id,
      count,
      place: beside ? "beside" : "below",
      locked: last?.count === null || beside,
    };
  });

  const place = createMemo(() => decision()?.place ?? "below");
  createEffect(
    () => [projectId(), place()] as const,
    ([id, next]) => {
      onPlacement(id, next);
    },
  );
}
