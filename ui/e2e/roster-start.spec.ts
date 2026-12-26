import { expect, test, type Locator, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { ru } from "../src/i18n/ru";
import type {
  Common_RoleRecovery,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import type { Result } from "../src/ipc/wire";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ahead,
  ago,
  controlRequests,
  mainAccount,
  nightAccount,
  planQuestions,
  publishTerminal,
  roles,
  teamId,
  terminals,
  type ControlSetup,
} from "./support/control-core";

const rosterUrl = `/?project=${teamId}&tab=agents`;
const longName =
  "Разработчик платёжного шлюза и сопровождения международных переводов";
const accountName = accounts.find(
  (account) => account.id === mainAccount,
)!.label;
const startText = ru.team.roster.live;
const recoveryText = ru.control.recovery;
const id = (number: number) =>
  `01a254bc-f780-7887-8887-${String(number).padStart(12, "0")}`;

const removal = readFileSync(".github/ade-887-removal", "utf8").trim();

function stopped(position: number, title: string, resumable = false) {
  const source = terminals[0]!;
  return {
    ...source,
    id: id(position * 2),
    title,
    title_user: title,
    position,
    state: "exited",
    exit: {
      status: { kind: "unix_code", code: 1 },
      reason: "exited",
      forced: false,
      at: ago(10),
    },
    agent: {
      ...source.agent!,
      role_id: id(position * 2 + 1),
      state: "ended",
      state_since: ago(10),
      session: {
        ...source.agent!.session,
        verification: resumable ? "verified" : "unverified",
        resumable,
      },
    },
  } satisfies Common_Terminal;
}

function recovery(waiting: string, next = ahead(90)): Common_RoleRecovery {
  return {
    on_reboot: true,
    on_reset: true,
    on_crash: true,
    pm_role_id: null,
    authority: "ade",
    revision: 1,
    duty_role_id: null,
    state: "waiting",
    cause: "reset",
    attempts: 1,
    waiting,
    next_check_at: next,
    deadline_at: ahead(120),
    last: null,
    ...(waiting === "sign_in" ? { waiting_account_id: mainAccount } : {}),
  };
}

const planned: Result<"account.plan.preview"> = {
  outcome: null,
  active: null,
  next: {
    account_id: mainAccount,
    client: "claude_code",
    model: "claude-opus-5-5",
    transition: "start",
  },
  reason: null,
  retry_at: null,
  limits: [],
  auto_move: false,
  skipped: [],
};

const pmTab = stopped(0, "ПМ");
const pm = {
  ...pmTab,
  state: "running",
  exit: null,
  agent: { ...pmTab.agent, state: "waiting_input" },
} satisfies Common_Terminal;

async function open(
  page: Page,
  agents: Common_Terminal[],
  setup: Pick<
    ControlSetup,
    "accounts" | "launches" | "planPreviews" | "recovery"
  > = {},
) {
  await page.addInitScript((activeRemoval) => {
    localStorage.setItem("ade.ui.language.v1", "ru");
    sessionStorage.setItem("ade.887.removal", activeRemoval);
  }, removal);
  const listed = [pm, ...agents].map((tab) => ({
    ...roles[1]!,
    id: tab.agent!.role_id,
    key: tab === pm ? "pm" : `worker-${tab.position}`,
    title: tab.title,
    terminal_id: tab.id,
    state: tab.agent!.state,
    control: {
      ...roles[1]!.control!,
      set: tab === pm ? ("pm" as const) : ("worker" as const),
      launch: null,
    },
  }));
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: listed,
    terminals: [pm, ...agents],
    ...setup,
  });
  await page.goto(rosterUrl);
  if (removal === "button-column") {
    // Put the action back in the old narrow arrow column.
    await page.addStyleTag({
      content: `
        .roster-table[data-live] .roster-item:has(> .roster-start) {
          grid-template-columns: minmax(0, 1fr) 1.25rem;
        }
        .roster-table[data-live] .roster-item > .roster-start {
          grid-column: 2;
          grid-row: 1;
          overflow: hidden;
          padding-inline: 0;
        }
      `,
    });
  }
}

