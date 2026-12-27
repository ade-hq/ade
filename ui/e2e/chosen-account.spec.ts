// ADE-606: the common «Агенты» names the account a person chose for a role that
// waits for its start, and in both lists of agents the client's mark and name
// stand on the line of the row's other cells. The words and their boxes are
// read as they stand on the screen, not in the layout that is hidden.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import {
  accounts,
  addControlCore,
  leadRole,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nothingWaits, storeId } from "./support/waiting-core";

const catalogs = { ru, en };
type Language = keyof typeof catalogs;
type Theme = "dark" | "light";
type Preview = Result<"account.plan.preview">;

const id = (kind: number, n: number) =>
  `01a254bc-f780-70${String(kind)}-80${String(kind)}-5eed0606${String(n).padStart(4, "0")}`;

function account(n: number, state: "signed_in" | "signed_out" = "signed_in") {
  const source = accounts[0]!;
  return {
    ...source,
    id: id(14, n),
    label: `Codex ${String(n)}`,
    client: "codex",
    is_default: false,
    sign_in: { ...source.sign_in, method: "chatgpt", state },
  } satisfies Common_Account;
}
const own = account(1);
const free = account(2);
const chosen = account(3);
const signedOut = account(4, "signed_out");

/** `next`: the account the plan would give. `choice`: the person's own. */
function preview(
  next: Common_Account | null,
  choice?: { account: Common_Account; reason?: string },
): Preview {
  return {
    outcome: null,
    active: null,
    limits: [],
    skipped: [],
    next: next && {
      account_id: next.id,
      client: next.client,
      model: "gpt-5.6",
      transition: "start",
    },
    reason: next ? null : "vendor_limit_reached",
    retry_at: null,
    auto_move: true,
    choice: choice
      ? {
          account_id: choice.account.id,
          client: choice.account.client,
          applies: true,
          reason: choice.reason ?? null,
          retry_at: null,
        }
      : null,
  };
}

function waitingRole(
  n: number,
  title: string,
  fields: Partial<Common_AdapterRole> = {},
): Common_AdapterRole {
  return {
    ...roles.find((role) => role.id === leadRole)!,
    id: id(13, n),
    key: `role-${String(n)}`,
    title,
    client: "codex",
    model: "gpt-5.6",
    effort: null,
    ...fields,
  };
}
const chose = waitingRole(1, "Role 1");
const blocked = waitingRole(2, "Role 2");
const planned = waitingRole(3, "Role 3");
const unpicked = waitingRole(4, "Role 4", { model: null });
/** In a project without a plan, where nobody can have chosen an account. */
const planless = waitingRole(5, "Role 5", { project_id: storeId });

const running: Common_Terminal = {
  ...terminals[0]!,
  title: "Worker 1",
  title_user: null,
  accounts: [{ client: "codex", account_id: own.id, resolved_by: "explicit" }],
  agent: {
    ...terminals[0]!.agent!,
    client: "codex",
    model: "gpt-5.6",
    state: "running",
  },
};

async function open(page: Page, language: Language, theme: Theme, url: string) {
  await page.addInitScript(
    ([language, theme]) => {
      localStorage.setItem("ade.ui.language.v1", language);
      localStorage.setItem("ade.ui.theme.v1", theme);
    },
    [language, theme] as const,
  );
  const setup = nothingWaits();
  setup.waiting.terminals = [running];
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    accounts: [own, free, chosen, signedOut],
    roles: [
      {
        ...roles.find((role) => role.id === workerRole)!,
        title: running.title,
        terminal_id: workerTerminal,
        state: "running",
      },
      chose,
      blocked,
      planned,
      unpicked,
      planless,
    ],
    planPreviews: {
      [chose.id]: preview(free, { account: chosen }),
      [blocked.id]: preview(free, { account: signedOut, reason: "signed_out" }),
      [planned.id]: preview(free),
      [unpicked.id]: preview(null),
    },
    ...setup,
  });
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

/** The words of a cell on the screen, and what a pointer over them reads. */
function said(cell: Locator) {
  return cell.evaluate((element) => {
    const found = { words: "", title: "" };
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      const range = new Range();
      range.selectNodeContents(node);
      if (!node.textContent?.trim() || !range.getClientRects().length) continue;
      found.words += node.textContent;
      found.title +=
        node.parentElement?.closest("[title]")?.getAttribute("title") ?? "";
    }
    return found;
  });
}

/**
 * How far, in pixels, the middle of the client's mark is from the middle of its
 * words, and the middle of those from the middle of the account's words. A card
 * without room puts the account under the client: `beside` is false then.
 */
