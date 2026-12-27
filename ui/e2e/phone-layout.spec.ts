import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  publishProject,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";

test.use({
  viewport: { width: 390, height: 844 },
  locale: "ru-RU",
  reducedMotion: "reduce",
});

const sandboxRoles = [
  ["pm", "ПМ"],
  ["lead", "Лид"],
  ["dev-1", "Разработчик 1"],
  ["dev-2", "Разработчик 2"],
  ["reviewer", "Ревьюер"],
] as const;
const pmModel = "claude-opus-4-8";

async function openTeam(page: Page, sandbox: boolean) {
  const roleRows: Common_AdapterRole[] = [];
  const tabs: Common_Terminal[] = [];
  const template = terminals[0]!;
  for (const [index, [key, title]] of sandboxRoles.entries()) {
    const suffix = String(index + 101).padStart(12, "0");
    const roleId = `01a254bc-f780-7003-8003-${suffix}`;
    const terminalId = `01a254bc-f780-7002-8002-${suffix}`;
    roleRows.push({
      ...roles[1]!,
      id: roleId,
      key,
      title,
      control: undefined,
      model: pmModel,
      terminal_id: terminalId,
      state: "running",
    });
    tabs.push({
      ...template,
      id: terminalId,
      title,
      title_user: title,
      position: index,
      agent: {
        ...template.agent!,
        role_id: roleId,
        model: pmModel,
        state: "running",
      },
    });
  }
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: roleRows,
    terminals: tabs,
  });
  await page.goto("./");
  await expect(
    page.getByRole("link", { name: teamProject.name, exact: false }),
  ).toBeVisible();
  if (sandbox) {
    await publishProject(page, {
      ...teamProject,
      name: "Песочница ADE",
      sandbox: true,
    });
  }
  await page
    .getByRole("link", {
      name: sandbox ? "Песочница ADE" : teamProject.name,
      exact: false,
    })
    .click();
  await expect(page.locator(".ov-grid")).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
}

async function frame(page: Page, info: TestInfo, name: string) {
  await shot(page, {
    path: info.outputPath(`ade-768-phone-${name}.png`),
    animations: "disabled",
  });
}

test("Overview fits the PM model and keeps rows at content height @webkit", async ({
  page,
}, info) => {
  await openTeam(page, false);
  const model = page.locator('[data-block="pm"] .ov-picker-value');
  const label = model.locator(".ov-picker-label");
  await expect(label).toHaveText("Claude Opus 4.8");
  await expect(model).toHaveAttribute("aria-description", pmModel);
  expect(
    await label.evaluate((node) => node.scrollWidth - node.clientWidth),
    "PM model is fully visible",
  ).toBeLessThanOrEqual(1);
  const grid = page.locator(".ov-grid");
  const gaps = await grid.evaluate((node) => {
    const gap = parseFloat(getComputedStyle(node).rowGap);
    const cells = Array.from(node.children, (cell) =>
      cell.getBoundingClientRect(),
    ).filter((box) => box.height > 0);
    return cells
      .slice(1)
      .map((box, index) => box.top - cells[index]!.bottom - gap);
  });
  expect(gaps.length).toBeGreaterThan(0);
  expect(
    Math.max(...gaps),
    "no empty space between Overview rows",
  ).toBeLessThanOrEqual(1);
  await frame(page, info, "overview");
});

test("Agents keep full names and accounts and align names with role controls @webkit", async ({
  page,
}) => {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
  });
  await page.goto("./");
  await page.getByRole("link", { name: teamProject.name }).click();
  await page.getByRole("tab", { name: "Агенты", exact: true }).click();
  await page.locator(".row-fold-toggle").click();
  const rows = page.locator(".roster-table[data-live] .agent-row");
  await expect(rows).toHaveCount(2);
  await page.evaluate(() => document.fonts.ready);

  for (const row of await rows.all()) {
    const name = row.locator(".agent-row-name");
    const nameText = name.locator(".agent-row-name-text");
    const account = row.locator(".agent-row-account");
    const role = row.locator(".role-control");
    for (const label of [name, account]) {
      await expect(label).toHaveText(/\S/);
      await expect(label).toHaveAttribute(
        "title",
        (await label.textContent())!.trim(),
      );
    }
    await expect(nameText).toHaveCSS("overflow-wrap", "normal");
    if ((await row.getAttribute("data-under")) === null)
      await expect(account).toHaveCSS("white-space", "normal");
    await expect(name).toBeVisible();
    await expect(role).toBeVisible();
    const nameBox = (await name.boundingBox())!;
    const roleBox = (await role.boundingBox())!;
    expect(
      nameBox.x + nameBox.width <= roleBox.x + 1 ||
        nameBox.y + nameBox.height <= roleBox.y + 1,
      "the name and the role control do not overlap",
    ).toBe(true);
    const rowBox = (await row.boundingBox())!;
    const inside = [nameBox];
    // Only the sentence of an unconfirmed start may take the badge's place, and
    // then no part of the badge is seen.
    const launch = '[data-launch="unverified"]';
    const unconfirmed = row.locator(launch);
    // `has` looks inside the note, so its locator does not begin at the row.
    const note = row.locator(".agent-row-note", { has: page.locator(launch) });
    if ((await note.count()) > 0) {
      await expect(unconfirmed).toHaveText(ru.control.role.unverified);
      await expect(unconfirmed).toBeInViewport({ ratio: 0.9 });
      await expect(note).toHaveCSS("overflow", "hidden");
      const noteBox = (await note.boundingBox())!;
      expect(roleBox.y).toBeGreaterThanOrEqual(noteBox.y + noteBox.height - 1);
    } else inside.push(roleBox);
    for (const box of inside) {
      expect(box.x).toBeGreaterThanOrEqual(rowBox.x);
      expect(box.x + box.width).toBeLessThanOrEqual(rowBox.x + rowBox.width);
      expect(box.y).toBeGreaterThanOrEqual(rowBox.y);
      expect(box.y + box.height).toBeLessThanOrEqual(rowBox.y + rowBox.height);
    }
  }
});

