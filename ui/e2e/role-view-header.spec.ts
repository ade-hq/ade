import { shot } from "./support/core-build";
import { writeFile } from "node:fs/promises";
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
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
  publishRole,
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

async function expectResumableControlsFit(
  surface: Locator,
  selectors: string,
  context: string,
) {
  const { layout, boxes } = await surface.evaluate((element, selectors) => {
    const inside = (part: DOMRect, room: DOMRect) =>
      part.left >= room.left &&
      part.right <= room.right &&
      part.top >= room.top &&
      part.bottom <= room.bottom;
    const overlaps = (a: DOMRect, b: DOMRect) =>
      a.left < b.right &&
      b.left < a.right &&
      a.top < b.bottom &&
      b.top < a.bottom;
    const room = element.getBoundingClientRect();
    const viewportWidth = document.documentElement.clientWidth;
    const parts = [...element.querySelectorAll(selectors)]
      .map((part) => ({
        part,
        name: part.getAttribute("aria-label") || part.textContent!.trim(),
        box: part.getBoundingClientRect(),
      }))
      .filter(({ box }) => box.width > 0 && box.height > 0);
    const outside = parts
      .filter(({ part, box }) => {
        const group = part.closest(".role-views");
        return (
          !inside(box, room) ||
          box.left < 0 ||
          box.right > viewportWidth ||
          (group && !inside(box, group.getBoundingClientRect()))
        );
      })
      .map(({ name }) => name);
    const collisions = parts.flatMap(({ name, box }, index) =>
      parts
        .slice(index + 1)
        .filter((other) => overlaps(box, other.box))
        .map((other) => [name, other.name]),
    );
    const crowdedTitle = parts
      .filter(({ part, box }) => {
        const title = part.closest(".role-tab-title");
        return title && !inside(box, title.getBoundingClientRect());
      })
      .map(({ name }) => name);
    const clippedIcons: string[] = [];
    const clippedLabels: string[] = [];
    const brokenWords: string[] = [];
    const range = document.createRange();
    for (const { part, name, box } of parts) {
      const label = part.querySelector(".role-action-label") ?? part;
      const labelBox = label.getBoundingClientRect();
      if (label !== part) {
        if (!inside(labelBox, box)) clippedLabels.push(name);
        const icon = part.querySelector("svg.icon")?.getBoundingClientRect();
        if (icon && (!inside(icon, box) || overlaps(icon, labelBox))) {
          clippedIcons.push(name);
        }
      }
      if (
        !part.matches(
          ".role-tab-start-actions button, .role-views button, .role-tab-state, .client-name, .role-tab-title > h5:not(.visually-hidden)",
        )
      ) {
        continue;
      }
      // Allow a phrase to wrap at spaces. A whole word must fit on one line.
      const words = document.createTreeWalker(label, NodeFilter.SHOW_TEXT);
      while (words.nextNode()) {
        const node = words.currentNode;
        if (node.parentElement?.closest(".visually-hidden")) continue;
        for (const word of (node.textContent ?? "").matchAll(/\S+/gu)) {
          range.setStart(node, word.index);
          range.setEnd(node, word.index + word[0].length);
          const lines = [...range.getClientRects()];
          if (
            lines.length !== 1 ||
            lines.some((line) => !inside(line, labelBox) || !inside(line, box))
          ) {
            brokenWords.push(`${name}: ${word[0]}`);
          }
        }
      }
    }
    const terminal =
      element.closest(".terminal-head") ??
      element.querySelector(".terminal-head");
    const boxes = {
      compact: terminal?.hasAttribute("data-compact"),
      room: room.toJSON(),
      viewportWidth,
      group: element
        .querySelector(".role-views")
        ?.getBoundingClientRect()
        .toJSON(),
      controls: parts.map(({ name, box }) => [name, box.toJSON()]),
    };
    return {
      boxes,
      layout: {
        horizontalOverflow: element.scrollWidth - element.clientWidth,
        outside,
        collisions,
        crowdedTitle,
        clippedIcons,
        clippedLabels,
        brokenWords,
      },
    };
  }, selectors);
  console.log("ADE1186 HEADER", context, JSON.stringify(boxes));

  expect.soft(layout, context).toEqual({
    horizontalOverflow: 0,
    outside: [],
    collisions: [],
    crowdedTitle: [],
    clippedIcons: [],
    clippedLabels: [],
    brokenWords: [],
  });
}

