// ADE-549: without a connection to the core nobody can know which project is
// active, how many terminals run and what an agent does, so the page and the
// list say «Нет связи» instead. The core is the bridge of `control-core.ts`: no
// real core, client or account.
import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  addControlCore,
  singleId,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";

const labels = {
  ru: {
    active: "Активен",
    away: "Нет связи",
    filter: /^Активные/,
    all: /^Все/,
    folders: "нет worktree",
    running: "1 терминал работает",
    branch: "ветка main",
    line: "main · Нет связи",
  },
  en: {
    active: "Active",
    away: "No connection",
    filter: /^Active/,
    all: /^All/,
    folders: "no worktrees",
    running: "1 terminal running",
    branch: "main",
    line: "main · No connection",
  },
} as const;

/** Around the fake core's bridge: an end of the connection, and the way back. */
function breakable() {
  type Message = { index: number; message: unknown };
  const bridge = (
    window as unknown as {
      __TAURI_INTERNALS__: {
        transformCallback(callback: (message: unknown) => void): number;
        invoke(command: string, args: unknown): Promise<unknown>;
      };
    }
  ).__TAURI_INTERNALS__;
  const { invoke, transformCallback } = bridge;
  const ends = new Map<number, () => void>();
  let away = false;
  let end: (() => void) | undefined;
  bridge.transformCallback = (callback) => {
    let next = 0;
    const id = transformCallback((message) => {
      next = (message as Message).index + 1;
      callback(message);
    });
    ends.set(id, () => {
      const said = new TextEncoder().encode(
        JSON.stringify({ reason: "io", detail: "dropped by the test" }),
      );
      callback({ index: next, message: new Uint8Array([0xff, ...said]) });
    });
    return id;
  };
  bridge.invoke = async (command, args) => {
    if (command === "core_open") {
      if (away) throw new Error("the core is not reachable");
      end = ends.get((args as { channel: { id: number } }).channel.id);
    }
    return invoke(command, args);
  };
  Object.assign(window, {
    ADE_LINE: (on: boolean) => {
      away = !on;
      if (away) end?.();
    },
  });
}

const line = (page: Page, on: boolean) =>
  page.evaluate(
    (value) =>
      (window as unknown as { ADE_LINE: (on: boolean) => void }).ADE_LINE(
        value,
      ),
    on,
  );

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1440],
  ["en", 390],
] as const)
  test.describe(`no connection, ${language}-${String(width)}`, () => {
    test.use({ viewport: { width, height: width === 390 ? 844 : 900 } });
    const text = labels[language];
    const open = async (page: Page, path: string) => {
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        // Only the team's project has a live terminal.
        terminals: terminals.filter(({ id }) => id === workerTerminal),
      });
      await page.addInitScript(breakable);
      await page.goto(path);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
    };
    const frame = async (page: Page, path: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, { path, animations: "disabled" });
    };

    test("the list says so in place of what runs, and the filter comes back", async ({
      page,
    }, info) => {
      await open(page, "/");
      const list = page.locator(".rail .project-list");
      const card = (id: string) =>
        page.locator(`.project-item[data-project-id="${id}"]`);
      const active = page.getByRole("button", { name: text.filter });
      const all = page.getByRole("button", { name: text.all });
      const counts = card(teamId).locator(".project-item-counts");
      const dot = card(teamId).locator(".project-dot");
      await active.click();
      await expect(active).toHaveAttribute("aria-pressed", "true");
      await expect(active.locator(".count")).toHaveText("1");
      await expect(list.getByRole("listitem")).toHaveCount(1);
      await expect(counts).toContainText(text.running);

      await line(page, false);
      for (const id of [teamId, singleId])
        await expect(card(id).locator(".project-item-line")).toHaveText(
          text.line,
        );
      await expect(dot).toHaveAttribute("data-tone", "idle");
      await expect(counts.locator(".visually-hidden")).toHaveText(text.folders);
      await expect(counts.locator(".project-item-figure")).toHaveCount(1);
      // Who is active is unknown: the choice waits, and every project is shown.
      await expect(active).toBeDisabled();
      await expect(active.locator(".count")).toHaveCount(0);
      await expect(all).toHaveAttribute("aria-pressed", "true");
      await expect(list.getByRole("listitem")).toHaveCount(2);
      await frame(
        page,
        info.outputPath(`ade-549-away-list-${language}-${String(width)}.png`),
      );

      // The window tries again by itself, at most ten seconds apart.
      await line(page, true);
      await expect(active).toBeEnabled();
      await expect(active).toHaveAttribute("aria-pressed", "true");
      await expect(active.locator(".count")).toHaveText("1");
      await expect(list.getByRole("listitem")).toHaveCount(1);
      await expect(counts).toContainText(text.running);
    });

    test("the project's page has one mark for it", async ({ page }, info) => {
      await open(page, `/?project=${teamId}`);
      const badge = page
        .locator(".project-head .state-badge")
        .filter({ visible: true });
      const kind = page.locator(".project-head-kind");
      await expect(badge).toHaveText(text.active);
      await expect(kind).toContainText(text.running);

      await line(page, false);
      await expect(badge).toHaveText(text.away);
      await expect(badge).toHaveAttribute("data-tone", "idle");
      await expect(kind).toContainText(text.folders);
      await expect(kind).toContainText(text.branch);
      await expect(kind).not.toContainText(text.running);
      await expect(kind).not.toHaveAttribute(
        "title",
        new RegExp(text.running, "u"),
      );
      await expect(kind.locator(".state-line")).not.toHaveAttribute(
        "data-active",
        "",
      );
      await frame(
        page,
        info.outputPath(`ade-549-away-page-${language}-${String(width)}.png`),
      );

      // The window tries again by itself, at most ten seconds apart.
      await line(page, true);
      await expect(badge).toHaveText(text.active);
      await expect(badge).toHaveAttribute("data-tone", "ok");
      await expect(kind).toContainText(text.running);
    });
  });
