import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  publishTerminal,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";

async function openDialogue(page: Page, width: number, height: number) {
  const source = terminals.find((item) => item.id === workerTerminal);
  if (!source?.agent) throw new Error("Missing role fixture");
  await page.setViewportSize({ width, height });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [
      {
        ...source,
        agent: {
          ...source.agent,
          state: "waiting_input",
          notes: ["managed_dialogue"],
          session: {
            ...source.agent.session,
            verification: "verified",
            resumable: true,
          },
        },
      },
    ],
    dialogueTurn: null,
    dialogueItems: Array.from({ length: 10 }, (_, index) => ({
      kind: "message",
      role: index % 2 ? "assistant" : "user",
      text:
        index % 2
          ? `Проверка ${index + 1} завершена.`
          : "Проверь следующий раздел.",
      offset: index * 100,
      n: 0,
      at: ago(10 - index),
      truncated: false,
    })),
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  await expect(page.getByText("Проверка 10 завершена.")).toBeVisible();
  await expect(
    page.getByRole("textbox", { name: "Сообщение агенту" }),
  ).toBeVisible();
}

test("ADE-800 shows the last reply and keeps the draft in view at 800×600 @webkit", async ({
  page,
}, info) => {
  await openDialogue(page, 800, 600);
  const warning = page.locator(".role-summary > .role-tab-state");
  await expect(warning).toHaveText("Запуск не подтверждён");
  await expect(warning).toBeInViewport({ ratio: 1 });
  expect(
    await warning.evaluate((chip) => chip.scrollWidth <= chip.clientWidth),
  ).toBe(true);
  const field = page.getByRole("textbox", { name: "Сообщение агенту" });
  const reply = page.getByText("Проверка 10 завершена.");
  await expect(reply).toBeInViewport({ ratio: 1 });
  await expect(field).toBeInViewport({ ratio: 1 });
  await expect(page.locator(".managed-actions button")).toBeInViewport({
    ratio: 1,
  });
  const initial = await field.boundingBox();
  await field.pressSequentially("Проверь ещё раз");
  await expect(field).toHaveValue("Проверь ещё раз");
  await expect(field).toBeFocused();
  expect(await field.boundingBox()).toEqual(initial);
  await shot(page, {
    path: info.outputPath("ade-800-ru-managed-800.png"),
    animations: "disabled",
  });
  for (const [name, frame] of [
    ["О проекте", "project"],
    ["Об агенте", "agent"],
  ] as const) {
    const button = page.getByRole("button", { name, exact: true });
    await button.click();
    await expect(button).toHaveAttribute("aria-expanded", "true");
    if (frame === "agent") {
      const notice = page.locator(".role-details .role-launch-title");
      await expect(notice).toBeVisible();
      await expect(warning).toHaveCSS(
        "color",
        await notice.evaluate((title) => getComputedStyle(title).color),
      );
    }
    await shot(page, {
      path: info.outputPath(`ade-800-ru-managed-800-${frame}.png`),
      animations: "disabled",
    });
    await button.click();
    await expect(button).toHaveAttribute("aria-expanded", "false");
    await expect(field).toHaveValue("Проверь ещё раз");
    expect(await field.boundingBox()).toEqual(initial);
  }
  await expect(reply).toBeInViewport({ ratio: 1 });
});

async function openLateTab(page: Page, width: number, height: number) {
  const role = terminals.find((item) => item.id === workerTerminal);
  if (!role?.agent) throw new Error("Missing role fixture");
  // An address can select a tab several rows below the fold without a click.
  const shells = Array.from({ length: 40 }, (_, position) => ({
    ...role,
    id: `01a254bc-f780-7002-8002-${String(position).padStart(12, "0")}`,
    shell: { program: "/bin/bash", args: [] },
    position,
    title: "Локальный терминал",
    title_user: "Локальный терминал",
    accounts: undefined,
    agent: undefined,
  }));
  const terminal = { ...role, position: shells.length };
  await page.setViewportSize({ width, height });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [...shells, terminal],
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const strip = page.locator(".terminal-tabs");
  const selected = strip.getByRole("tab", { selected: true });
  await expect(selected).toHaveAttribute("data-terminal", workerTerminal);
  await expect(strip.getByRole("tab")).toHaveCount(shells.length + 1);
  async function rename() {
    const title = "Разработчик 3";
    await publishTerminal(page, { ...terminal, title, title_user: title });
    await expect(selected.locator(".terminal-tab-name")).toContainText(title);
    // Let the settled selection effect and the browser's scroll finish.
    await page.evaluate(
      () =>
        new Promise<void>((done) =>
          requestAnimationFrame(() => requestAnimationFrame(() => done())),
        ),
    );
  }
  return { strip, selected, rename };
}