for (const [language, catalog] of [
  ["ru", ru],
  ["en", en],
] as const) {
  for (const managed of [false, true]) {
    for (const [width, height] of [
      [800, 600],
      [1024, 950],
      [1200, 900],
      ...(language === "ru"
        ? [
            [800, 900],
            [430, 932],
          ]
        : []),
    ] as const) {
      test(
        `ADE-1186 stopped resumable Claude controls fit at ${width}×${height} (${language}, ${managed ? "managed" : "unmanaged"})`,
        {
          tag: "@webkit",
          annotation: [
            {
              type: "why-widths",
              description:
                "The compact header at 800×600, narrow rows at 430 and 800×900, project rail at 1024 and split at 1200 leave different room for the actions.",
            },
            {
              type: "why-languages",
              description:
                "The two launch labels and the view switch need different widths in Russian and English.",
            },
          ],
        },
        async ({ page }) => {
          await page.setViewportSize({ width, height });
          await page.addInitScript(
            (value) => localStorage.setItem("ade.ui.language.v1", value),
            language,
          );
          const { stopped } = roleStates();
          const agent = stopped.agent!;
          const session = {
            ...agent.session,
            verification: "verified" as const,
            resumable: true,
          };
          const compact = width === 800 && height === 600;
          await addControlCore(page, {
            available: true,
            approvals: [],
            sessions: [],
            consents: [],
            ...(compact
              ? {
                  roles: roles.map((role) =>
                    role.id === workerRole
                      ? endedWorker(stopped, session)
                      : role,
                  ),
                }
              : {}),
            terminals: [
              {
                ...stopped,
                agent: {
                  ...agent,
                  notes: managed ? ["managed_dialogue"] : [],
                  session,
                },
              },
            ],
            dialogueTurn: null,
          });
          await page.goto(
            "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
          );

          const labels = catalog.terminal;
          const header = page.locator(".terminal-head");
          const roleHeader = header.locator(".role-tab-header");
          const tab = header.locator(".terminal-tab[aria-selected=true]");
          await expect(tab).toHaveAttribute("data-terminal", workerTerminal);
          await expect(tab).toHaveAttribute("data-state", "exited");
          const tabName = tab.locator(".terminal-tab-name");
          await expect(tabName).toHaveText(
            labels.option(stopped.title, stopped.position),
          );
          if (compact) {
            await expect(
              roleHeader.locator(
                '.role-summary > .role-tab-state[data-launch="unverified"]',
              ),
            ).toHaveCount(0);
            await expect(header).toHaveAttribute("data-compact", "");
            await expect(
              roleHeader.getByRole("button", {
                name: labels.role.details,
                exact: true,
              }),
            ).toBeVisible();
          } else {
            await expect(
              roleHeader.locator(".role-tab-title .client-name"),
            ).toBeVisible();
          }

          const group = header.getByRole("group", {
            name: labels.dialogue.views,
            exact: true,
          });
          await expect(group.getByRole("button")).toHaveCount(managed ? 2 : 3);
          const names = {
            dialogue: labels.dialogue.dialogueView,
            terminal: labels.dialogue.terminalView,
            letters: labels.letters.title,
          };
          const continueName = managed
            ? labels.dialogue.mode.continueTerminal
            : labels.dialogue.mode.continueDialogue;
          const terminal = page.locator(".role-view-terminal");
          const dialogue = page.locator(".role-view-dialogue");
          const letters = page.locator(".agent-letters");
          const fixedControls = ["switch", "more", "plus", "chevron"] as const;
          const actionButtons = ".role-tab-start-actions button";
          const roleParts = [
            actionButtons,
            ".role-tab-more",
            ".terminals-bar > .terminal-new",
            ".terminals-bar > .more-menu > button",
            ".role-views > button",
            ".role-summary > .role-details > button",
            ".role-summary > .role-tab-state",
            ".role-tab-title > :is(.client-name, .role-tab-state)",
            ".role-tab-title > h5:not(.visually-hidden)",
          ].join(", ");
          const titlePlacement = () =>
            tabName.evaluate((name) => {
              const head = name.closest(".terminal-head")!;
              const { x, y, width, height } = name.getBoundingClientRect();
              return {
                x,
                y: y - head.getBoundingClientRect().y,
                width,
                height,
              };
            });
          let reference:
            | {
                controls: Awaited<ReturnType<typeof headerBoxes>>;
                title: Awaited<ReturnType<typeof titlePlacement>>;
              }
            | undefined;

          for (const view of ["dialogue", "terminal", "letters"] as const) {
            if (managed && view === "terminal") continue;
            await test.step(names[view], async () => {
              const button = group.getByRole("button", {
                name: names[view],
                exact: true,
              });
              await button.click();
              await expect(button).toHaveAttribute("aria-pressed", "true");
              await expect(
                group.getByRole("button", { pressed: true }),
              ).toHaveCount(1);
              await expect(
                roleHeader.locator(".role-tab-state[data-state=ended]:visible"),
              ).toHaveCount(1);

              const showTerminal =
                view === "terminal" ||
                (view === "dialogue" && !managed && width === 1200);
              await expect(terminal).toBeVisible({ visible: showTerminal });
              await expect(dialogue).toBeVisible({
                visible: view === "dialogue",
              });
              await expect(letters).toBeVisible({
                visible: view === "letters",
              });

              // At 1200 the unmanaged split puts both launch actions in the
              // stopped terminal card. The header controls still stay put.
              const surface = showTerminal
                ? terminal.locator(".stopped-role")
                : roleHeader;
              const actions = surface.locator(".role-tab-start-actions");
              const start = actions.getByRole("button", {
                name: labels.role.start,
                exact: true,
              });
              await expect(start).toBeVisible();
              await expect(start.locator("svg.icon")).toBeVisible();
              await expect(start.locator(".role-action-label")).toHaveText(
                labels.role.start,
              );
              const alternate = actions.getByRole("button", {
                name: continueName,
                exact: true,
              });
              if (view === "letters") {
                await expect(alternate).toHaveCount(0);
              } else {
                await expect(alternate).toBeVisible();
              }
              await page.evaluate(() => document.fonts.ready);

              const controls = await headerBoxes(header);
              const title = await titlePlacement();
              for (const control of fixedControls) {
                expect(
                  controls[control],
                  `${view} has ${control}`,
                ).not.toBeNull();
              }
              const switchBox = controls.switch!;
              expect
                .soft(
                  Math.abs(
                    switchBox.x + switchBox.width - controls.contentRight,
                  ),
                  `${view} switch at header content right`,
                )
                .toBeLessThanOrEqual(1);
              expect
                .soft(title.width, `${view} role name width`)
                .toBeGreaterThan(0);
              expect
                .soft(
                  await tabName.evaluate(
                    (name) => name.scrollWidth - name.clientWidth,
                  ),
                  `${view} role name fits its tab`,
                )
                .toBeLessThanOrEqual(0);
              if (reference) {
                for (const control of fixedControls) {
                  expect
                    .soft(controls[control], `${view} ${control} placement`)
                    .toEqual(reference.controls[control]);
                }
                expect
                  .soft(title, `${view} role name placement`)
                  .toEqual(reference.title);
              } else {
                reference = { controls, title };
              }

              await expectResumableControlsFit(
                roleHeader,
                roleParts,
                `${view} header`,
              );
              if (showTerminal) {
                await expectResumableControlsFit(
                  surface,
                  actionButtons,
                  `${view} stopped terminal card`,
                );
              }
            });
          }
        },
      );
    }
  }
}

