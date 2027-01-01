// ADE-1111, a disposable carrier: what holds the wheel at 390 px, the page or the script.
// Never part of a release head. It measures and prints; it does not judge the scroll.
// The core is the stand-in of `control-core.ts`: no key, no vendor.
import { writeFile } from "node:fs/promises";
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Common_Account } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import { accounts, addControlCore, keyAccount } from "./support/control-core";

const width = 390;
const height = 844;
const turns = 20;

type Reading = Awaited<ReturnType<typeof read>>;
type Row = {
  step: string;
  turns: string;
  before: Reading;
  after: Reading;
  moved: number;
};

/** The scrollers, what is under the pointer and the wheel events the page got so far. */
const read = (page: Page) =>
  page.evaluate(() => {
    const root = document.scrollingElement!;
    const main = document.getElementById("main");
    const under: string[] = [];
    for (
      let at = document.elementFromPoint(
        window.innerWidth / 2,
        window.innerHeight / 2,
      );
      at;
      at = at.parentElement
    ) {
      const style = getComputedStyle(at);
      under.push(
        `${at.tagName.toLowerCase()}${at.id ? `#${at.id}` : ""}${at.classList.length ? `.${[...at.classList].join(".")}` : ""} [${style.overflowY} ${style.position} ${style.overscrollBehaviorY}]`,
      );
    }
    const seen = (window as Window & { ADE_WHEEL?: number[] }).ADE_WHEEL;
    return {
      root: root.tagName,
      top: root.scrollTop,
      room: root.scrollHeight - root.clientHeight,
      mainTop: main?.scrollTop ?? null,
      mainRoom: main ? main.scrollHeight - main.clientHeight : null,
      wheelEvents: seen?.[0] ?? 0,
      wheelPrevented: seen?.[1] ?? 0,
      focus: document.activeElement?.tagName ?? null,
      under,
    };
  });

/** Counts the wheel events after every listener of the page had its say. */
const watchWheel = (page: Page) =>
  page.evaluate(() => {
    const seen = [0, 0];
    Object.assign(window, { ADE_WHEEL: seen });
    window.addEventListener(
      "wheel",
      (event) => {
        seen[0]! += 1;
        if (event.defaultPrevented) seen[1]! += 1;
      },
      { passive: true },
    );
  });

const toTop = (page: Page) =>
  page.evaluate(() => {
    document.scrollingElement!.scrollTop = 0;
    document.getElementById("main")?.scrollTo(0, 0);
  });

/** The turns of the frames' carrier, then time for a scroll that comes late. */
async function turn(page: Page, rows: Row[], step: string, one = 60) {
  const size = page.viewportSize()!;
  await page.mouse.move(size.width / 2, size.height / 2);
  const before = await read(page);
  const count = one === 60 ? turns : 1;
  for (let at = 0; at < count; at += 1) await page.mouse.wheel(0, one);
  await page.waitForTimeout(500);
  const after = await read(page);
  const row = {
    step,
    turns: `${count} x ${one}`,
    before,
    after,
    moved:
      after.top - before.top + ((after.mainTop ?? 0) - (before.mainTop ?? 0)),
  };
  rows.push(row);
  process.stdout.write(
    `ADE-1111 wheel | ${page.context().browser()?.browserType().name()} | ${step} | ${row.turns} | moved ${row.moved} | root ${before.top} -> ${after.top} of ${before.room} | main ${before.mainTop} -> ${after.mainTop} of ${before.mainRoom} | events ${after.wheelEvents - before.wheelEvents} prevented ${after.wheelPrevented - before.wheelPrevented} | under ${before.under.slice(0, 2).join(" < ")}\n`,
  );
}

const keep = (info: TestInfo, rows: Row[]) =>
  writeFile(info.outputPath("wheel.json"), JSON.stringify(rows, null, 2));

const picture = (page: Page, info: TestInfo, name: string) =>
  shot(page, {
    path: info.outputPath(`ade-1111-wheel-${name}.png`),
    animations: "disabled",
  });