test("ADE-800 keeps the phone page below the tabs after a title update @webkit", async ({
  page,
}) => {
  const tab = await openLateTab(page, 390, 844);
  const views = page.locator(".terminal-head .role-views");
  const beforeRename = await views.evaluateHandle((node) => node);
  await expect(tab.selected).toBeInViewport({ ratio: 1 });
  await page.evaluate(() =>
    window.scrollTo(0, document.documentElement.scrollHeight),
  );
  await expect(tab.selected).not.toBeInViewport({ ratio: 1 });
  const before = await page.evaluate(() => window.scrollY);
  await tab.rename();
  expect
    .soft(
      await views.evaluate((node, original) => node === original, beforeRename),
      "the role view switch keeps its DOM node on rename",
    )
    .toBe(true);
  await beforeRename.dispose();
  expect(await page.evaluate(() => window.scrollY)).toBe(before);
});

test("ADE-800 keeps the strip at its start after a title update at 800×600 @webkit", async ({
  page,
}) => {
  const tab = await openLateTab(page, 800, 600);
  await expect(tab.selected).toBeInViewport({ ratio: 1 });
  await tab.strip.evaluate((row) => (row.scrollLeft = 0));
  await expect(tab.selected).not.toBeInViewport();
  await tab.rename();
  expect(await tab.strip.evaluate((row) => row.scrollLeft)).toBe(0);
});

test("ADE-800 reveals the selected terminal in a single-row strip on a phone @webkit", async ({
  page,
}) => {
  const { strip, selected } = await openLateTab(page, 390, 844);
  await expect(strip).toHaveCSS("flex-wrap", "nowrap");
  const layout = await strip.evaluate((row) => {
    const active = row.querySelector('[aria-selected="true"]')!;
    const activeTop = active.getBoundingClientRect().top;
    return {
      oneRow: [...row.children].every(
        (item) => Math.abs(item.getBoundingClientRect().top - activeTop) <= 1,
      ),
      scrollable: row.scrollWidth > row.clientWidth,
      scrolled: row.scrollLeft > 0,
    };
  });
  expect(layout).toEqual({ oneRow: true, scrollable: true, scrolled: true });
  await expect(selected).toBeInViewport({ ratio: 1 });
});

test("ADE-800 keeps the selected tab visible when the window drops to 800×600 @webkit", async ({
  page,
}) => {
  const { strip, selected } = await openLateTab(page, 800, 900);
  await expect(strip).toHaveCSS("flex-wrap", "wrap");
  await expect(selected).toBeInViewport({ ratio: 1 });
  expect(await strip.evaluate((row) => row.scrollLeft)).toBe(0);

  await page.setViewportSize({ width: 800, height: 600 });
  await expect(strip).toHaveCSS("flex-wrap", "nowrap");
  await expect(selected).toHaveAttribute("data-terminal", workerTerminal);
  await expect(selected).toBeInViewport({ ratio: 1 });
  expect(await strip.evaluate((row) => row.scrollLeft)).toBeGreaterThan(0);
});

test("ADE-800 keeps the long selected name and both tab controls on one line at 800×600 @webkit", async ({
  page,
}) => {
  const role = terminals.find((item) => item.id === workerTerminal);
  if (!role?.agent) throw new Error("Missing role fixture");
  const title = "AccessibilityRegressionVerificationRole 1";
  const shells = Array.from({ length: 3 }, (_, position) => ({
    ...role,
    id: `01a254bc-f780-7002-8002-${String(position).padStart(12, "0")}`,
    shell: { program: "/bin/bash", args: [] },
    position,
    title: "Локальный терминал",
    title_user: "Локальный терминал",
    accounts: undefined,
    agent: undefined,
  }));
  await page.setViewportSize({ width: 800, height: 600 });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [
      ...shells,
      { ...role, title, title_user: title, position: shells.length },
    ],
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const row = page.locator(".terminal-head[data-compact] .terminal-tabs-row");
  const selected = row.getByRole("tab", { selected: true });
  const name = selected.locator(".terminal-tab-name");
  await expect(name).toContainText(title);
  await expect(name).toHaveAttribute("title", await name.innerText());
  await expect(name).toHaveCSS("white-space", "nowrap");
  await expect(selected).toBeInViewport({ ratio: 1 });
  await expect(row.getByRole("button", { name: "Аккаунты" })).toBeInViewport({
    ratio: 1,
  });
  await expect(
    row.getByRole("button", { name: "Добавить роль" }),
  ).toBeInViewport({
    ratio: 1,
  });
  const bounds = await row.evaluate((element) => {
    const card = element.closest(".terminal-head")!.getBoundingClientRect();
    const strip = element.querySelector(".terminal-tabs")!;
    const tab = element.querySelector('[aria-selected="true"]')!;
    const label = tab.querySelector(".terminal-tab-name")!;
    const active = tab.getBoundingClientRect();
    const controls = [
      ...element.querySelectorAll(
        ".tab-accounts-menu > button, .terminal-role-entry > button",
      ),
    ];
    return {
      scrollable: strip.scrollWidth > strip.clientWidth,
      wholeName: label.scrollWidth <= label.clientWidth,
      oneRow: [...strip.children].every(
        (item) => item.getBoundingClientRect().top === active.top,
      ),
      controls: controls.map((button) => {
        const rect = button.getBoundingClientRect();
        return (
          rect.left >= active.right &&
          rect.right <= card.right &&
          rect.top >= card.top &&
          rect.bottom <= card.bottom &&
          rect.top < active.bottom &&
          rect.bottom > active.top &&
          button.scrollWidth <= button.clientWidth
        );
      }),
    };
  });
  expect(bounds).toEqual({
    scrollable: true,
    wholeName: true,
    oneRow: true,
    controls: [true, true],
  });
  await selected.press("Home");
  await expect(row.getByRole("tab").first()).toBeInViewport({ ratio: 1 });
  await expect(row.getByRole("tab").first()).toBeFocused();
  await row.getByRole("tab").first().press("End");
  await expect(name).toHaveText((await name.getAttribute("title")) ?? "");
  await expect(selected).toBeInViewport({ ratio: 1 });
});