function endedWorker(
  stopped: Common_Terminal,
  session: NonNullable<Common_Terminal["agent"]>["session"],
) {
  const worker = roles.find(({ id }) => id === workerRole)!;
  return {
    ...worker,
    state: "ended" as const,
    session,
    control: {
      ...worker.control!,
      launch: {
        state: "exited" as const,
        generation: stopped.generation,
        spawned_at: stopped.created_at,
        at: stopped.exit!.at,
      },
    },
  };
}

test("ADE-1186 compact launch warning clears after exit @webkit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 800, height: 600 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const { running, stopped } = roleStates();
  const agent = {
    ...running.agent!,
    session_mode: "resume" as const,
    session: {
      ...running.agent!.session,
      verification: "verified" as const,
      resumable: true,
    },
  };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [{ ...running, agent }],
    dialogueTurn: null,
  });
  await page.goto(
    "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
  );

  const labels = ru.terminal;
  const head = page.locator(".terminal-head[data-compact]");
  const header = head.locator(".role-tab-header[data-view-switch]");
  const dialogue = header
    .locator(".role-views")
    .getByRole("button", { name: labels.dialogue.dialogueView, exact: true });
  await dialogue.click();
  await expect(dialogue).toHaveAttribute("aria-pressed", "true");
  const state = header.locator(".role-summary > .role-tab-state");
  const facts = header.locator(".role-summary > .role-tab-facts");
  const actions = header.locator(".role-tab-actions");
  const layoutParts = [
    ".role-tab-start-actions button",
    ".role-tab-more",
    ".terminals-bar > .terminal-new",
    ".terminals-bar > .more-menu > button",
    ".role-views > button",
    ".role-summary > .role-details > button",
    ".role-summary > .role-tab-state",
    ".role-summary > .role-tab-facts",
  ].join(", ");

  await expect(state).toHaveAttribute("data-launch", "unverified");
  await expect(facts).toHaveCount(0);
  // The exit publishes terminal.updated before role.updated for this generation.
  await publishTerminal(page, {
    ...stopped,
    agent: { ...agent, state: "ended" },
  });
  const buttons = actions.locator(".role-tab-start-actions");
  await expect(buttons.getByRole("button")).toHaveCount(2);
  await expect(
    buttons.getByRole("button", {
      name: labels.dialogue.mode.continueDialogue,
      exact: true,
    }),
  ).toBeVisible();
  await expect(state).toHaveAttribute("data-state", "ended");
  await expect(state).toHaveAttribute("data-launch", "unverified");
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await expectResumableControlsFit(header, layoutParts, "warning during exit");

  await publishRole(page, endedWorker(stopped, agent.session));
  await expect(state).not.toHaveAttribute("data-launch", "unverified");
  await expect(buttons.getByRole("button")).toHaveCount(2);
  await expectResumableControlsFit(header, layoutParts, "after role update");
});