const opener = (page: Page, tab: Common_Terminal) =>
  page.locator(`[data-opener="roster:${tab.id}"]`);
const row = (page: Page, tab: Common_Terminal) =>
  page.locator(".roster-item").filter({ has: opener(page, tab) });
const start = (page: Page, tab: Common_Terminal) =>
  row(page, tab).getByRole("button", { name: startText.start(tab.title) });
const state = (page: Page, tab: Common_Terminal) =>
  row(page, tab).locator(".agent-state");
const starts = async (page: Page) =>
  (await controlRequests(page))
    .filter(({ op }) => op === "agent.relaunch")
    .map(({ args }) => args);

const signedOutAccounts = (id: string) =>
  accounts.map((account) =>
    account.id === id
      ? {
          ...account,
          sign_in: { ...account.sign_in, state: "signed_out" as const },
        }
      : account,
  );

test(
  "a stopped agent starts from its roster row and the page stays on Agents",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    await open(page, [tab], {
      launches: ["started"],
      planPreviews: { [tab.agent.role_id]: planned },
    });
    await start(page, tab).click();
    await expect
      .poll(() => starts(page), { message: "the row sends the start request" })
      .toMatchObject([
        {
          role_id: tab.agent.role_id,
          expect_generation: tab.generation,
          session: "new",
          expect_account_id: mainAccount,
        },
      ]);
    await expect(opener(page, tab)).toHaveAttribute(
      "data-state",
      "waiting_input",
    );
    await expect(page).toHaveURL(/[?&]tab=agents(?:&|$)/);
  },
);

test(
  "a refused start stays under its own row when another agent's row changes",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    const other = stopped(2, "Проверяющий");
    await open(page, [tab, other], { launches: ["no_account"] });
    await start(page, tab).click();
    const refusal = row(page, tab).getByRole("alert");
    await expect(
      refusal,
      "the refused start is answered in its row",
    ).toContainText("нет зарегистрированного аккаунта");
    await publishTerminal(page, {
      ...other,
      state: "running",
      agent: { ...other.agent, state: "waiting_input" },
    });
    await expect(opener(page, other)).toHaveAttribute(
      "data-state",
      "waiting_input",
    );
    await expect(refusal).toBeVisible();
    await expect(refusal).toContainText("нет зарегистрированного аккаунта");
    await expect(row(page, other).getByRole("alert")).toHaveCount(0);
  },
);

test(
  "after the announced try failed the row resumes the same session on request",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик", true);
    await open(page, [tab], {
      recovery: { [tab.agent.role_id]: recovery("try_failed", ago(1)) },
      launches: ["started"],
    });
    await expect(state(page, tab)).toHaveText(recoveryText.tryFailed);
    await expect(
      start(page, tab),
      "the failed scheduled try leaves Start available",
    ).toBeEnabled();
    await start(page, tab).click();
    await expect
      .poll(() => starts(page))
      .toMatchObject([
        {
          role_id: tab.agent.role_id,
          expect_generation: tab.generation,
          session: "resume",
        },
      ]);
  },
);

test(
  "a lost sign-in answers at the row and its account action opens the agent's picker",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    const tab = { ...stopped(1, "Разработчик"), state: "lost" as const };
    await open(page, [tab], {
      accounts: signedOutAccounts(mainAccount),
      recovery: { [tab.agent.role_id]: recovery("sign_in") },
      planPreviews: {
        [tab.agent.role_id]: {
          ...planned,
          next: null,
          choice: {
            account_id: mainAccount,
            client: "claude_code",
            applies: true,
            reason: "signed_out",
            retry_at: null,
          },
        },
      },
    });
    await expect(state(page, tab)).toHaveText(
      recoveryText.waitingFor(recoveryText.waitingSignIn(accountName)),
    );
    await expect(
      start(page, tab),
      "lost sign-in leaves Start available",
    ).toBeEnabled();
    await start(page, tab).click();
    const refusal = row(page, tab).getByRole("alert");
    await expect(refusal).toContainText(
      ru.core.launchAccount.reasons.signedOut,
    );
    expect(await starts(page)).toEqual([]);
    await expect(page).toHaveURL(/[?&]tab=agents(?:&|$)/);
    await refusal
      .getByRole("button", { name: ru.core.launchAccount.chooseAnother })
      .click();
    await expect(
      page,
      "the account refusal action routes to the agent tab",
    ).toHaveURL(/[?&]tab=terminals(?:&|$)/);
    await expect(
      page.getByRole("dialog", { name: ru.handover.title }),
    ).toBeVisible();
  },
);

