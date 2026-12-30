import { expect, test, type Locator } from "@playwright/test";
import type { Result, ServerFrame } from "../src/ipc/wire";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  releaseAnswers,
} from "./support/late-answer";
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
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import { nothingWaits } from "./support/waiting-core";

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

test("ADE-1186 a focused view button keeps focus on rename @webkit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const { running } = roleStates();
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
  const terminal = page.locator(
    ".terminal-head .role-views [data-view=terminal]",
  );
  await terminal.focus();
  await expect(terminal).toBeFocused();

  const title = "Renamed worker";
  await publishTerminal(page, { ...running, title, title_user: title });
  await expect(
    page.locator(".terminal-tab[aria-selected=true] .terminal-tab-name"),
  ).toContainText(title);
  await expect(terminal).toBeFocused();
});

test("ADE-1186 Output dismisses the role menu at 800×600 @webkit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 800, height: 600 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const { running } = roleStates();
  await addLateAnswers(page, "terminal.attach");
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

  // An attached terminal puts its real toolbar in the compact role header.
  await answerIsLate(page);
  const attachment: Result<"terminal.attach"> = {
    stream: 1,
    mode: "control",
    mode_used: "snapshot",
    generation: running.generation,
    state: running.state,
    size: running.size,
    size_owner: false,
    output_epoch: running.output_epoch,
    seq_head: 0,
  };
  await answerWith(page, "terminal.attach", attachment);
  await answerWith(page, "terminal.resize", { size: running.size });
  await releaseAnswers(page);
  await page.evaluate(
    (snapshot) => {
      const { ADE_LATE_ANSWERS } = window as unknown as {
        ADE_LATE_ANSWERS: { publish: (frame: ServerFrame) => void };
      };
      ADE_LATE_ANSWERS.publish(snapshot);
    },
    {
      t: "evt",
      name: "stream.snapshot",
      stream: attachment.stream,
      data: {
        snap: 1,
        seq: 0,
        generation: attachment.generation,
        ...attachment.size,
        encoding: "vt-replay-1",
        bytes: 0,
      },
    } satisfies ServerFrame,
  );

  const header = page.locator(".terminal-head");
  await expect(header).toHaveAttribute("data-compact", "");
  const actions = header.locator(".role-tab-actions");
  const more = actions.getByRole("button", {
    name: ru.terminal.role.more,
    exact: true,
  });
  const menu = actions.locator(".role-tab-menu");
  const output = actions.locator(".terminal-tools-slot").getByRole("button", {
    name: ru.terminal.output.title,
    exact: true,
  });
  await expect(output).toBeVisible();

  await more.press("Enter");
  await expect(menu).toBeVisible();
  await expect(more).toBeFocused();
  // Output is the last toolbar button before More in the DOM.
  await page.keyboard.press("Shift+Tab");
  await expect(output).toBeFocused();
  await expect(menu).toBeHidden();
  await expect(more).toHaveAttribute("aria-expanded", "false");
  await expect(output).toHaveAttribute("aria-expanded", "false");

  await more.click();
  await expect(menu).toBeVisible();
  await output.click();
  await expect(menu).toBeHidden();
  await expect(more).toHaveAttribute("aria-expanded", "false");
  await expect(output).toHaveAttribute("aria-expanded", "true");
});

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