const f3Viewports = [
  { width: 800, height: 900 },
  { width: 430, height: 932 },
] as const;
const f3Compact = { width: 800, height: 600 };
const f3DialogueLine = "Проверка завершена. Результаты готовы.";
const f3Account = "Claude, основной";
const f3Labels = ru.terminal;

async function openF3RunningRole(
  page: Page,
  viewport: { width: number; height: number },
) {
  await page.setViewportSize(viewport);
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const { running } = roleStates();
  const agent = running.agent!;
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [
      {
        ...running,
        agent: {
          ...agent,
          session: { ...agent.session, verification: "verified" },
        },
      },
    ],
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            state: "running",
            ...(role.control
              ? { control: { ...role.control, launch: null } }
              : {}),
          }
        : role,
    ),
    dialogueTurn: null,
    dialogueItems: [
      {
        kind: "message",
        offset: 0,
        n: 0,
        at: ago(1),
        role: "assistant",
        text: f3DialogueLine,
        truncated: false,
      },
    ],
  });
  await page.goto(
    "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
  );

  const header = page.locator(".terminal-head[data-role]");
  const views = header.getByRole("group", {
    name: f3Labels.dialogue.views,
    exact: true,
  });
  const dialogue = page.locator(".role-view-dialogue");
  const selectView = async (name: string) => {
    const button = views.getByRole("button", { name, exact: true });
    await button.click();
    await expect(button).toHaveAttribute("aria-pressed", "true");
    if (name === f3Labels.dialogue.dialogueView) {
      await expect(dialogue.getByRole("log")).toContainText(f3DialogueLine);
      await expect(dialogue).toBeVisible();
    } else {
      await expect(dialogue).toBeHidden();
    }
    await f3Paint(page);
  };
  await expect(
    header.locator(".terminal-tab[aria-selected=true]"),
  ).toHaveAttribute("data-terminal", workerTerminal);
  await expect(
    header.getByRole("button", { name: f3Labels.role.stop, exact: true }),
  ).toBeEnabled();
  await expect(views.getByRole("button")).toHaveCount(3);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  return { header, selectView };
}