test(
  "automatic recovery keeps its announced time and withholds the row action",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    const automatic = stopped(1, "Разработчик");
    const manual = stopped(2, "Проверяющий");
    const starting = stopped(3, "Дежурный");
    const next = ahead(90);
    await open(page, [automatic, manual, starting], {
      recovery: {
        [automatic.agent.role_id]: recovery("limit", next),
        [starting.agent.role_id]: { ...recovery("limit"), state: "starting" },
      },
    });
    await expect(state(page, automatic)).toHaveText(
      recoveryText.comesBack.next(next),
    );
    await expect(
      start(page, automatic),
      "scheduled automatic recovery has no Start",
    ).toHaveCount(0);
    await expect(state(page, starting)).toHaveText(
      recoveryText.comesBack.starting,
    );
    await expect(start(page, starting)).toHaveCount(0);
    await expect(start(page, manual)).toBeEnabled();
  },
);

test(
  "the named arrow and Start are separate keyboard stops in roster order",
  {
    tag: "@webkit",
  },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    await open(page, [tab]);
    const arrow = row(page, tab).getByRole("button", {
      name: ru.control.role.openTabLabel(tab.title),
    });
    await arrow.focus();
    await page.keyboard.press("Tab");
    await expect(start(page, tab)).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(arrow, "the arrow is a separate keyboard stop").toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/[?&]tab=terminals(?:&|$)/);
    expect(await starts(page)).toEqual([]);
  },
);

test(
  "the roster previews only each visible Start session and the agent tab still previews new and resume",
  {
    tag: "@chromium",
  },
  async ({ page }) => {
    const resume = stopped(1, "Разработчик", true);
    const newSession = stopped(2, "Проверяющий");
    const automatic = stopped(3, "Автор документации", true);
    const agents = [resume, newSession, automatic];
    await open(page, agents, {
      recovery: { [automatic.agent.role_id]: recovery("limit") },
      planPreviews: Object.fromEntries(
        agents.map((tab) => [tab.agent.role_id, planned]),
      ),
    });
    const sessions = async (tab: Common_Terminal) =>
      (await planQuestions(page))
        .filter(({ role_id }) => role_id === tab.agent?.role_id)
        .map(({ session }) => session ?? "role");
    await expect(start(page, resume)).toBeEnabled();
    await expect(start(page, newSession)).toBeEnabled();
    const first = {
      resume: await sessions(resume),
      fresh: await sessions(newSession),
      automatic: await sessions(automatic),
    };
    console.log("Roster launch previews", first);
    expect(
      first,
      "the roster asks for only the visible actions' sessions",
    ).toEqual({
      resume: ["resume"],
      fresh: ["new"],
      automatic: [],
    });

    await publishTerminal(page, {
      ...resume,
      generation: resume.generation + 1,
    });
    await expect.poll(() => sessions(resume)).toEqual(["resume", "resume"]);
    expect(await sessions(newSession)).toEqual(["new"]);
    expect(await sessions(automatic)).toEqual([]);

    await opener(page, resume).click();
    await expect(page).toHaveURL(/[?&]tab=terminals(?:&|$)/);
    await expect
      .poll(async () => (await sessions(resume)).slice(2).sort(), {
        message: "the tab still previews both launch sessions and the role",
      })
      .toEqual(["new", "resume", "role"]);
  },
);