for (const [language, catalog] of [
  ["ru", ru],
  ["en", en],
] as const) {
  test(
    `ADE-1186 stopped header controls fit at 800×600 (${language})`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-languages",
        description:
          "Start and the view buttons have different localized widths.",
      },
    },
    async ({ page }) => {
      await page.setViewportSize({ width: 800, height: 600 });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      const { stopped } = roleStates();
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        terminals: [stopped],
        dialogueTurn: null,
      });
      await page.goto(
        "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
      );
      const header = page.locator(".terminal-head");
      await expect(header).toHaveAttribute("data-compact", "");
      await expect(
        header.locator(".terminal-tab[aria-selected=true]"),
      ).toHaveAttribute("data-terminal", workerTerminal);
      const labels = catalog.terminal;
      const group = header.getByRole("group", {
        name: labels.dialogue.views,
        exact: true,
      });
      const viewButton = (name: string) =>
        group.getByRole("button", { name, exact: true });
      const terminal = viewButton(labels.dialogue.terminalView);
      const start = header.locator(".role-tab-lead").getByRole("button", {
        name: labels.role.start,
        exact: true,
      });
      const details = header.getByRole("button", {
        name: labels.role.details,
        exact: true,
      });
      const menu = header.locator(".role-tab-more");
      const label = start.locator(".role-action-label");
      const icon = start.locator("svg.icon");
      const box = async (part: Locator) => {
        await expect(part).toBeVisible();
        await expect(part).toBeInViewport({ ratio: 1 });
        const rect = await part.boundingBox();
        if (!rect) throw new Error("A visible header element has no box");
        return rect;
      };
      type Box = Awaited<ReturnType<typeof box>>;
      const inside = (part: Box, room: Box) => {
        expect(part.x).toBeGreaterThanOrEqual(room.x);
        expect(part.y).toBeGreaterThanOrEqual(room.y);
        expect(part.x + part.width).toBeLessThanOrEqual(room.x + room.width);
        expect(part.y + part.height).toBeLessThanOrEqual(room.y + room.height);
      };
      const clear = (a: Box, b: Box) =>
        a.x + a.width <= b.x ||
        b.x + b.width <= a.x ||
        a.y + a.height <= b.y ||
        b.y + b.height <= a.y;

      await terminal.click();
      await expect(terminal).toHaveAttribute("aria-pressed", "true");
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await box(group);
      const reference = await headerBoxes(header);
      expect(reference.switch).not.toBeNull();
      for (const [view, name] of [
        ["dialogue", labels.dialogue.dialogueView],
        ["letters", labels.letters.title],
      ] as const) {
        const button = viewButton(name);
        await button.click();
        await expect(button).toHaveAttribute("aria-pressed", "true");
        await expect(terminal).toHaveAttribute("aria-pressed", "false");
        await expect(
          page.locator(
            view === "dialogue" ? ".role-view-dialogue" : ".agent-letters",
          ),
        ).toBeVisible();
        await box(group);
        expect((await headerBoxes(header)).switch).toEqual(reference.switch);
        await expect(label).toHaveText(labels.role.start);
        const [card, action, labelBox, iconBox, about, more] =
          await Promise.all([
            box(header),
            box(start),
            box(label),
            box(icon),
            box(details),
            box(menu),
          ]);
        inside(labelBox, action);
        inside(iconBox, action);
        expect(iconBox.x + iconBox.width).toBeLessThanOrEqual(labelBox.x);
        for (const part of [action, about, more]) inside(part, card);
        expect(clear(action, about), "Start clears Details").toBe(true);
        expect(clear(action, more), "Start clears More").toBe(true);
        expect(clear(about, more), "Details clears More").toBe(true);
        expect(
          await label.evaluate((element) => {
            const room = element.getBoundingClientRect();
            const range = document.createRange();
            range.selectNodeContents(element);
            const lines = [...range.getClientRects()];
            return (
              lines.length === 1 &&
              element.scrollWidth <= element.clientWidth &&
              element.scrollHeight <= element.clientHeight &&
              lines.every(
                (line) =>
                  line.left >= room.left &&
                  line.right <= room.right &&
                  line.top >= room.top &&
                  line.bottom <= room.bottom,
              )
            );
          }),
          "the full Start label fits at its rendered width",
        ).toBe(true);
        // A visible box can still be underneath another control.
        await details.click({ trial: true });
      }
    },
  );
}

// Disposable hosted capture for ADE-1186 v7.
const captureViewports = [
  { locale: "ru", width: 800, height: 600 },
  { locale: "en", width: 800, height: 600 },
  { locale: "ru", width: 1200, height: 950 },
  { locale: "ru", width: 1440, height: 950 },
] as const;