function offLine(rows: Locator) {
  return rows.evaluateAll((elements) =>
    elements.flatMap((row) => {
      const drawn = (selector: string) => {
        const lines: DOMRect[] = [];
        const cell = row.querySelector(selector);
        if (!cell) return lines;
        const walker = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
          const range = new Range();
          range.selectNodeContents(walker.currentNode);
          lines.push(...range.getClientRects());
        }
        return lines;
      };
      const span = (lines: DOMRect[]) => ({
        top: Math.min(...lines.map((line) => line.top)),
        bottom: Math.max(...lines.map((line) => line.bottom)),
      });
      const middle = (box: { top: number; bottom: number }) =>
        (box.top + box.bottom) / 2;
      const words = drawn(".agent-row-model");
      const mark = row.querySelector(".agent-row-model .client-mark");
      // A role whose client nobody knows yet has no mark to place.
      if (!mark || !words.length) return [];
      const client = span(words);
      const account = span(drawn(".agent-row-account"));
      return [
        {
          name: row.querySelector(".agent-row-name")?.textContent ?? "",
          mark: Math.abs(
            middle(mark.getBoundingClientRect()) - middle(words[0]!),
          ),
          beside: account.top < client.bottom && client.top < account.bottom,
          account: Math.abs(middle(client) - middle(account)),
        },
      ];
    }),
  );
}

/** `table`: every account stands beside its client, and not only a short one. */
async function expectOnLine(rows: Locator, count: number, table: boolean) {
  const found = await offLine(rows);
  expect(found).toHaveLength(count);
  const beside = found.filter((row) => row.beside);
  if (table) expect(beside).toHaveLength(count);
  else expect(beside.map(({ name }) => name)).toContain(running.title);
  expect(found.filter((row) => row.mark > 1)).toEqual([]);
  expect(beside.filter((row) => row.account > 1)).toEqual([]);
}

const views: [number, Theme][] = [
  [390, "dark"],
  [390, "light"],
  [1024, "dark"],
  [1200, "dark"],
  [1440, "dark"],
  [1440, "light"],
];

for (const language of ["ru", "en"] as const)
  for (const [width, theme] of views) {
    const at = `${language}-${String(width)}-${theme}`;
    const height = width === 390 ? 1500 : 900;
    const words = catalogs[language].core.launchAccount;
    const live = catalogs[language].team.roster.live;
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await expectColumns(page);
      await shot(page, {
        path: info.outputPath(`ade-606-${name}-${at}.png`),
        animations: "disabled",
      });
    };

    test(`the common list names a chosen account, on the row's line, ${at}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height });
      await open(page, language, theme, "/?section=agents");
      const table = width >= 1024;
      await expect(
        page.locator(".global-roster .roster-columns").first(),
      ).toBeVisible({ visible: table });
      const expected: [Common_AdapterRole, string][] = [
        [chose, chosen.label],
        // Why it cannot start now is said in the project's own list.
        [blocked, signedOut.label],
        [planned, table ? words.planPicks : words.planPicksAccount],
        [unpicked, table ? words.planPicks : words.planPicksAll],
        [planless, live.accountAtLaunch],
      ];
      for (const [role, line] of expected)
        await expect
          .poll(
            () =>
              said(
                page.locator(
                  `.global-roster a[data-role="${role.id}"] .agent-row-account`,
                ),
              ),
            role.title,
          )
          .toEqual({ words: line, title: line });
      // The running role and the four whose client is known.
      await expectOnLine(page.locator(".global-roster a.agent-row"), 5, table);
      await frame(page, info, "common-list");
    });

    test(`the project's list has the client on the row's line, ${at}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height });
      await open(page, language, theme, `/?project=${teamId}&tab=agents`);
      await page.locator(".row-fold-toggle").click();
      const list = page.locator(".project-body .roster-table[data-live]");
      const row = (role: Common_AdapterRole) =>
        list.locator(`[data-role-key="${role.key}"]`);
      await expect(row(chose)).toContainText(words.newChosen(chosen.label));
      await expect(row(blocked)).toContainText(
        words.chosenBlocked(signedOut.label, words.reasons.signedOut),
      );
      await expect(row(planned)).toContainText(words.newByPlan(free.label));
      await expect(list.locator(".roster-columns")).toBeVisible({
        visible: width === 1440,
      });
      // The running role and the three whose client is known.
      await expectOnLine(list.locator(".agent-row"), 4, width === 1440);
      await frame(page, info, "project-list");
    });
  }

for (const language of ["ru", "en"] as const)
  for (const width of [390, 800, 1200])
    test(`ADE-997 frame: Agents, ${language}-${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await open(page, language, "dark", "/?section=agents");
      const roster = page.locator(".global-roster");
      await expect(
        roster.locator(`a[data-role="${planned.id}"]`),
      ).toBeVisible();
      await expect(
        roster.locator(`a[data-role="${unpicked.id}"]`),
      ).toBeVisible();
      await shot(page, {
        path: info.outputPath(`ade-997-agents-${language}-${width}.png`),
        animations: "disabled",
      });
    });