test("the app header and project title stay above scrolling content @webkit", async ({
  page,
}, info) => {
  await page.goto("./?project=demo-lotos");
  const appBar = page.locator(".app-header.topbar");
  const projectBar = page.locator(".project-head-main");
  await expect(projectBar).toBeVisible();
  await page.evaluate(() => document.fonts.ready);

  for (const bar of [appBar, projectBar]) {
    await expect(bar).toHaveCSS("position", "sticky");
    expect(
      await bar.evaluate((node) => getComputedStyle(node).backgroundColor),
    ).toMatch(/^rgb\(/);
  }

  const details = page.locator(".project-head-extra");
  const body = page.locator(".ov-grid");
  const before = (await body.boundingBox())!.y;
  await page.evaluate(() => window.scrollTo(0, 280));
  await expect.poll(() => page.evaluate(() => window.scrollY)).toBe(280);
  const app = (await appBar.boundingBox())!;
  const row = (await projectBar.boundingBox())!;
  expect(Math.abs(app.y)).toBeLessThanOrEqual(1);
  expect(Math.abs(row.y - app.height)).toBeLessThanOrEqual(1);
  expect(
    Math.abs((await body.boundingBox())!.y - before + 280),
  ).toBeLessThanOrEqual(1);
  expect(
    (await details.boundingBox())!.y + (await details.boundingBox())!.height,
  ).toBeLessThanOrEqual(row.y + row.height + 1);
  expect(
    await projectBar.evaluate((node) => {
      const box = node.getBoundingClientRect();
      return node.contains(
        document.elementFromPoint(box.left + 4, box.bottom - 4),
      );
    }),
  ).toBe(true);
  await frame(page, info, "sticky-project-header");

  await page.evaluate(() => window.scrollTo(0, 0));
  await expect
    .poll(async () => Math.abs((await body.boundingBox())!.y - before))
    .toBeLessThanOrEqual(1);
  expect(
    (await details.boundingBox())!.y + (await details.boundingBox())!.height,
  ).toBeGreaterThan(row.y + row.height);
});

test("Spend filters wrap from the start and the selected order is quieter @webkit", async ({
  page,
}, info) => {
  await page.goto("./?data=worst&section=resources&by=matrix");
  await expect(page.locator(".usage-matrix tbody tr").first()).toBeVisible();
  await page
    .getByRole("link", { name: "Расход по моделям, ролям и видам задач" })
    .click();
  await page.evaluate(() => document.fonts.ready);
  const filters = page.locator('.usage[data-usage="spend"] > .usage-choice');
  const buttons = filters.getByRole("button");
  expect(await buttons.count()).toBeGreaterThan(2);
  const rows = await buttons.evaluateAll((nodes) => {
    const lines = new Map<number, number>();
    for (const node of nodes) {
      const { top, left } = node.getBoundingClientRect();
      const line = Math.round(top);
      lines.set(line, Math.min(left, lines.get(line) ?? left));
    }
    return [...lines.values()];
  });
  expect(rows.length, "the filters occupy more than one row").toBeGreaterThan(
    1,
  );

  for (const left of rows)
    expect(Math.abs(left - rows[0]!)).toBeLessThanOrEqual(1);
  const active = filters.locator('[aria-pressed="true"]');
  const activeColor = await active.evaluate(
    (node) => getComputedStyle(node).backgroundColor,
  );
  await filters.getByRole("button", { name: "Матрица" }).click();
  const order = page.locator(
    '.usage-matrix-controls button[aria-pressed="true"]',
  );
  await expect(order).toBeVisible();
  expect(
    await order.evaluate((node) => getComputedStyle(node).backgroundColor),
    "selected order has a quieter background than the active filter",
  ).not.toBe(activeColor);
  await frame(page, info, "spend-filters");
});

test("the sandbox role buttons and PM terminal fit the phone @webkit", async ({
  page,
}, info) => {
  await openTeam(page, true);
  await page
    .locator('[data-block="pm"]')
    .getByRole("button", { name: "Открыть терминал" })
    .click();
  await expect(page.getByRole("tab", { name: "Терминалы" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const group = page.getByRole("group", { name: "Роли песочницы" });
  const buttons = group.getByRole("button");
  await expect(buttons).toHaveText(
    sandboxRoles.map(([, title]) => `${title} · Работает`),
  );
  await expect(buttons.first()).toHaveAttribute("aria-pressed", "true");
  const terminal = page.locator(".project-terminals .terminal-screen");
  await expect(terminal).toBeVisible();
  for (const target of [group, terminal]) {
    expect(
      await target.evaluate((node) => {
        const { left, right } = node.getBoundingClientRect();
        return (
          left >= 0 &&
          right <= window.innerWidth &&
          node.scrollWidth <= node.clientWidth + 1
        );
      }),
      "sandbox controls and terminal fit horizontally",
    ).toBe(true);
  }
  await terminal.scrollIntoViewIfNeeded();
  await expect(terminal).toBeInViewport();
  await frame(page, info, "sandbox-pm-terminal");
});
