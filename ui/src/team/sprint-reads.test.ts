import { createRoot, createSignal, flush } from "solid-js";
import { expect, it, vi } from "vitest";
import { createSprints } from "./sprints";

it("reads sprints in the foreground when the tasks tab opens", async () => {
  const unused = () => {
    throw new Error("Only the sprint list is used");
  };
  const list = vi.fn(async () => []);
  const scene = createRoot((dispose) => {
    const [open, setOpen] = createSignal(false);
    const sprints = createSprints({
      list,
      get: unused,
      create: unused,
      update: unused,
      start: unused,
      preview: unused,
      complete: unused,
    });
    sprints.watch(open);
    return { dispose, setOpen, sprints };
  });
  try {
    flush();
    expect(list).not.toHaveBeenCalled();
    scene.setOpen(true);
    flush();
    expect(list).toHaveBeenCalledExactlyOnceWith(
      false,
      expect.any(AbortSignal),
    );
    scene.sprints.invalidate();
    flush();
    await vi.waitFor(() => {
      expect(list).toHaveBeenCalledTimes(2);
      expect(list).toHaveBeenLastCalledWith(true, expect.any(AbortSignal));
    });
    scene.setOpen(false);
    flush();
    scene.sprints.invalidate();
    flush();
    expect(list).toHaveBeenCalledTimes(2);
    scene.setOpen(true);
    flush();
    await vi.waitFor(() => {
      expect(list).toHaveBeenCalledTimes(3);
      expect(list).toHaveBeenLastCalledWith(false, expect.any(AbortSignal));
    });
  } finally {
    scene.dispose();
  }
});
