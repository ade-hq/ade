import { expect, test, type Locator } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { ru } from "../src/i18n/ru";
import {
  addControlCore,
  ago,
  agentTerminal,
  leadRole,
  publishTerminal,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";

function roleStates() {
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
  return { running, stopped };
}

function managedRole(terminal: Common_Terminal): Common_Terminal {
  return {
    ...terminal,
    agent: {
      ...terminal.agent!,
      state: "running",
      notes: ["managed_dialogue"],
      session: {
        ...terminal.agent!.session,
        verification: "verified",
        resumable: true,
      },
    },
  };
}

function headerBoxes(header: Locator) {
  return header.evaluate((head) => {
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
}

test("ADE-1186 the team role header keeps its controls in place @webkit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 950 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const { running, stopped } = roleStates();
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
  const boxes = () => headerBoxes(header);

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

test(
  "ADE-1186 role views, compact header geometry and draft on resize",
  {
    tag: "@webkit",
    annotation: {
      type: "why-widths",
      description:
        "1440 exercises the desktop split and navigation, 390 and 1024 compare header geometry, and 800 checks short-window Start and draft retention.",
    },
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 950 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    const { running, stopped } = roleStates();
    const alternate: Common_Terminal = {
      ...running,
      id: "01a254bc-f780-7002-8002-5eed0000000c",
      title: "Лид",
      title_user: "Лид",
      position: 1,
      agent: { ...running.agent!, role_id: leadRole },
    };
    const solo = managedRole(
      terminals.find((terminal) => terminal.id === agentTerminal)!,
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      terminals: [running, alternate, solo],
      roles: roles.map((role) => {
        if (role.id === leadRole)
          return { ...role, terminal_id: alternate.id, state: "running" };
        if (role.id === workerRole && role.control)
          return {
            ...role,
            control: { ...role.control, started_by: { kind: "owner" } },
          };
        return role;
      }),
      dialogueTurn: null,
    });
    await page.goto(
      "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
    );
    const header = page.locator(".terminal-head");
    const labels = ru.terminal.dialogue;
    const views = header.getByRole("group", {
      name: labels.views,
      exact: true,
    });
    const viewButton = (name: string) =>
      views.getByRole("button", { name, exact: true });
    const terminalView = viewButton(labels.terminalView);
    const dialogueView = viewButton(labels.dialogueView);
    const lettersView = viewButton(ru.terminal.letters.title);
    const panes = page.locator(".terminal-panel > .role-view");
    const terminal = panes.locator(".role-view-terminal");
    const dialogue = panes.locator(".role-view-dialogue");
    const expectSplit = async () => {
      await expect(dialogueView).toHaveAttribute("aria-pressed", "true");
      await expect(terminal).toBeVisible();
      await expect(dialogue).toBeVisible();
      const left = (await terminal.boundingBox())!;
      const right = (await dialogue.boundingBox())!;
      expect(left.x + left.width).toBeLessThan(right.x);
    };

    await page.evaluate(() => document.fonts.ready);
    await expectSplit();
    const terminalTab = (id: string) =>
      header.locator(`.terminal-tab[data-terminal="${id}"]`);
    const agentsTab = page.getByRole("tab", {
      name: ru.projectTabs.tabs.agents,
      exact: true,
    });
    const openRosterTab = async (id: string) => {
      await agentsTab.click();
      await page.locator(`[data-opener="roster:${id}"]`).click();
      await expect(terminalTab(id)).toHaveAttribute("aria-selected", "true");
    };
    await lettersView.click();
    await expect(lettersView).toHaveAttribute("aria-pressed", "true");
    await openRosterTab(alternate.id);
    await expectSplit();
    await page.setViewportSize({ width: 1024, height: 950 });
    await expect(terminalView).toHaveAttribute("aria-pressed", "true");
    await expect(dialogue).toBeHidden();
    await page.setViewportSize({ width: 1440, height: 950 });
    await expectSplit();

    await lettersView.click();
    await expect(lettersView).toHaveAttribute("aria-pressed", "true");
    await agentsTab.click();
    await page
      .locator(".roster-launch")
      .getByRole("button", {
        name: ru.control.role.openTabLabel(running.title),
        exact: true,
      })
      .click();
    await expect(terminalTab(workerTerminal)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expectSplit();

    const splitWidth = (await terminal.boundingBox())!.width;
    const ordinaryHeader = await headerBoxes(header);
    await terminalView.click();
    await expect(terminalView).toHaveAttribute("aria-pressed", "true");
    await expect(dialogue).toBeHidden();
    await expect(terminal).toBeVisible();
    const fullWidth = (await terminal.boundingBox())!.width;
    expect(fullWidth).toBeGreaterThan(splitWidth);
    expect(fullWidth).toBeCloseTo((await panes.boundingBox())!.width, 0);
    await lettersView.click();
    await expect(lettersView).toHaveAttribute("aria-pressed", "true");
    await openRosterTab(alternate.id);
    await expect(terminalView).toHaveAttribute("aria-pressed", "true");
    await expect(dialogue).toBeHidden();
    await terminalTab(workerTerminal).click();
    await dialogueView.click();
    await expectSplit();

    const stop = header.getByRole("button", {
      name: ru.terminal.role.stop,
      exact: true,
    });
    for (const width of [390, 1024]) {
      await page.setViewportSize({ width, height: 950 });
      await expect(dialogueView).toHaveAttribute("aria-pressed", "true");
      await expect(dialogue).toBeVisible();
      await expect(terminal).toBeHidden();
      await page.evaluate(() => document.fonts.ready);
      let runningBoxes: Awaited<ReturnType<typeof headerBoxes>> | undefined;

      for (const state of [running, stopped]) {
        await publishTerminal(page, state);
        if (state === running) await expect(stop).toBeVisible();
        else await expect(stop).toHaveCount(0);

        const reference = await headerBoxes(header);
        const controls = ["switch", "more", "plus", "chevron"] as const;
        for (const control of controls) {
          expect(
            reference[control],
            width + " Dialogue has " + control,
          ).not.toBeNull();
          if (runningBoxes)
            expect(reference[control], width + " stopped " + control).toEqual(
              runningBoxes[control],
            );
        }
        if (state === running) {
          expect(reference.lead, width + " Dialogue has Stop").not.toBeNull();
          runningBoxes = reference;
        }
        for (const view of [terminalView, lettersView, dialogueView]) {
          await view.click();
          await expect(view).toHaveAttribute("aria-pressed", "true");
          const actual = await headerBoxes(header);
          for (const control of controls)
            expect(actual[control], width + " keeps " + control).toEqual(
              reference[control],
            );
          if (state === running) expect(actual.lead).toEqual(reference.lead);
        }
      }
    }

    await page.setViewportSize({ width: 800, height: 600 });
    await expect(header).toHaveAttribute("data-compact", "");
    const startLabel = header
      .locator(".role-tab-lead")
      .getByRole("button", { name: ru.terminal.role.start, exact: true })
      .locator(".role-action-label");
    await expect(startLabel).toBeVisible();
    await expect(startLabel).toHaveText(ru.terminal.role.start);

    await page.setViewportSize({ width: 1440, height: 950 });
    const managed = managedRole(running);
    await publishTerminal(page, managed);
    await expect(views.getByRole("button")).toHaveCount(2);
    await expect(terminalView).toHaveCount(0);
    await expect(dialogueView).toHaveAttribute("aria-pressed", "true");
    await expect(lettersView).toHaveAttribute("aria-pressed", "false");
    await expect(terminal).toBeHidden();
    await expect(
      dialogue.getByRole("button", { name: labels.mode.back, exact: true }),
    ).toBeVisible();
    const managedHeader = await headerBoxes(header);
    expect(managedHeader.switch).not.toBeNull();
    expect(managedHeader.switch!.x + managedHeader.switch!.width).toBeCloseTo(
      managedHeader.contentRight,
      0,
    );
    expect(managedHeader.switch!.x + managedHeader.switch!.width).toBeCloseTo(
      ordinaryHeader.switch!.x + ordinaryHeader.switch!.width,
      0,
    );

    const draft = dialogue.getByRole("textbox", {
      name: labels.composer.label,
      exact: true,
    });
    const message = "Черновик, который ещё не отправлен.";
    await draft.fill(message);
    await page.setViewportSize({ width: 800, height: 600 });
    await expect(dialogueView).toHaveAttribute("aria-pressed", "true");
    await expect(draft).toBeVisible();
    await expect(draft).toHaveValue(message);
    await page.setViewportSize({ width: 1440, height: 950 });
    await expect(dialogueView).toHaveAttribute("aria-pressed", "true");
    await expect(draft).toHaveValue(message);

    await page.goto(
      "/?project=" + singleId + "&tab=terminals&terminal=" + agentTerminal,
    );
    await expect(terminalTab(agentTerminal)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(dialogue).toBeVisible();
    await expect(terminal).toBeHidden();
    await expect(header.locator(".role-views")).toHaveCount(0);

    await publishTerminal(page, {
      ...solo,
      state: stopped.state,
      exit: stopped.exit,
      agent: { ...solo.agent!, state: "ended" },
    });
    await expect(views.getByRole("button")).toHaveCount(2);
    await expect(dialogueView).toHaveAttribute("aria-pressed", "true");
    await expect(terminalView).toHaveAttribute("aria-pressed", "false");
    const stoppedSoloHeader = await headerBoxes(header);
    expect(stoppedSoloHeader.switch).not.toBeNull();

    await terminalView.click();
    await expect(terminalView).toHaveAttribute("aria-pressed", "true");
    await expect(terminal.locator(".stopped-role")).toBeVisible();
    await expect(dialogue).toBeHidden();
    expect((await headerBoxes(header)).switch).toEqual(
      stoppedSoloHeader.switch,
    );

    await dialogueView.click();
    await expect(dialogueView).toHaveAttribute("aria-pressed", "true");
    await expect(dialogue).toBeVisible();
    await expect(terminal).toBeHidden();
    expect((await headerBoxes(header)).switch).toEqual(
      stoppedSoloHeader.switch,
    );
  },
);