async function expectWholeRowWords(shown: Locator) {
  await expect(shown).toBeVisible();
  const faults = await shown.evaluate((element) => {
    const clipping = new Map<Element, boolean>();
    for (let box: Element | null = element; box; box = box.parentElement) {
      const { overflowX, overflowY } = getComputedStyle(box);
      clipping.set(box, overflowX !== "visible" || overflowY !== "visible");
      if (box.matches(".roster-item")) break;
    }
    const row = element.closest(".roster-item")!.getBoundingClientRect();
    const width = document.documentElement.clientWidth;
    const problems: string[] = [];
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
        const range = new Range();
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        const [part, split] = range.getClientRects();
        if (
          !part ||
          split ||
          part.left < Math.max(0, row.left) - 0.5 ||
          part.right > Math.min(width, row.right) + 0.5
        ) {
          problems.push(word[0]);
          continue;
        }
        for (const [box, clips] of clipping) {
          if (!clips) continue;
          const room = box.getBoundingClientRect();
          if (part.left < room.left - 0.5 || part.right > room.right + 0.5)
            problems.push(word[0]);
        }
      }
    }
    return problems;
  });
  expect(faults, "the name, state and Start remain whole in the row").toEqual(
    [],
  );
}

for (const [width, height] of [
  [390, 844],
  [800, 600],
  [1440, 900],
] as const)
  test(
    `the stopped row keeps its long name, stop reason and Start whole at ${width}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "phone card, minimum desktop window, and wide roster table use different space",
      },
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height });
      const long = {
        ...stopped(1, longName),
        waits: { id: "limit_reset:1", reason: "limit_reset", since: ago(5) },
      } satisfies Common_Terminal;
      const refused = stopped(2, "Проверяющий");
      const failed = stopped(3, "Автор документации");
      const signedOut = stopped(4, "Дежурный разработчик");
      const automatic = stopped(5, "Разработчик интеграций");
      await open(page, [long, refused, failed, signedOut, automatic], {
        accounts: signedOutAccounts(nightAccount),
        launches: ["started"],
        planPreviews: {
          [long.agent.role_id]: planned,
          [refused.agent.role_id]: {
            ...planned,
            next: null,
            choice: {
              account_id: mainAccount,
              client: "claude_code",
              applies: true,
              reason: "ceiling_reached",
              retry_at: null,
            },
          },
          [failed.agent.role_id]: planned,
          [signedOut.agent.role_id]: planned,
        },
        recovery: {
          [failed.agent.role_id]: recovery("try_failed"),
          [signedOut.agent.role_id]: {
            ...recovery("sign_in"),
            waiting_account_id: nightAccount,
          },
          [automatic.agent.role_id]: recovery("limit"),
        },
      });
      const frame = async (name: string, of: Locator) => {
        await of.evaluate((element) =>
          element.scrollIntoView({ block: "center" }),
        );
        await shot(page, {
          path: info.outputPath(`ade-887-ru-${width}-${name}.png`),
          animations: "disabled",
        });
      };
      await expect(state(page, long)).toHaveText(
        ru.terminal.role.limitWasReset,
      );
      await expect(start(page, long)).toBeEnabled();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await expectWholeRowWords(
        row(page, long).locator(".agent-row-name-text"),
      );
      await expectWholeRowWords(
        state(page, long).locator(":scope > span:last-child"),
      );
      await expectWholeRowWords(
        start(page, long).locator(".role-action-label"),
      );
      await frame("stopped", row(page, long));
      await start(page, long).click();
      await expect(opener(page, long)).toHaveAttribute(
        "data-state",
        "waiting_input",
      );
      await frame("after-press", row(page, long));

      await start(page, failed).scrollIntoViewIfNeeded();
      await expectWholeRowWords(
        state(page, failed).locator(":scope > span:last-child"),
      );
      await frame("failed-try", row(page, failed));
      await expect(state(page, signedOut)).toContainText("входа в аккаунт");
      await frame("sign-in-lost", row(page, signedOut));
      await expect(start(page, automatic)).toHaveCount(0);
      await frame("automatic-return", row(page, automatic));

      await start(page, refused).click();
      const refusal = row(page, refused).getByRole("alert");
      await expect(refusal).toContainText(
        ru.core.launchAccount.reasons.ceiling,
      );
      await frame("refusal", row(page, refused));
    },
  );
