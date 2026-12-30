import { expect, test } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { ru } from "../src/i18n/ru";
import {
  addControlCore,
  ago,
  publishTerminal,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";

test("ADE-1186 the team role header keeps its controls in place @webkit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 950 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const source = terminals.find((terminal) => terminal.id === workerTerminal)!;
  const running: Common_Terminal = {
    ...source,
    agent: { ...source.agent!, state: "running" },
  };
  const stopped: Common_Terminal = {
    ...running,
    state: "exited",
    agent: { ...running.agent!, state: "ended" },
    exit: {
      reason: "closed",
      at: ago(1),
      forced: false,
      status: { kind: "unix_code", code: 0 },
    },
  };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [running],
  });
  await page.goto(
    "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
  );
  const header = page.locator(".terminal-head");
  await expect(
    header.locator(".terminal-tab[aria-selected=true]"),
  ).toHaveAttribute("data-terminal", workerTerminal);
  await page.evaluate(async () => {
    await document.fonts.ready;
  });

  const labels = ru.terminal.dialogue;
  const group = header.getByRole("group", { name: labels.views, exact: true });
  const viewButton = (name: string) =>
    group.getByRole("button", { name, exact: true });
  const letters = header.getByRole("button", {
    name: ru.terminal.letters.title,
    exact: true,
  });
  const stop = header.getByRole("button", {
    name: ru.terminal.role.stop,
    exact: true,
  });
  const boxes = () =>
    header.evaluate((head) => {
      const origin = head.getBoundingClientRect();
      const style = getComputedStyle(head);
      const contentRight =
        origin.width -
        parseFloat(style.borderRightWidth) -
        parseFloat(style.paddingRight);
      const box = (selector: string) => {
        const rect = head.querySelector(selector)?.getBoundingClientRect();
        return rect?.width && rect.height
          ? {
              x: rect.x - origin.x,
              y: rect.y - origin.y,
              width: rect.width,
              height: rect.height,
            }
          : null;
      };
      return {
        contentRight,
        switch: box(".role-views"),
        more: box(".role-tab-more"),
        plus: box(".terminals-bar > .terminal-new"),
        chevron: box(".terminals-bar > .more-menu > button"),
        lead: box(".role-tab-lead > .role-tab-action > button"),
      };
    });

  let runningBoxes: Awaited<ReturnType<typeof boxes>> | undefined;
  for (const state of ["running", "stopped"] as const) {
    if (state === "running") {
      await expect(stop).toBeVisible();
    } else {
      await publishTerminal(page, stopped);
      await expect(stop).toHaveCount(0);
    }
    await letters.click();
    await expect(letters).toHaveAttribute("aria-pressed", "true");
    const reference = await boxes();
    for (const name of ["switch", "more", "plus", "chevron"] as const) {
      expect(reference[name], state + " Letters has " + name).not.toBeNull();
    }
    if (reference.switch) {
      const { x, y, width, height } = reference.switch;
      expect
        .soft(
          Math.abs(x + width - reference.contentRight),
          state + " switch at header content right",
        )
        .toBeLessThanOrEqual(1);
      for (const control of ["more", "plus", "chevron"] as const) {
        const peer = reference[control];
        if (peer) {
          expect
            .soft(
              Math.abs(y + height / 2 - (peer.y + peer.height / 2)),
              state + " switch in the same row as " + control,
            )
            .toBeLessThanOrEqual(1);
        }
      }
    }
    if (state === "running") {
      expect(reference.lead, "running Letters has Stop").not.toBeNull();
      runningBoxes = reference;
    } else if (runningBoxes) {
      for (const control of ["switch", "more", "plus", "chevron"] as const) {
        expect
          .soft(reference[control], "running and stopped Letters " + control)
          .toEqual(runningBoxes[control]);
      }
    }

    for (const name of [labels.terminalView, labels.dialogueView]) {
      await viewButton(name).click();
      await expect(letters).toHaveAttribute("aria-pressed", "false");
      const current = await boxes();
      for (const control of ["switch", "more", "plus", "chevron"] as const) {
        expect
          .soft(current[control], [state, name, control].join(" "))
          .toEqual(reference[control]);
      }
      if (state === "running") {
        expect
          .soft(current.lead, name + " Stop keeps its box")
          .toEqual(reference.lead);
      }
      await letters.click();
      await expect(letters).toHaveAttribute("aria-pressed", "true");
    }
  }
});