async function f3Paint(page: Page) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
}

const f3RunningParts = {
  header: ".role-tab-header",
  selectedTab: ".terminal-tab[aria-selected=true]",
  accounts: ".tab-accounts-menu > button",
  client: ".role-tab-title > .client-name",
  state: ".role-tab-title > .role-tab-state",
  facts: ".role-tab-metadata",
  stop: ".role-tab-lead .role-tab-action > button",
  more: ".role-tab-more",
  plus: ".terminals-bar > .terminal-new",
  chevron: ".terminals-bar > .more-menu > button",
  switch: ".role-views",
  terminal: '.role-views > [data-view="terminal"]',
  dialogue: '.role-views > [data-view="dialogue"]',
  letters: '.role-views > [data-view="letters"]',
};
const f3HitParts = [
  "accounts",
  "stop",
  "more",
  "plus",
  "chevron",
  "terminal",
  "dialogue",
  "letters",
];

function f3RunningLayout(header: Locator) {
  return header.evaluate(
    (head, { parts, hitParts }) => {
      const origin = head.getBoundingClientRect();
      const hitFailures: string[] = [];
      const boxes: Record<
        string,
        { x: number; y: number; width: number; height: number } | null
      > = {
        terminalHead: {
          x: origin.x + window.scrollX,
          y: origin.y + window.scrollY,
          width: origin.width,
          height: origin.height,
        },
      };
      for (const [name, selector] of Object.entries(parts)) {
        const element = head.querySelector(selector);
        const rect = element?.getBoundingClientRect();
        boxes[name] =
          rect?.width && rect.height
            ? {
                x: rect.x - origin.x,
                y: rect.y - origin.y,
                width: rect.width,
                height: rect.height,
              }
            : null;
        if (rect && hitParts.includes(name)) {
          const hit = document.elementFromPoint(
            rect.x + rect.width / 2,
            rect.y + rect.height / 2,
          );
          if (!element?.contains(hit))
            hitFailures.push(name + " hit " + (hit?.tagName ?? "nothing"));
        }
      }
      return { boxes, hitFailures };
    },
    { parts: f3RunningParts, hitParts: f3HitParts },
  );
}

function f3Stem(info: TestInfo, viewport: { width: number; height: number }) {
  const size = viewport.width + "x" + viewport.height;
  return ["ade-1186-f3", info.project.name, size].join("-");
}

async function f3Frame(page: Page, info: TestInfo, stem: string) {
  await shot(page, {
    path: info.outputPath(stem + ".png"),
    animations: "disabled",
    scale: "css",
  });
}