for (const { locale, width, height } of captureViewports) {
  test(
    `ADE-1186 capture ${locale} ${width}x${height}`,
    { tag: "@webkit" },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height });
      await page.addInitScript((language) => {
        localStorage.setItem("ade.ui.language.v1", language);
      }, locale);

      const { running, stopped } = roleStates();
      const states =
        height === 600
          ? (["stopped"] as const)
          : (["running", "stopped"] as const);
      const initial = height === 600 ? stopped : running;
      const labels = locale === "ru" ? ru : en;
      const prompt =
        locale === "ru"
          ? "Проверь поиск по архиву."
          : "Check the archive search.";
      const reply =
        locale === "ru"
          ? "Проверил поиск по архиву. Дубликатов больше нет."
          : "I checked the archive search. There are no duplicates.";
      const letter =
        locale === "ru"
          ? "Результаты проверки можно передать на ревью."
          : "The results are ready for review.";
      const { waiting, approvals } = nothingWaits();
      await addControlCore(page, {
        available: true,
        approvals,
        sessions: [],
        consents: [],
        waiting: {
          ...waiting,
          terminals: [initial],
          roleMail: { pageSize: 30, updates: [] },
          thread: [
            {
              id: "01a254bc-f780-7041-8041-000000001186",
              project_id: teamId,
              origin: {
                installation_id: "01a254bc-f780-7041-8041-000000000001",
              },
              task_id: null,
              kind: "note",
              notice: null,
              from: { kind: "role", role_id: leadRole },
              to: { kind: "role", role_id: workerRole },
              text: letter,
              sent_at: ago(1),
              reply_to: null,
              delivery: {
                state: "delivered",
                reach: "on_read",
                deliveries: 1,
                delivered_at: ago(1),
                acked_at: null,
                failed: null,
                nudge: null,
              },
            },
          ],
        },
        terminalSnapshot: "$ git status --short\r\n M src/search.ts\r\n$ ",
        dialogueTurn: null,
        dialogueItems: [prompt, reply].map((text, index) => ({
          kind: "message",
          role: index === 0 ? "user" : "assistant",
          text,
          offset: index * 100,
          n: 0,
          at: ago(3 - index),
          truncated: false,
        })),
      });
      await page.goto(
        "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
      );

      const header = page.locator(".terminal-head");
      await expect(
        header.locator(".terminal-tab[aria-selected=true]"),
      ).toHaveAttribute("data-terminal", workerTerminal);
      const stop = header.getByRole("button", {
        name: labels.terminal.role.stop,
        exact: true,
      });
      const terminal = page.locator(".role-view-terminal");
      const dialogue = page.locator(".role-view-dialogue");
      const mail = page.locator(".agent-letters");
      for (const state of states) {
        if (state === "running") {
          await expect(stop).toBeVisible();
        } else if (initial !== stopped) {
          await publishTerminal(page, stopped);
          await expect(stop).toHaveCount(0);
        }

        for (const view of ["terminal", "dialogue", "letters"] as const) {
          const button = header.locator(`.role-views > [data-view="${view}"]`);
          await button.click();
          await expect(button).toHaveAttribute("aria-pressed", "true");

          if (view === "terminal") {
            await expect(dialogue).toBeHidden();
            if (state === "running")
              await expect(
                terminal.locator(".terminal-screen"),
              ).toHaveAttribute("data-attachment", "attached");
            else await expect(terminal.locator(".stopped-role")).toBeVisible();
          } else if (view === "dialogue") {
            await expect(
              dialogue.getByText(reply, { exact: true }),
            ).toBeVisible();
          } else {
            await expect(mail.getByText(letter, { exact: true })).toBeVisible();
          }

          await header.scrollIntoViewIfNeeded();
          await page.evaluate(() => document.fonts.ready);
          await shot(page, {
            path: info.outputPath(
              `ade-1186-${locale}-${width}x${height}-${state}-${view}.png`,
            ),
            animations: "disabled",
          });
        }
      }
      await expectColumns(page);
    },
  );
}
