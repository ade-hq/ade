// Probe only, no expectation about the change: frames of the lists.
// ADE-606: the common «Агенты» names the account a person chose for a role that
// waits for its start, and in both lists of agents the client's mark and name
// stand on the line of the row's other cells. The words and their boxes are
// read as they stand on the screen, not in the layout that is hidden.
import { expect, test, type Page } from "@playwright/test";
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
    sign_in: { ...source.sign_in, state },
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

for (const [language, width, theme] of [
  ["ru", 390, "dark"],
  ["ru", 1440, "dark"],
  ["ru", 390, "light"],
  ["ru", 1440, "light"],
  ["en", 390, "dark"],
  ["en", 1440, "dark"],
] as const)
  test(`frames of both lists, ${language}-${String(width)}-${theme}`, async ({
    page,
  }, info) => {
    for (const [name, url, row] of [
      ["common-list", "/?section=agents", ".global-roster a.agent-row"],
      [
        "project-list",
        `/?project=${teamId}&tab=agents`,
        ".project-body .agent-row",
      ],
    ] as const) {
      await page.setViewportSize({ width, height: width === 390 ? 1500 : 900 });
      await open(page, language, theme, url);
      // The client of this role is the plan's to give: its row is the last answer.
      await expect(
        page.locator(row).filter({ hasText: planned.title }),
      ).toContainText("GPT-5.6");
      await expectColumns(page);
      await shot(page, {
        path: info.outputPath(
          `probe-606-${name}-${language}-${String(width)}-${theme}.png`,
        ),
        animations: "disabled",
      });
    }
  });