async function checkF3Popup(
  page: Page,
  info: TestInfo,
  stem: string,
  trigger: Locator,
  popup: Locator,
  targetSelector: string,
) {
  await expect(trigger).toBeInViewport({ ratio: 1 });
  await trigger.click();
  await expect(trigger).toHaveAttribute("aria-expanded", "true");
  const panelId = await trigger.getAttribute("aria-controls");
  expect(panelId).toBeTruthy();
  await expect(popup).toHaveAttribute("id", panelId!);
  await expect(popup).toBeVisible();
  await expect(popup.locator(targetSelector).first()).toBeVisible();
  await f3Paint(page);

  const proof = await popup.evaluate((panel, selector) => {
    const bounds = panel.getBoundingClientRect();
    const pane = document
      .querySelector(".role-view-dialogue:not([hidden])")
      ?.getBoundingClientRect();
    const target = panel.querySelector(selector);
    const content = target?.getBoundingClientRect();
    const style = (panel as HTMLElement).style;
    const overlap = pane
      ? {
          left: Math.max(bounds.left, pane.left, 0),
          top: Math.max(bounds.top, pane.top, 0),
          right: Math.min(bounds.right, pane.right, window.innerWidth),
          bottom: Math.min(bounds.bottom, pane.bottom, window.innerHeight),
        }
      : null;
    const overDialogue =
      overlap && overlap.left < overlap.right && overlap.top < overlap.bottom
        ? overlap
        : null;
    return {
      bounds: bounds.toJSON(),
      placed: { x: parseFloat(style.left), y: parseFloat(style.top) },
      viewport: { width: window.innerWidth, height: window.innerHeight },
      dialogue: pane?.toJSON() ?? null,
      overDialogue,
      dialogueHits: overDialogue
        ? [0.25, 0.5, 0.75].map((fraction) =>
            panel.contains(
              document.elementFromPoint(
                (overDialogue.left + overDialogue.right) / 2,
                overDialogue.top +
                  (overDialogue.bottom - overDialogue.top) * fraction,
              ),
            ),
          )
        : [],
      contentHit: content
        ? target?.contains(
            document.elementFromPoint(
              content.x + content.width / 2,
              content.y + content.height / 2,
            ),
          )
        : false,
    };
  }, targetSelector);
  await writeFile(
    info.outputPath(stem + ".json"),
    JSON.stringify(proof, null, 2),
  );
  await f3Frame(page, info, stem);

  expect.soft(proof.dialogue).not.toBeNull();
  expect
    .soft(proof.contentHit, "the panel content receives a pointer")
    .toBe(true);
  expect
    .soft(proof.dialogueHits, "the panel wins the hit test over Dialogue")
    .not.toContain(false);
  expect
    .soft(
      Math.abs(proof.bounds.x - proof.placed.x),
      "viewport x from placeUnder",
    )
    .toBeLessThanOrEqual(1);
  expect
    .soft(
      Math.abs(proof.bounds.y - proof.placed.y),
      "viewport y from placeUnder",
    )
    .toBeLessThanOrEqual(1);
  expect.soft(proof.bounds.left).toBeGreaterThanOrEqual(7);
  expect.soft(proof.bounds.top).toBeGreaterThanOrEqual(7);
  expect.soft(proof.bounds.right).toBeLessThanOrEqual(proof.viewport.width - 7);
  expect
    .soft(proof.bounds.bottom)
    .toBeLessThanOrEqual(proof.viewport.height - 7);
}