test("ADE-1264 phone terminal tab strip has no fade when all tabs fit @webkit", async ({
  page,
}) => {
  const role = terminals.find((item) => item.id === workerTerminal);
  if (!role?.agent) throw new Error("Missing role fixture");
  await page.setViewportSize({ width: 390, height: 844 });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [{ ...role, position: 0 }],
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const strip = page.locator(".terminal-head[data-compact] .terminal-tabs");
  await expect(strip).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  expect(
    await strip.evaluate((row) => row.scrollWidth <= row.clientWidth),
  ).toBe(true);
  await expect(strip).not.toHaveAttribute("data-more-start");
  await expect(strip).not.toHaveAttribute("data-more-end");
  await expect(strip).toHaveCSS("mask-image", "none");
});

test("ADE-1264 phone terminal tab strip fades only the clipped side @webkit", async ({
  page,
}) => {
  const role = terminals.find((item) => item.id === workerTerminal);
  if (!role?.agent) throw new Error("Missing role fixture");
  const shells = Array.from({ length: 8 }, (_, index) => ({
    ...role,
    id: `01a254bc-f780-7002-8003-${String(index + 1).padStart(12, "0")}`,
    shell: { program: "/bin/bash", args: [] },
    position: index + 1,
    title: "Локальный терминал",
    title_user: "Локальный терминал",
    accounts: undefined,
    agent: undefined,
  }));
  await page.setViewportSize({ width: 390, height: 844 });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [{ ...role, position: 0 }, ...shells],
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const strip = page.locator(".terminal-head[data-compact] .terminal-tabs");
  const first = strip.getByRole("tab").first();
  const last = strip.getByRole("tab").last();
  await expect(first).toHaveAttribute("aria-selected", "true");
  await page.evaluate(() => document.fonts.ready);
  expect(
    await strip.evaluate((row) => row.scrollWidth > row.clientWidth),
  ).toBe(true);
  // Start of the strip: only the trailing side is cut.
  await expect(strip).not.toHaveAttribute("data-more-start");
  await expect(strip).toHaveAttribute("data-more-end", "");
  await expect(strip).toHaveCSS("mask-image", /linear-gradient\(/);

  // Middle of the strip: both sides are cut.
  await strip.evaluate((row) => {
    row.scrollLeft = Math.round((row.scrollWidth - row.clientWidth) / 2);
  });
  await expect(strip).toHaveAttribute("data-more-start", "");
  await expect(strip).toHaveAttribute("data-more-end", "");
  await expect(strip).toHaveCSS("mask-image", /linear-gradient\(/);

  // End of the strip: only the leading side is cut.
  await first.focus();
  await page.keyboard.press("End");
  await expect(last).toHaveAttribute("aria-selected", "true");
  await expect(last).toBeInViewport({ ratio: 1 });
  await expect(strip).toHaveAttribute("data-more-start", "");
  await expect(strip).not.toHaveAttribute("data-more-end");
  await expect(strip).toHaveCSS("mask-image", /linear-gradient\(/);

  // Desktop compact width keeps no fade even when the strip overflows.
  await page.setViewportSize({ width: 800, height: 600 });
  await expect(strip).toBeVisible();
  expect(
    await strip.evaluate((row) => row.scrollWidth > row.clientWidth),
  ).toBe(true);
  await expect(strip).not.toHaveAttribute("data-more-start");
  await expect(strip).not.toHaveAttribute("data-more-end");
  await expect(strip).toHaveCSS("mask-image", "none");
});