async function open(page: Page, wide = width) {
  await page.setViewportSize({ width: wide, height });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const fixture = accounts.find(({ id }) => id === keyAccount)!;
  const keyed: Common_Account = {
    ...fixture,
    label: "OpenAI API",
    kind: "api_key",
    overage: "none",
    key: {
      state: "stored",
      added_at: fixture.created_at,
      checked_at: fixture.updated_at,
    },
  };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [keyed],
  });
  await page.goto("/?section=settings&settings=accounts");
  await expect(menu(page)).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await watchWheel(page);
}

const menu = (page: Page) =>
  page
    .locator('[data-client="codex"]')
    .getByRole("button", { name: "Добавить аккаунт Codex", exact: true });

async function openForm(page: Page) {
  await menu(page).click();
  await page
    .locator('[data-client="codex"]')
    .getByRole("button", { name: "Добавить ключ API", exact: true })
    .click();
  await expect(page.locator('input[type="password"]')).toBeVisible();
}

test("the wheel on one page: before the menu, after it, with the form", async ({
  page,
}, info) => {
  const rows: Row[] = [];
  await open(page);
  await picture(page, info, "1-before-menu");
  await turn(page, rows, "app, menu never opened");
  await picture(page, info, "2-before-menu-after-turns");
  await turn(page, rows, "app, menu never opened, one large", 600);
  await toTop(page);
  await menu(page).click();
  await page.keyboard.press("Escape");
  await turn(page, rows, "app, menu opened and closed");
  await toTop(page);
  await openForm(page);
  await turn(page, rows, "app, form open");
  await keep(info, rows);
});

test("the wheel with the form first, as in the frames", async ({
  page,
}, info) => {
  const rows: Row[] = [];
  await open(page);
  await openForm(page);
  await picture(page, info, "3-form");
  await turn(page, rows, "app, form first");
  await picture(page, info, "4-form-after-turns");
  await toTop(page);
  await page.addStyleTag({
    content: "html, body { overscroll-behavior: auto !important; }",
  });
  await turn(page, rows, "app, form, overscroll-behavior auto");
  await toTop(page);
  const before = await read(page);
  await page.evaluate(() => {
    document.scrollingElement!.scrollTop = 200;
  });
  await page.waitForTimeout(300);
  const after = await read(page);
  process.stdout.write(
    `ADE-1111 wheel | ${page.context().browser()?.browserType().name()} | app, form, scrollTop set to 200 by script | root ${before.top} -> ${after.top}\n`,
  );
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await page.keyboard.press("PageDown");
  await page.waitForTimeout(500);
  const keyed = await read(page);
  process.stdout.write(
    `ADE-1111 wheel | ${page.context().browser()?.browserType().name()} | app, form, PageDown | root ${after.top} -> ${keyed.top}\n`,
  );
  await picture(page, info, "5-form-after-page-down");
  await keep(info, rows);
});

test("the wheel on either side of 44rem, menu never opened", async ({
  page,
}, info) => {
  const rows: Row[] = [];
  await open(page, 700);
  await turn(page, rows, "app at 700, the document scrolls");
  await page.setViewportSize({ width: 710, height });
  await toTop(page);
  await turn(page, rows, "app at 710, a column scrolls");
  await keep(info, rows);
});

test("the wheel on a plain tall page without adehq", async ({ page }, info) => {
  const rows: Row[] = [];
  await page.setViewportSize({ width, height });
  for (const [name, style] of [
    ["plain", ""],
    [
      "plain, overscroll-behavior none",
      "html, body { overscroll-behavior: none }",
    ],
  ] as const) {
    await page.setContent(
      `<!doctype html><style>body { margin: 0 } ${style}</style><div style="block-size: 4000px">tall</div>`,
    );
    await watchWheel(page);
    await turn(page, rows, name);
    await toTop(page);
    await turn(page, rows, `${name}, one large`, 600);
  }
  await keep(info, rows);
});