for (const viewport of f3Viewports) {
  const size = viewport.width + "x" + viewport.height;

  test("ADE-1186 F3 running boxes RU " + size, async ({ page }, info) => {
    const { header, selectView } = await openF3RunningRole(page, viewport);
    await expect(header).not.toHaveAttribute("data-compact", "");
    const stem = f3Stem(info, viewport);
    const frames = [];
    for (const [view, name] of [
      ["terminal", f3Labels.dialogue.terminalView],
      ["dialogue", f3Labels.dialogue.dialogueView],
      ["letters", f3Labels.letters.title],
    ] as const) {
      await selectView(name);
      const viewportYBeforeReveal = (await header.boundingBox())?.y;
      // Letters may scroll to the switch on a phone. Reveal the whole header
      // for the hit test and retain the pre-scroll viewport position as well.
      await header.scrollIntoViewIfNeeded();
      frames.push({
        view,
        viewportYBeforeReveal,
        ...(await f3RunningLayout(header)),
      });
      await writeFile(
        info.outputPath(stem + "-running.json"),
        JSON.stringify(frames, null, 2),
      );
      await f3Frame(page, info, stem + "-running-" + view);
    }
    const reference = frames[0]!.boxes;
    for (const { view, boxes, hitFailures } of frames) {
      expect.soft(hitFailures, view + " obstructed controls").toEqual([]);
      for (const [name, box] of Object.entries(boxes)) {
        expect.soft(box, view + " has " + name).not.toBeNull();
        expect
          .soft(box, view + " " + name + " keeps its box")
          .toEqual(reference[name]);
      }
    }
  });

  for (const [name, label, triggerSelector, panelSelector, targetSelector] of [
    [
      "more",
      f3Labels.role.more,
      ".role-tab-more",
      ".role-tab-menu",
      ".role-menu-group .role-tab-action > button",
    ],
    [
      "chevron",
      f3Labels.withClient,
      ".terminals-bar > .more-menu > button",
      ".terminals-bar > .more-menu > .more-menu-list",
      ".terminal-checkout .dropdown-button",
    ],
    [
      "accounts",
      ru.accounts.tabToggle,
      ".tab-accounts-menu > button",
      ".tab-accounts-menu > .more-menu-list",
      ".tab-accounts",
    ],
  ] as const) {
    test(
      "ADE-1186 F3 Dialogue " + name + " RU " + size,
      async ({ page }, info) => {
        const { header, selectView } = await openF3RunningRole(page, viewport);
        await expect(header).not.toHaveAttribute("data-compact", "");
        await selectView(f3Labels.dialogue.dialogueView);
        await header.scrollIntoViewIfNeeded();
        const trigger = header.locator(triggerSelector);
        await expect(trigger).toHaveAccessibleName(label);
        const popup = header.locator(panelSelector);
        await checkF3Popup(
          page,
          info,
          f3Stem(info, viewport) + "-" + name,
          trigger,
          popup,
          targetSelector,
        );
        if (name === "accounts")
          await expect(popup.locator(".tab-accounts")).toContainText(f3Account);
      },
    );
  }

  test(
    "ADE-1186 F3 Dialogue inline details RU " + size,
    async ({ page }, info) => {
      const { header, selectView } = await openF3RunningRole(page, viewport);
      await expect(header).not.toHaveAttribute("data-compact", "");
      await selectView(f3Labels.dialogue.dialogueView);
      await expect(header.locator(".role-details")).toHaveCount(0);
      await header.scrollIntoViewIfNeeded();
      const facts = header.locator(
        ".role-tab-row > .role-tab-who .role-tab-facts",
      );
      await expect(facts).toBeVisible();
      await f3Frame(page, info, f3Stem(info, viewport) + "-inline-details");
      await expect(facts).toBeInViewport({ ratio: 1 });
      await expect(facts.locator(".role-tab-account dd")).toHaveText(f3Account);
    },
  );
}

test("ADE-1186 F3 Dialogue compact details RU 800x600", async ({
  page,
}, info) => {
  const { header, selectView } = await openF3RunningRole(page, f3Compact);
  await expect(header).toHaveAttribute("data-compact", "");
  await selectView(f3Labels.dialogue.dialogueView);
  await header.scrollIntoViewIfNeeded();
  await checkF3Popup(
    page,
    info,
    f3Stem(info, f3Compact) + "-compact-details",
    header.getByRole("button", { name: f3Labels.role.details, exact: true }),
    header.locator(".role-details > .more-menu-list"),
    ".role-tab-account dd",
  );
});
