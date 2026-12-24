// Probe, not for merge: what a window start asks the core, by operation.
import { expect, test } from "@playwright/test";
import { addControlCore, teamProject } from "./support/control-core";

for (const [name, extra] of [
  ["plain", {}],
  ["offers more", { createProject: true, ownerPages: true }],
] as const)
  test(`requests of a window start, ${name}`, async ({ page }) => {
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      ...extra,
    });
    await page.addInitScript(() => {
      const asked: string[] = [];
      const bridge = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke(command: string, args: unknown): Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const { invoke } = bridge;
      bridge.invoke = (command, args) => {
        if (command === "core_send") {
          const frame = JSON.parse(
            new TextDecoder().decode((args as Uint8Array).subarray(1)),
          ) as { t: string; op?: string };
          if (frame.t === "req") asked.push(String(frame.op));
        }
        return invoke(command, args);
      };
      Object.assign(window, { adeAsked: asked });
    });
    await page.goto("/");
    await expect(
      page.locator(`[data-project-id="${teamProject.id}"]`),
    ).toBeVisible();
    await page.waitForTimeout(3000);
    const asked = await page.evaluate(
      () => Reflect.get(window, "adeAsked") as string[],
    );
    console.log(
      `PROBE-638 ${name}: ${String(asked.length)} requests: ${asked.join(", ")}`,
    );
  });
