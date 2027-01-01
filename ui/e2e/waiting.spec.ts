// ADE-441: «Обзор» lists what waits for the owner in every project, and the
// left panel counts it. The rows are read from their own sources and
// answered through them, so an answer given in another window takes the row
// away here too, and a source that does not answer says so in its place.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import { offCentre } from "./support/labels";
import {
  accounts,
  addControlCore,
  agentRole,
  agentTerminal,
  ahead,
  controlRequests,
  keyAccount,
  leadRole,
  mainAccount,
  publishTerminal,
  roles,
  singleId,
  teamId,
  teamProject,
  updateAccount,
  waitingCore,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import {
  approvalsWait,
  besideOtherTabs,
  ciWaits,
  everythingWaits,
  longProject,
  longTitle,
  longTitleWaits,
  newProposal,
  newQuestion,
  nothingKnown,
  nothingWaits,
  oldProposal,
  oldQuestion,
  readyTask,
  singleProposal,
  sourceFails,
  stalledTask,
  storeId,
} from "./support/waiting-core";

const widths = [390, 1024, 1200, 1440] as const;
const languages = ["ru", "en"] as const;
type Language = (typeof languages)[number];

const labels = {
  ru: {
    overview: "Обзор",
    nothing: "Ничего не ждёт",
    proposalsFailed: `Не удалось прочитать предложения проекта «${longProject}».`,
    approvalsFailed: "Не удалось прочитать запросы на разрешение.",
    retry: "Повторить",
    count: (count: number) => `Ждёт вас: ${String(count)}`,
    countFailed: (count: number) =>
      `Ждёт вас: ${String(count)}. Прочитать удалось не всё.`,
    agents: "Агенты",
  },
  en: {
    overview: "Overview",
    nothing: "Nothing waiting",
    proposalsFailed: `Could not read the proposals of “${longProject}”.`,
    approvalsFailed: "Could not read the approval requests.",
    retry: "Retry",
    count: (count: number) => `Waiting for you: ${String(count)}`,
    countFailed: (count: number) =>
      `Waiting for you: ${String(count)}. Not everything could be read.`,
    agents: "Agents",
  },
};

async function open(
  page: Page,
  setup: ReturnType<typeof nothingWaits>,
  {
    width = 1440,
    language = "ru",
    url = "/?section=overview",
  }: { width?: number; language?: Language; url?: string } = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

const kind = (page: Page, name: string) =>
  page.locator(`.waiting-kind[data-kind="${name}"]`);
const row = (page: Page, id: string) => page.locator(`[data-waiting="${id}"]`);
const order = (page: Page, name: string) =>
  kind(page, name)
    .locator("[data-waiting]")
    .evaluateAll((rows) => rows.map((item) => item.dataset.waiting));
/** The count in the left panel, as it is read out. */
const railCount = (page: Page) =>
  page.locator(".workspace > .sections .section-count .visually-hidden");

/** The tab a project shows in «Терминалы». */
const shownTab = (page: Page) =>
  page.locator('.terminal-tab[aria-selected="true"]');

/** Every list has answered or refused, so nothing on the page is on its way. */
async function settled(page: Page) {
  await expect(page.locator('.waiting-page[aria-busy="true"]')).toHaveCount(0);
  await expect(
    page.locator('.section-count[data-state="loading"]'),
  ).toHaveCount(0);
}

test("two agents with a refused key share one account row in the Overview", async ({
  page,
}, info) => {
  const setup = nothingWaits();
  const subscription = accounts.find(({ id }) => id === mainAccount)!;
  const linked = {
    ...subscription,
    kind: "api_key",
    key: {
      state: "stored",
      added_at: subscription.created_at,
      checked_at: subscription.created_at,
    },
  } as const;
  const worker = setup.waiting.terminals.find(
    ({ id }) => id === workerTerminal,
  )!;
  const first = {
    ...worker,
    agent: { ...worker.agent!, state: "waiting_input" },
  } satisfies Common_Terminal;
  const second = {
    ...first,
    id: "01a254bc-f780-7041-8041-000000000101",
    title: "Ревьюер",
    agent: { ...first.agent, role_id: "01a254bc-f780-7041-8041-000000000102" },
  } satisfies Common_Terminal;
  const pm = {
    ...first,
    id: "01a254bc-f780-7041-8041-000000000103",
    title: "PM",
    title_user: "PM",
    agent: { ...first.agent, role_id: leadRole },
  } satisfies Common_Terminal;
  setup.waiting.terminals = [pm, first, second];
  const linkedSetup = {
    ...setup,
    accounts: accounts.map((account) =>
      account.id === mainAccount ? linked : account,
    ),
  };
  await open(page, linkedSetup, { width: 1440, url: "/" });
  await settled(page);
  const waits = kind(page, "permissions").locator("[data-waiting]");
  const card = page.locator(`.rail [data-project-id="${teamId}"]`);
  const cardState = card.locator(".project-item-state");
  const summary = page.locator('.project-now-line[data-line="stands"]');
  await expect(cardState).toContainText("свободен");
  const refused = (terminal: Common_Terminal): Common_Terminal => ({
    ...terminal,
    key_sign_in_refusal: { account_id: mainAccount },
    waits: {
      id: `key_sign_in:${terminal.id}`,
      reason: "key_sign_in",
      since: terminal.agent!.state_since,
    },
  });
  await publishTerminal(page, refused(first));
  await expect(cardState).toContainText("ключ API отклонён");
  await expect(card.locator(".project-dot")).toHaveAttribute(
    "data-tone",
    "warn",
  );
  await publishTerminal(page, refused(second));
  await page
    .locator(".workspace > .sections")
    .getByRole("link", { name: labels.ru.overview, exact: true })
    .click();
  await expect(waits).toHaveCount(1);
  await expect(waits.first()).toContainText("Ключ API аккаунта");
  await expect(summary).toContainText("ключ API отклонён");

  for (const width of [...widths].reverse()) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await shot(page, {
      path: info.outputPath(`key-sign-in-overview.ru.${width}.png`),
    });
  }
  await publishTerminal(page, {
    ...refused(first),
    state: "exited",
    process: null,
    waits: undefined,
    agent: { ...first.agent, state: "ended" },
  });
  await expect(waits).toHaveCount(1);
  await publishTerminal(page, second);
  await expect(waits).toHaveCount(0);

  await publishTerminal(page, refused(second));
  await expect(waits).toHaveCount(1);
  await updateAccount(page, subscription);
  await expect(waits).toHaveCount(0);
  await updateAccount(page, linked);
  await expect(waits).toHaveCount(1);
  await waits.first().click();
  await expect(page).toHaveURL(
    new RegExp(`[?&]settings=accounts.*#account-${mainAccount}$`),
  );
});

test("the tab lets the person answer a question while the linked key is refused", async ({
  page,
}) => {
  const setup = everythingWaits();
  const terminal = setup.waiting.terminals.find(
    ({ id }) => id === agentTerminal,
  )!;
  const agent = terminal.agent!;
  const input = JSON.stringify({
    questions: [
      { question: "Какой срок указать?", options: [{ label: "30 дней" }] },
    ],
  });
  setup.waiting.permissions[agentTerminal] = {
    request_id: "key-wait-question",
    tool: "AskUserQuestion",
    input,
    input_bytes: new TextEncoder().encode(input).length,
    can_allow: false,
    allow_after: "answers",
  };
  terminal.agent = { ...agent, state: "waiting_approval" };
  terminal.key_sign_in_refusal = { account_id: mainAccount };

  const linkedSetup = {
    ...setup,
    accounts: accounts.map((account) =>
      account.id === mainAccount
        ? {
            ...account,
            kind: "api_key",
            key: {
              state: "stored",
              added_at: account.created_at,
              checked_at: account.updated_at,
            },
          }
        : account,
    ),
  } satisfies ReturnType<typeof nothingWaits> &
    Pick<Parameters<typeof addControlCore>[1], "accounts">;
  await open(page, linkedSetup);
  const asked = row(page, agentTerminal);
  await asked.getByRole("button").first().click();
  await asked
    .getByRole("button", { name: "Открыть диалог", exact: true })
    .click();
  const header = page.locator(".role-tab-header:visible");
  const badge = header.locator(".role-tab-state:visible").first();
  const refusal = header.locator("[data-key-sign-in-refusal]");
  const composer = page.locator(".managed-composer .managed-approval");

  await expect(badge).toHaveText("Ждёт подтверждения");
  await expect(badge).toHaveAttribute("data-state", "waiting_approval");
  await expect(refusal).toContainText("не смог войти по ключу API");
  await composer.getByRole("radio", { name: "30 дней" }).check();
  await composer.getByRole("button", { name: "Ответить", exact: true }).click();
  await expect(composer).toHaveCount(0);
  expect(
    (await controlRequests(page)).filter(({ op }) => op === "dialogue.turn"),
  ).toMatchObject([
    {
      args: {
        terminal_id: agentTerminal,
        action: {
          kind: "allow",
          request_id: "key-wait-question",
          answers: [{ choices: [0] }],
        },
      },
    },
  ]);
  await expect(refusal).toContainText("не смог войти по ключу API");
  await expect(badge).toHaveAttribute("data-state", "waiting_decision");
});

test("the Overview names a question ahead of an older rejected-key wait", async ({
  page,
}) => {
  const setup = nothingWaits();
  const subscription = accounts.find(({ id }) => id === mainAccount)!;
  const linked = {
    ...subscription,
    kind: "api_key",
    key: {
      state: "stored",
      added_at: subscription.created_at,
      checked_at: subscription.updated_at,
    },
  } as const;
  const worker = setup.waiting.terminals.find(
    ({ id }) => id === workerTerminal,
  )!;
  const since = worker.agent!.state_since;
  worker.key_sign_in_refusal = { account_id: mainAccount };
  worker.waits = {
    id: `key_sign_in:${worker.id}`,
    reason: "key_sign_in",
    since,
  };
  const pm = {
    ...worker,
    id: "01a254bc-f780-7041-8041-000000000103",
    title: "ПМ",
    key_sign_in_refusal: undefined,
    agent: { ...worker.agent!, role_id: leadRole, state: "waiting_input" },
    waits: undefined,
  } satisfies Common_Terminal;
  setup.waiting.terminals.push(pm);
  const linkedSetup = {
    ...setup,
    accounts: accounts.map((account) =>
      account.id === mainAccount ? linked : account,
    ),
  };
  await open(page, linkedSetup, { url: "/" });
  const card = page.locator(
    `.rail [data-project-id="${teamId}"] .project-item-state`,
  );
  await expect(card).toContainText("ключ API отклонён");
  await publishTerminal(page, {
    ...pm,
    agent: { ...pm.agent, state: "waiting_approval" },
    waits: {
      id: "permission:1:question",
      reason: "question",
      since: new Date().toISOString(),
    },
  });
  await expect.soft(card).toContainText("ждёт ответа");
  await page
    .locator(".workspace > .sections")
    .getByRole("link", { name: labels.ru.overview, exact: true })
    .click();
  const summary = page.locator(
    `.project-now[data-project="${teamProject.key}"] .project-now-line[data-line="stands"]`,
  );
  await expect.soft(summary).toContainText("ждёт ответа");
});

test("a replaced Codex key leaves the idle worker's unread row in the Overview", async ({
  page,
}) => {
  const setup = nothingWaits();
  const source = setup.waiting.terminals.find(
    ({ id }) => id === workerTerminal,
  )!;
  const linked = accounts.find(({ id }) => id === keyAccount)!;
  const checked = {
    ...linked,
    key: {
      state: "stored",
      added_at: linked.created_at,
      checked_at: linked.created_at,
    },
  } as const;
  const idle = {
    ...source,
    unread_mail: true,
    unread_mail_count: 1,
    agent: { ...source.agent!, client: "codex", state: "waiting_input" },
  } satisfies Common_Terminal;
  const since = idle.agent.state_since;
  setup.waiting.terminals = [
    {
      ...idle,
      key_sign_in_refusal: { account_id: keyAccount },
      waits: { id: "key_sign_in:1", reason: "key_sign_in", since },
    },
  ];
  const linkedSetup = {
    ...setup,
    unreadWait: "unread_wait_routing" as const,
    accounts: accounts.map((account) =>
      account.id === keyAccount ? checked : account,
    ),
  };
  await open(page, linkedSetup);
  const refusal = kind(page, "permissions").locator(
    `[data-waiting="${keyAccount}"]`,
  );
  const unread = kind(page, "permissions").locator(
    `[data-waiting="${workerTerminal}"]`,
  );
  await expect(refusal).toBeVisible();
  await expect(unread).toHaveCount(0);

  await publishTerminal(page, {
    ...idle,
    waits: { id: "unread:1", reason: "unread", since },
  });
  await expect(refusal).toHaveCount(0);
  await expect(unread).toHaveCount(1);
  await expect(
    unread.getByText(
      "Разработчик 2: не прочитано писем: 1. Напишите агенту, чтобы он продолжил",
      { exact: true },
    ),
  ).toBeVisible();
});

/**
 * What a narrow row must not do: split a word of a project's name or of a
 * button between two lines, or cut a row's time or a button.
 */
async function damaged(page: Page) {
  return page.locator(".waiting-page").evaluate((root) => {
    const shown = (selector: string) =>
      [...root.querySelectorAll<HTMLElement>(selector)].filter(
        (element) => element.getClientRects().length > 0,
      );
    /** How many lines each piece of the element's text takes. */
    const lines = (element: Element, piece: RegExp) => {
      const found: { text: string; lines: number }[] = [];
      const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const node = walker.currentNode;
        for (const match of (node.textContent ?? "").matchAll(piece)) {
          const range = document.createRange();
          range.setStart(node, match.index);
          range.setEnd(node, match.index + match[0].length);
          const rects = [...range.getClientRects()].filter(
            (rect) => rect.width > 0,
          );
          const tops = new Set(rects.map((rect) => Math.round(rect.top)));
          found.push({ text: match[0], lines: tops.size });
        }
      }
      return found;
    };
    const split = [
      ...shown(
        ".waiting-where, .approval-project, button:not(.ov-row)",
      ).flatMap(
        // A line may end after a hyphen.
        (element) => lines(element, /[^\s-]+/g),
      ),
      ...shown(".ov-row-meta").flatMap((element) => lines(element, /.+/g)),
    ]
      .filter((piece) => piece.lines > 1)
      .map((piece) => `split: ${piece.text}`);
    // Both widths are rounded, so one pixel says nothing.
    const cut = shown("button, .ov-row-meta")
      .filter((element) => {
        const { left, right } = element.getBoundingClientRect();
        return (
          left < -1 ||
          right > window.innerWidth + 1 ||
          (element.clientWidth > 0 &&
            element.scrollWidth > element.clientWidth + 1)
        );
      })
      .map((element) => `cut: ${element.textContent ?? ""}`);
    return [...split, ...cut];
  });
}

async function noSideScroll(page: Page, width: number) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
}

for (const width of widths) {
  for (const language of languages) {
    const text = labels[language];
    const at = `${language}-${String(width)}`;
    const frame = async (
      page: Page,
      info: { outputPath(name: string): string },
      name: string,
      fullPage = true,
    ) => {
      await settled(page);
      await page.evaluate(async () => {
        await document.fonts.ready;
      });
      await noSideScroll(page, width);
      if (await page.locator(".waiting-page").isVisible())
        expect(await damaged(page)).toEqual([]);
      await shot(page, {
        path: info.outputPath(`ade-441-${name}-${at}.png`),
        animations: "disabled",
        fullPage,
      });
    };

    test(`everything that waits over the projects, ${at}`, async ({
      page,
    }, info) => {
      // Three projects, one with a long name, also among the approvals.
      const { approvals } = approvalsWait(3, [teamId, storeId, singleId]);
      await open(
        page,
        { ...everythingWaits(), approvals },
        { width, language },
      );
      await expect(page.locator(".waiting-page [data-waiting]")).toHaveCount(
        11,
      );
      await expect(kind(page, "merges").locator("[data-waiting]")).toHaveCount(
        1,
      );
      await expect(
        kind(page, "approvals").locator(".approval-project"),
      ).toHaveText(["Платёжный шлюз", longProject, "Сайт"]);
      await expect(row(page, oldProposal)).toContainText(longProject);
      await frame(page, info, "list-three-projects");
      await row(page, oldProposal).getByRole("button").first().click();
      await expect(
        row(page, oldProposal).locator(".owner-page-card"),
      ).toBeVisible();
      await frame(page, info, "list-proposal-open");
      await row(page, oldProposal).getByRole("button").first().click();
      await row(page, agentTerminal).getByRole("button").first().click();
      await expect(
        row(page, agentTerminal).locator(".managed-approval pre"),
      ).toContainText("npm run build");
      await frame(page, info, "list-permission-open");
      await row(page, agentTerminal).getByRole("button").first().click();
      const asked = row(page, approvals[1]!.id);
      await asked.getByRole("button").first().click();
      await expect(asked.locator(".approval-actions")).toBeVisible();
      await frame(page, info, "list-approval-open");
      if (width >= 1200) return;
      // The panel is behind the menu button here.
      await page.locator(".topbar-menu").click();
      await expect(
        page.locator("dialog.drawer[open] .section-count .visually-hidden"),
      ).toHaveText(text.count(11));
      await frame(page, info, "menu-three-projects", false);
    });

    test(`a source that does not answer, ${at}`, async ({ page }, info) => {
      await open(page, sourceFails(), { width, language });
      await expect(kind(page, "proposals").getByRole("alert")).toContainText(
        text.proposalsFailed,
      );
      await expect(kind(page, "approvals").getByRole("alert")).toContainText(
        text.approvalsFailed,
      );
      await expect(kind(page, "merges").locator("[data-waiting]")).toHaveCount(
        1,
      );
      await expect(page.locator(".waiting-page")).not.toContainText(
        text.nothing,
      );
      await frame(page, info, "list-source-failed");
    });

    test(`nothing waits, ${at}`, async ({ page }, info) => {
      await open(page, nothingWaits(), { width, language });
      await expect(page.locator(".section-empty")).toContainText(text.nothing);
      await expect(page.locator(".section-count")).toHaveCount(0);
      await frame(page, info, "list-empty");
    });

    test(`the row a notice opens, ${at}`, async ({ page }, info) => {
      await open(page, everythingWaits(), {
        width,
        language,
        url: `/?section=overview&waiting=${newQuestion}`,
      });
      await expect(row(page, newQuestion).getByRole("textbox")).toBeVisible();
      await expect(
        row(page, newQuestion).getByRole("button").first(),
      ).toBeFocused();
      await expect(row(page, newQuestion)).toBeInViewport();
      // The address lets go of the row, so a reload does not open it again.
      expect(new URL(page.url()).searchParams.has("waiting")).toBe(false);
      await frame(page, info, "list-from-notice");
    });

    test(`a proposal in a project with one agent, ${at}`, async ({
      page,
    }, info) => {
      await open(page, everythingWaits(), {
        width,
        language,
        url: `/?project=${singleId}`,
      });
      await expect(row(page, singleProposal)).toBeVisible();
      await expect(row(page, newProposal)).toHaveCount(0);
      await expect(
        page.getByRole("tab", { name: text.agents, exact: true }),
      ).toHaveCount(0);
      // The panel counts every project; below 1200 it is behind the menu.
      if (width >= 1200)
        await expect(railCount(page)).toHaveText(text.count(9));
      await frame(page, info, "project-one-agent");
    });

    test(`a very long title, ${at}`, async ({ page }, info) => {
      await open(page, longTitleWaits(), { width, language });
      const button = row(page, oldProposal).getByRole("button").first();
      await expect(button).toHaveAttribute("title", longTitle);
      await button.click();
      await expect(
        row(page, oldProposal).getByRole("heading", { name: longTitle }),
      ).toBeVisible();
      await frame(page, info, "list-long-title");
    });
  }
}

test("the oldest comes first, each row names its project, and the panel counts the rows", async ({
  page,
}) => {
  await open(page, everythingWaits());
  await expect(railCount(page)).toHaveText(labels.ru.count(9));
  expect(await order(page, "proposals")).toEqual([
    oldProposal,
    singleProposal,
    newProposal,
  ]);
  expect(await order(page, "questions")).toEqual([oldQuestion, newQuestion]);
  // The task whose check has not passed is not offered.
  expect(await order(page, "merges")).toEqual([readyTask]);
  await expect(row(page, oldProposal)).toContainText(longProject);
  await expect(row(page, singleProposal)).toContainText("Сайт");
  await expect(row(page, newQuestion)).toContainText("Платёжный шлюз");
  await expect(row(page, workerTerminal)).toContainText("Платёжный шлюз");
  await expect(row(page, readyTask)).toContainText("Платёжный шлюз");
  await expect(row(page, agentTerminal)).toContainText("Агент");
  await expect(row(page, agentTerminal)).toContainText("Сайт");
  await expect(page.locator(".approval-project")).toHaveText("Платёжный шлюз");
  // The link keeps the section's own name.
  await expect(
    page
      .locator(".workspace > .sections")
      .getByRole("link", { name: labels.ru.overview, exact: true }),
  ).toBeVisible();
});

test("an answer given in another window takes the row away here", async ({
  page,
}) => {
  await open(page, everythingWaits());
  await expect(railCount(page)).toHaveText(labels.ru.count(9));
  await waitingCore(page, "answer", newProposal);
  await expect(row(page, newProposal)).toHaveCount(0);
  await waitingCore(page, "answer", oldQuestion);
  await expect(row(page, oldQuestion)).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(7));
});

test("a question is answered in place, and the next row takes the focus", async ({
  page,
}) => {
  await open(page, everythingWaits());
  const asked = row(page, oldQuestion);
  await asked.getByRole("button").first().click();
  await asked.getByRole("textbox").fill("Да, печать нужна.");
  await asked.getByRole("textbox").press("Control+Enter");
  await expect(asked).toHaveCount(0);
  await expect(row(page, newQuestion).getByRole("button")).toBeFocused();
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
  const sent = await controlRequests(page);
  expect(sent.filter(({ op }) => op === "mail.send")).toEqual([
    {
      op: "mail.send",
      args: {
        project_id: storeId,
        to: { kind: "role", role_id: workerRole },
        kind: "answer",
        text: "Да, печать нужна.",
        reply_to: oldQuestion,
      },
    },
  ]);
});

test("a proposal is answered in place", async ({ page }) => {
  await open(page, everythingWaits());
  const asked = row(page, oldProposal);
  await asked.getByRole("button").first().click();
  await asked.getByRole("button", { name: "Согласен", exact: true }).click();
  await asked
    .getByRole("button", { name: "Записать ответ", exact: true })
    .click();
  await expect(asked).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
  const sent = await controlRequests(page);
  expect(sent.filter(({ op }) => op === "proposal.verdict")).toEqual([
    {
      op: "proposal.verdict",
      args: {
        project_id: storeId,
        proposal_id: oldProposal,
        round: 1,
        expected_verdict_revision: 0,
        option_id: "yes",
        words: "",
      },
    },
  ]);
});

test("a role's permission request is answered in place", async ({ page }) => {
  await open(page, everythingWaits());
  const asked = row(page, agentTerminal);
  await asked.getByRole("button").first().click();
  await asked
    .getByRole("button", { name: "Разрешить один раз", exact: true })
    .click();
  await expect(asked).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
  const sent = await controlRequests(page);
  expect(sent.filter(({ op }) => op === "dialogue.turn")).toEqual([
    {
      op: "dialogue.turn",
      args: {
        terminal_id: agentTerminal,
        expect_generation: 1,
        action: { kind: "decide", request_id: "request-1", allow: true },
      },
    },
  ]);
});

test("a request closed with Escape in its terminal leaves the list and the count", async ({
  page,
}) => {
  const setup = everythingWaits();
  const worker = setup.waiting.terminals.find(
    ({ id }) => id === workerTerminal,
  )!;
  const agent = worker.agent!;
  worker.agent = { ...agent, state: "waiting_approval" };
  await open(page, setup);
  // The worker's refused move has a row of its own, which stays.
  const asked = kind(page, "permissions").locator(
    `[data-waiting="${workerTerminal}"]`,
  );
  await expect(asked).toBeVisible();
  await expect(railCount(page)).toHaveText(labels.ru.count(10));
  // Claude Code's Interrupt makes the core publish this state.
  await publishTerminal(page, {
    ...worker,
    agent: {
      ...agent,
      state: "waiting_input",
      state_since: new Date().toISOString(),
    },
  });
  await expect(asked).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(9));
});

test("a permission request opens its own dialogue, and an answer there takes the row away", async ({
  page,
}) => {
  await open(page, besideOtherTabs());
  const asked = row(page, agentTerminal);
  await asked.getByRole("button").first().click();
  await asked
    .getByRole("button", { name: "Открыть диалог", exact: true })
    .click();
  await expect(shownTab(page)).toHaveAttribute("data-terminal", agentTerminal);
  expect(new URL(page.url()).searchParams.get("project")).toBe(singleId);
  const request = page.locator(".managed-composer .managed-approval");
  await expect(request.locator("pre")).toContainText("npm run build");
  await request
    .getByRole("button", { name: "Разрешить один раз", exact: true })
    .click();
  await expect(request).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
  await page
    .locator(".workspace > .sections")
    .getByRole("link", { name: labels.ru.overview, exact: true })
    .click();
  await expect(row(page, newProposal)).toBeVisible();
  await expect(asked).toHaveCount(0);
});

test("a project with one agent answers its proposal on its own page", async ({
  page,
}) => {
  await open(page, everythingWaits(), { url: `/?project=${singleId}` });
  const asked = row(page, singleProposal);
  await asked.getByRole("button").first().click();
  await asked.getByRole("button", { name: "Согласен", exact: true }).click();
  await asked
    .getByRole("button", { name: "Записать ответ", exact: true })
    .click();
  await expect(asked).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
});

test("a source that failed marks the count and reads again on demand", async ({
  page,
}) => {
  await open(page, sourceFails());
  // Seven of the nine: the store's proposal and the approval are missing.
  await expect(railCount(page)).toHaveText(labels.ru.countFailed(7));
  await waitingCore(page, "recover");
  for (const name of ["proposals", "approvals"]) {
    await kind(page, name)
      .getByRole("button", { name: labels.ru.retry, exact: true })
      .click();
    await expect(kind(page, name).getByRole("alert")).toHaveCount(0);
  }
  await expect(row(page, oldProposal)).toBeVisible();
  await expect(railCount(page)).toHaveText(labels.ru.count(9));
});

test("a change ready to merge opens its task, a blocked move its terminal", async ({
  page,
}) => {
  await open(page, besideOtherTabs());
  await row(page, readyTask).getByRole("button").click();
  await expect(
    page.getByRole("heading", { name: "Проверка срока карты", exact: true }),
  ).toBeVisible();
  await page
    .locator(".workspace > .sections")
    .getByRole("link", { name: labels.ru.overview, exact: true })
    .click();
  await row(page, workerTerminal).getByRole("button").click();
  await expect(shownTab(page)).toHaveAttribute("data-terminal", workerTerminal);
  const address = new URL(page.url()).searchParams;
  expect(address.get("tab")).toBe("terminals");
  expect(address.get("project")).toBe(teamId);
});

test("a refused list is said where no row is known, and not as nothing waiting", async ({
  page,
}) => {
  await open(page, nothingKnown());
  await expect(kind(page, "proposals").getByRole("alert")).toContainText(
    labels.ru.proposalsFailed,
  );
  await settled(page);
  await expect(page.locator(".waiting-page [data-waiting]")).toHaveCount(0);
  await expect(page.locator(".section-empty")).toHaveCount(0);
  await expect(page.locator(".waiting-page")).not.toContainText(
    labels.ru.nothing,
  );
  await expect(railCount(page)).toHaveText(labels.ru.countFailed(0));
});

test("an approval answered elsewhere leaves an open one below it as it was", async ({
  page,
}) => {
  const setup = approvalsWait(3);
  const [first, between, last] = setup.approvals.map(({ id }) => id);
  await open(page, setup);
  // The first and the last are of one project, the one between of another.
  await expect
    .poll(() => order(page, "approvals"))
    .toEqual([first, between, last]);
  await row(page, last!).getByRole("button").first().click();
  const deny = row(page, last!).getByRole("button", {
    name: "Отклонить",
    exact: true,
  });
  await deny.focus();
  await waitingCore(page, "answer", between);
  await expect(row(page, between!)).toHaveCount(0);
  await expect(deny).toBeVisible();
  await expect(deny).toBeFocused();
});

test("the focus of an approval that left goes to the next row, the one before, then the heading", async ({
  page,
}) => {
  const setup = approvalsWait(4);
  const [first, second, third, last] = setup.approvals.map(({ id }) => id);
  await open(page, setup);
  const button = (id: string | undefined) =>
    row(page, id!).getByRole("button").first();
  await button(second).focus();
  // A row above leaves first, so the place of the focused one moves.
  await waitingCore(page, "answer", first);
  await expect(row(page, first!)).toHaveCount(0);
  await expect(button(second)).toBeFocused();
  await waitingCore(page, "answer", second);
  await expect(button(third)).toBeFocused();
  // Answered here, the same holds.
  await button(last).click();
  await row(page, last!)
    .getByRole("button", { name: "Отклонить", exact: true })
    .click();
  await expect(row(page, last!)).toHaveCount(0);
  await expect(button(third)).toBeFocused();
  await waitingCore(page, "answer", third);
  await expect(page.locator("#section-title")).toBeFocused();
});

test("the approvals of all projects fold as one list", async ({ page }) => {
  await open(page, approvalsWait(10));
  const list = kind(page, "approvals");
  await expect(list.getByRole("heading")).toContainText("10");
  await expect(list.locator(".approval-row")).toHaveCount(5);
  await list.getByRole("button", { name: "Показать все (10)" }).click();
  await expect(list.locator(".approval-row")).toHaveCount(10);
});

// ADE-453: two groups that answer different things say so in their names, a
// request names what it will do, and an area reads in the interface's language.
const polish = {
  ru: {
    groups: ["Агенты ждут вас", "Разрешения: действия в adehq"],
    more: "Ещё в запросе: ",
    whole: "Показать запрос целиком",
    less: "Свернуть запрос",
    permission: (tool: string) => `Разрешить ${tool}?`,
    question: "Агент задаёт вопрос",
    empty: "пустой текст",
    spaces: "только пробелы и переносы строк",
    allow: "Разрешить один раз",
    openDialogue: "Открыть диалог",
    areas: ["Продукт", "Дизайн", "Billing rules"],
    refusals: {
      cut: "Запрос слишком большой и показан не полностью, поэтому разрешить его здесь нельзя.",
      large: "Запрос слишком большой, поэтому разрешить его здесь нельзя.",
      question:
        "На вопрос агента здесь ответить нельзя: отклоните запрос и напишите ответ сообщением в диалоге, агент получит его после текущего хода.",
    },
  },
  en: {
    groups: ["Agents waiting for you", "Permissions: actions in adehq"],
    more: "Also in the request: ",
    whole: "Show the whole request",
    less: "Hide the whole request",
    permission: (tool: string) => `Allow ${tool}?`,
    question: "The agent asks a question",
    empty: "empty text",
    spaces: "only spaces and line breaks",
    allow: "Allow once",
    openDialogue: "Open dialogue",
    areas: ["Product", "Design", "Billing rules"],
    refusals: {
      cut: "The request is too large and is not shown in full, so it cannot be allowed here.",
      large: "The request is too large, so it cannot be allowed here.",
      question:
        "The agent’s question cannot be answered here: deny the request and write your answer as a message in the dialogue; the agent gets it after its current turn.",
    },
  },
};

const longCommand = [
  "set -euo pipefail",
  ...Array.from(
    { length: 24 },
    (_, index) =>
      `npm run build -- --mode production --filter "packages/part-${String(index + 1)}" && cp -r dist/part-${String(index + 1)} /srv/releases/`,
  ),
  "echo 'the last line of the command'",
].join("\n");

const longDescription = Array.from(
  { length: 14 },
  (_, index) => `Part ${String(index + 1)} goes to the folder of releases.`,
).join("\n");

const replaced = "const limit = 10;\nconst label = 'Card';";
const replacement =
  "const limit = 20;\nconst label = 'Card number';\nconst hint = 'On the front';";

const question = [
  {
    header: "Provider",
    multiSelect: false,
    options: [
      { description: "Cards only", label: "Northbank" },
      { description: "Cards and transfers", label: "Paylane" },
    ],
    question: "Which payment provider should the form use?",
  },
];

/** Under the limit in characters and over it in bytes. */
const longNote = "Заметка о сверке платежей. ".repeat(400).trim();

type Asked = {
  tool: string;
  input: string;
  /** The text of the main field; null where the tool has none. */
  main: string | null;
  /** The other fields as they are read; null where the input stays as it came. */
  fields: readonly (readonly [name: string, value: string])[] | null;
  refusal?: "cut" | "large" | "question";
};

/** What an agent asks, its names in the core's order, and what is shown of it. */
const requests = {
  "long-command": {
    tool: "Bash",
    input: JSON.stringify({
      command: longCommand,
      dangerouslyDisableSandbox: false,
      description: longDescription,
    }),
    main: longCommand,
    fields: [
      ["dangerouslyDisableSandbox", "false"],
      ["description", longDescription],
    ],
  },
  "other-tool": {
    tool: "Edit",
    input: JSON.stringify({
      file_path: "/projects/site/src/pages/checkout/payment-form.tsx",
      new_string: replacement,
      old_string: replaced,
      replace_all: false,
    }),
    main: "/projects/site/src/pages/checkout/payment-form.tsx",
    fields: [
      ["old_string", replaced],
      ["new_string", replacement],
      ["replace_all", "false"],
    ],
  },
  deletion: {
    tool: "Edit",
    input: JSON.stringify({
      file_path: "/projects/site/src/pages/checkout/payment-form.tsx",
      new_string: "",
      old_string: replaced,
      replace_all: false,
    }),
    main: "/projects/site/src/pages/checkout/payment-form.tsx",
    fields: [
      ["old_string", replaced],
      ["new_string", ""],
      ["replace_all", "false"],
    ],
  },
  "blank-lines": {
    tool: "Edit",
    input: JSON.stringify({
      file_path: "notes.md",
      new_string: "\n",
      old_string: " \n\n",
      replace_all: true,
    }),
    main: "notes.md",
    fields: [
      ["old_string", " \n\n"],
      ["new_string", "\n"],
      ["replace_all", "true"],
    ],
  },
  "not-json": {
    tool: "Bash",
    input: "npm run build -- --mode production",
    main: null,
    fields: null,
  },
  "cut-input": {
    tool: "Write",
    input: JSON.stringify({
      content: "A long note. ".repeat(80),
      file_path: "notes.md",
    }).slice(0, 700),
    main: null,
    fields: null,
    refusal: "cut",
  },
  "large-input": {
    tool: "Write",
    input: JSON.stringify({ content: longNote, file_path: "notes.md" }),
    main: "notes.md",
    fields: [["content", longNote]],
    refusal: "large",
  },
  question: {
    tool: "AskUserQuestion",
    input: JSON.stringify({ questions: question }),
    main: null,
    fields: [["questions", JSON.stringify(question, null, 2)]],
    refusal: "question",
  },
} satisfies Record<string, Asked>;

const asks = (name: keyof typeof requests) => {
  const setup = everythingWaits();
  const { tool, input } = requests[name];
  setup.waiting.permissions[agentTerminal] = {
    request_id: "request-1",
    tool,
    input,
    can_allow: !("refusal" in requests[name]),
  };
  return setup;
};

for (const width of [390, 1440]) {
  for (const language of languages) {
    const text = polish[language];
    const at = `${language}-${String(width)}`;
    const frame = async (
      page: Page,
      info: { outputPath(name: string): string },
      name: string,
      target: Page | Locator = page,
    ) => {
      await page.evaluate(() => document.fonts.ready);
      await noSideScroll(page, width);
      await shot(target, {
        path: info.outputPath(`ade-453-${name}-${at}.png`),
        animations: "disabled",
        ...("goto" in target ? { fullPage: true } : {}),
      });
    };

    test(`the two groups of requests have names of their own, ${at}`, async ({
      page,
    }, info) => {
      await open(page, everythingWaits(), { width, language });
      await settled(page);
      for (const [index, name] of ["permissions", "approvals"].entries())
        await expect(kind(page, name).locator("h3 > span").first()).toHaveText(
          text.groups[index]!,
        );
      expect(await damaged(page)).toEqual([]);
      await frame(page, info, "6-groups");
    });

    test(`an area reads in the language of the interface, ${at}`, async ({
      page,
    }, info) => {
      const setup = everythingWaits();
      const areas = new Map([
        [oldProposal, "product"],
        [singleProposal, "design"],
        [newProposal, "billing-rules"],
      ]);
      for (const item of setup.waiting.proposals)
        item.area = areas.get(item.id)!;
      await open(page, setup, { width, language });
      for (const [index, id] of [...areas.keys()].entries()) {
        const asked = row(page, id);
        await asked.getByRole("button").first().click();
        await expect(
          asked.locator(".owner-page-card > header .owner-pages-meta"),
        ).toContainText(text.areas[index]!);
      }
      await settled(page);
      await frame(page, info, "9-areas");
    });

    for (const name of Object.keys(requests) as (keyof typeof requests)[]) {
      const { tool, input, main, fields, refusal }: Asked = requests[name];
      const texts = fields?.map(([, value]) => value) ?? [];
      // A text with nothing to see is named in words, outside a `pre`.
      const values = texts.filter((value) => value.trim());
      const blank = texts
        .filter((value) => !value.trim())
        .map((value) => (value ? text.spaces : text.empty));
      const folded = main !== null && texts.length > 0;
      /** Every text of the request stands whole, its line breaks included. */
      const whole = async (request: Locator, texts: readonly string[]) => {
        const shown = request.locator("pre");
        await expect(shown).toHaveCount(texts.length);
        expect(await shown.allTextContents()).toEqual(texts);
        const damaged = await shown.evaluateAll((elements) =>
          elements
            .filter((element) => {
              const words = document.createRange();
              words.selectNodeContents(element);
              const lines = new Set(
                [...words.getClientRects()].map((rect) => Math.round(rect.top)),
              );
              return (
                element.scrollHeight > element.clientHeight + 1 ||
                lines.size < element.textContent.split("\n").length
              );
            })
            .map((element) => element.textContent),
        );
        expect(damaged).toEqual([]);
      };
      /** The request before a press, in the list and in the dialogue alike. */
      const says = async (request: Locator) => {
        await expect(request.locator("pre").first()).toBeVisible();
        await expect(request.locator(":scope > p").first()).toHaveText(
          refusal === "question" ? text.question : text.permission(tool),
        );
        await whole(
          request,
          main !== null ? [main] : fields !== null ? values : [input],
        );
        await expect(
          request.getByRole("button", { name: text.whole }),
        ).toHaveCount(folded ? 1 : 0);
        if (folded)
          await expect(request).toContainText(
            `${text.more}${fields!.map(([name]) => name).join(", ")}`,
          );
        await expect(request.locator(".managed-approval-refusal")).toHaveText(
          refusal ? [text.refusals[refusal]] : [],
        );
        await expect(
          request.getByRole("button", { name: text.allow }),
        ).toHaveCount(refusal ? 0 : 1);
        for (const off of await offCentre(
          request.locator(".managed-actions").getByRole("button"),
        ))
          expect(off).toBeLessThan(2);
      };
      /** Opens the other fields and reads them to the last character. */
      const opens = async (request: Locator) => {
        await request.getByRole("button", { name: text.whole }).click();
        await whole(request, [main!, ...values]);
        await expect(request.locator("dt")).toHaveText(
          fields!.map(([name]) => name),
        );
        await expect(request.locator(".managed-approval-blank")).toHaveText(
          blank,
        );
        // The page alone scrolls: with the answers in the middle of the
        // window, the line over them is on the screen.
        await request
          .locator(".managed-actions")
          .evaluate((element) =>
            element.scrollIntoView({ block: "center", behavior: "instant" }),
          );
        expect(
          await request
            .locator("pre")
            .last()
            .evaluate((element) => {
              const words = document.createRange();
              words.selectNodeContents(element);
              const end = [...words.getClientRects()].at(-1)!;
              const hit = document.elementFromPoint(
                end.right - 2,
                (end.top + end.bottom) / 2,
              );
              return hit === element;
            }),
          "the end of the request is on the screen",
        ).toBe(true);
      };
      const closes = async (request: Locator) => {
        await request.getByRole("button", { name: text.less }).click();
        await expect(request.locator("pre")).toHaveCount(1);
      };

      test(`a request shows what it will do, ${name}, ${at}`, async ({
        page,
      }, info) => {
        await open(page, asks(name), { width, language });
        const asked = row(page, agentTerminal);
        await asked.getByRole("button").first().click();
        const request = asked.locator(".managed-approval");
        await says(request);
        await settled(page);
        if (name !== "large-input") await frame(page, info, `7-${name}`);
        if (name === "other-tool")
          await frame(
            page,
            info,
            "8-permission",
            request.locator(".managed-actions"),
          );
        if (folded) {
          await opens(request);
          if (!refusal) await frame(page, info, `7-${name}-whole`);
          await closes(request);
        }

        await asked
          .getByRole("button", { name: text.openDialogue, exact: true })
          .click();
        const composer = page.locator(".managed-composer .managed-approval");
        await says(composer);
        if (!refusal) await frame(page, info, `7-${name}-dialogue`);
        if (folded) {
          await opens(composer);
          await noSideScroll(page, width);
          await closes(composer);
        }
      });
    }
  }
}

// ADE-479: a row that opens a project is one step of the history, and Back
// finds the list where it was left.

/** A row of every kind that leads elsewhere, in a list longer than the window. */
const leadsElsewhere = () => {
  const setup = besideOtherTabs();
  setup.approvals = approvalsWait(6).approvals;
  setup.waiting.tasks.push(...ciWaits().waiting.tasks);
  // A question about a task has a button that opens it.
  setup.waiting.questions.find(({ id }) => id === newQuestion)!.task_id =
    readyTask;
  // The worker asks in its raw terminal too, so its tab is in two lists.
  const worker = setup.waiting.terminals.find(
    ({ id }) => id === workerTerminal,
  )!;
  worker.agent = { ...worker.agent!, state: "waiting_approval" };
  return setup;
};

/** Each row, the button inside it that leads elsewhere, and where to. */
const leads = [
  ["a question's task", "questions", newQuestion, "Открыть задачу PAY-7"],
  ["a dialogue's request", "permissions", agentTerminal, "Открыть диалог"],
  ["a terminal's request", "permissions", workerTerminal, null],
  ["a blocked move", "moves", workerTerminal, null],
  ["a change to merge", "merges", readyTask, null],
  ["a check that stands", "ci", stalledTask, null],
] as const;

const historyLength = (page: Page) => page.evaluate(() => history.length);
/** How far the list is scrolled: in the shell, or in a phone's document. */
const listScroll = (page: Page) =>
  page.evaluate(() =>
    Math.max(
      document.getElementById("main")?.scrollTop ?? 0,
      document.scrollingElement?.scrollTop ?? 0,
    ),
  );
const topOf = async (item: Locator) => (await item.boundingBox())?.y ?? NaN;

for (const width of [390, 1440]) {
  for (const [name, list, id, inside] of leads) {
    test(`one Back returns from ${name} to its place in the list, ${String(width)}`, async ({
      page,
    }) => {
      await open(page, leadsElsewhere(), { width });
      await settled(page);
      const item = kind(page, list).locator(`[data-waiting="${id}"]`);
      const header = item.getByRole("button").first();
      const pressed = inside
        ? item.getByRole("button", { name: inside, exact: true })
        : header;
      if (inside) await header.click();
      if (id === agentTerminal)
        await expect(item.locator(".managed-approval pre")).toBeVisible();
      await pressed.evaluate((element) =>
        element.scrollIntoView({ block: "center" }),
      );
      // The kinds under the approvals are below the first screen.
      if (["moves", "merges", "ci"].includes(list))
        expect(await listScroll(page)).toBeGreaterThan(0);
      const top = await topOf(item);
      const before = { url: page.url(), length: await historyLength(page) };

      await pressed.click();
      await expect(page.locator(".project-page")).toBeVisible();
      const address = new URL(page.url()).searchParams;
      const project = id === agentTerminal ? singleId : teamId;
      expect(address.get("project")).toBe(project);
      expect(address.has("section")).toBe(false);
      expect(address.get("tab")).toBe(
        ["permissions", "moves"].includes(list) ? "terminals" : "tasks",
      );
      expect(await historyLength(page)).toBe(before.length + 1);
      const opened = page.url();

      const returned = async () => {
        await page.goBack();
        await expect(header).toBeFocused();
        expect(page.url()).toBe(before.url);
        expect(await historyLength(page)).toBe(before.length + 1);
        await expect
          .poll(async () => Math.abs((await topOf(item)) - top))
          .toBeLessThan(2);
      };
      await returned();
      await page.goForward();
      await expect(page.locator(".project-page")).toBeVisible();
      expect(page.url()).toBe(opened);
      expect(await historyLength(page)).toBe(before.length + 1);
      await returned();
    });
  }
}

/** The key as the page sees it; the browser's own step is `goForward`. */
const altArrow = (page: Page) =>
  page.evaluate(() => {
    for (const key of ["Alt", "ArrowRight"])
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key, altKey: true, bubbles: true }),
      );
  });

for (const width of [390, 1440])
  test(`the keyboard's Back and Forward keep the place, a scroll lets it go, ${String(width)}`, async ({
    page,
  }) => {
    await open(page, leadsElsewhere(), { width });
    await settled(page);
    const item = row(page, readyTask);
    const pressed = item.getByRole("button");
    await pressed.evaluate((element) =>
      element.scrollIntoView({ block: "center" }),
    );
    const top = await topOf(item);
    await pressed.click();
    await expect(page.locator(".project-page")).toBeVisible();
    await page.goBack();
    await expect(pressed).toBeFocused();
    await altArrow(page);
    await page.goForward();
    await expect(page.locator(".project-page")).toBeVisible();
    await page.goBack();
    await expect(pressed).toBeFocused();
    await expect
      .poll(async () => Math.abs((await topOf(item)) - top))
      .toBeLessThan(2);

    await page.evaluate(() => window.dispatchEvent(new WheelEvent("wheel")));
    await page.goForward();
    await expect(page.locator(".project-page")).toBeVisible();
    await page.goBack();
    await expect(page.locator("#section-title")).toBeFocused();
  });

test("the place in the list is let go once the owner scrolls", async ({
  page,
}) => {
  await open(page, leadsElsewhere(), { width: 390 });
  await settled(page);
  const item = row(page, readyTask);
  await item.getByRole("button").click();
  await expect(page.locator(".project-page")).toBeVisible();
  await page.goBack();
  await expect(item.getByRole("button")).toBeFocused();
  await page.evaluate(() => {
    window.dispatchEvent(new WheelEvent("wheel"));
    document.scrollingElement!.scrollTop = 0;
  });
  // The list changes, and stays where the owner put it.
  await waitingCore(page, "answer", oldQuestion);
  await expect(row(page, oldQuestion)).toHaveCount(0);
  expect(await listScroll(page)).toBe(0);
});

test("«Все проекты» leads from a row's project to the projects, and Back from there to the list", async ({
  page,
}) => {
  await open(page, everythingWaits(), { width: 390 });
  const length = await historyLength(page);
  await row(page, readyTask).getByRole("button").click();
  await page.getByRole("button", { name: "Все проекты", exact: true }).click();
  await expect(page.locator(".rail")).toBeVisible();
  expect(new URL(page.url()).searchParams.has("project")).toBe(false);
  expect(await historyLength(page)).toBe(length + 1);
  await page.goBack();
  await expect(row(page, readyTask)).toBeVisible();
});

test("another project chosen beside a row's project keeps Back to the list", async ({
  page,
}) => {
  await open(page, everythingWaits());
  const length = await historyLength(page);
  await row(page, readyTask).getByRole("button").click();
  await page.locator(`.rail [data-project-id="${singleId}"]`).click();
  await expect(page).toHaveURL(new RegExp(`[?&]project=${singleId}(?:&|$)`));
  expect(await historyLength(page)).toBe(length + 1);
  await page.goBack();
  await expect(row(page, readyTask)).toBeVisible();
});

test("a project opened by its address stays after a reload and leads to the projects", async ({
  page,
}) => {
  const url = `/?project=${teamId}&tab=tasks`;
  await open(page, everythingWaits(), { width: 390, url });
  const length = await historyLength(page);
  await page.reload();
  await expect(page.locator(".project-page")).toBeVisible();
  expect(new URL(page.url()).searchParams.get("tab")).toBe("tasks");
  await page.getByRole("button", { name: "Все проекты", exact: true }).click();
  await expect(page.locator(".rail")).toBeVisible();
  expect(await historyLength(page)).toBe(length);
});

// ADE-1193: on a narrow window a control of the global «Обзор» that says
// «Открыть терминал» shows the terminal. A desktop notification, the palette
// and the global roster keep the view the agent's tab has.

const viewButton = (page: Page, name: "Терминал" | "Диалог") =>
  page
    .locator(".project-panel-terminals .role-views")
    .getByRole("button", { name, exact: true });

/** The tab shows this view of its agent, and not the other one. */
async function shows(page: Page, view: "Терминал" | "Диалог") {
  const terminal = page.locator(".role-view-terminal");
  const dialogue = page.locator(".role-view-dialogue");
  const [shown, hidden] =
    view === "Терминал" ? [terminal, dialogue] : [dialogue, terminal];
  await expect(shown).toBeVisible();
  await expect(hidden).toBeHidden();
  await expect(viewButton(page, view)).toHaveAttribute("aria-pressed", "true");
}

/** To the terminal and back, so «Диалог» is a choice and not only a default. */
async function chooseDialogue(page: Page) {
  await viewButton(page, "Терминал").click();
  await shows(page, "Терминал");
  await viewButton(page, "Диалог").click();
  await shows(page, "Диалог");
}

const tabUrl = (projectId: string, terminalId: string) =>
  `/?project=${projectId}&tab=terminals&terminal=${terminalId}`;

async function openOverview(page: Page) {
  await page.locator(".topbar-menu").click();
  await page
    .locator("dialog.drawer[open]")
    .getByRole("link", { name: labels.ru.overview, exact: true })
    .click();
  await expect(page.locator(".waiting-page")).toBeVisible();
  await expect(page.locator(".project-page")).toBeHidden();
}

/** The agent wrote in the dialogue, and its process is gone. */
const stoppedManaged = (tab: Common_Terminal): Common_Terminal => ({
  ...tab,
  state: "lost",
  agent: {
    ...tab.agent!,
    state: "ended",
    notes: ["managed_dialogue"],
    session: {
      ...tab.agent!.session,
      resumable: true,
      verification: "verified",
    },
  },
});

/** The single project's agent is stopped, and its move found no account. */
function stoppedSingleWaits() {
  const setup = besideOtherTabs();
  const block = setup.waiting.terminals.find(
    ({ id }) => id === workerTerminal,
  )!.account_move_blocked!;
  setup.waiting.terminals = setup.waiting.terminals.map((tab) =>
    tab.id === agentTerminal
      ? {
          ...stoppedManaged(tab),
          account_move_blocked: {
            ...block,
            block_id: "01a254bc-f780-7008-8008-000000001193",
            terminal_id: agentTerminal,
            role_id: agentRole,
          },
        }
      : tab,
  );
  setup.waiting.permissions = {};
  return {
    ...setup,
    roles: roles.map((role) =>
      role.id === agentRole ? { ...role, state: "ended" as const } : role,
    ),
  };
}

for (const { name, setup, projectId, terminalId } of [
  {
    name: "a team role",
    setup: besideOtherTabs,
    projectId: teamId,
    terminalId: workerTerminal,
  },
  {
    name: "a stopped single agent",
    setup: stoppedSingleWaits,
    projectId: singleId,
    terminalId: agentTerminal,
  },
])
  test(
    `ADE-1193 «Открыть терминал» of the global overview shows the terminal of ${name} after «Диалог», 390`,
    { tag: "@chromium" },
    async ({ page }) => {
      await open(page, setup(), {
        width: 390,
        url: tabUrl(projectId, terminalId),
      });
      await chooseDialogue(page);
      await openOverview(page);
      const opener = kind(page, "moves")
        .locator(`[data-waiting="${terminalId}"]`)
        .getByRole("button");
      await expect(opener).toContainText("Открыть терминал");

      await opener.click();

      await expect(shownTab(page)).toHaveAttribute("data-terminal", terminalId);
      await shows(page, "Терминал");
    },
  );

/**
 * The worker's tab with «Диалог» chosen, and then another tab of its project,
 * so what opens the worker's tab next is seen to have run.
 */
async function leaveChosenDialogue(page: Page) {
  await chooseDialogue(page);
  await page
    .locator(
      `.terminal-tab[data-terminal]:not([data-terminal="${workerTerminal}"])`,
    )
    .click();
  await expect(shownTab(page)).not.toHaveAttribute(
    "data-terminal",
    workerTerminal,
  );
}

test(
  "ADE-1193 control: a desktop notification keeps the chosen «Диалог», 390",
  { tag: "@chromium" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await addControlCore(page, {
      available: true,
      sessions: [],
      consents: [],
      ...besideOtherTabs(),
    });
    // The window's notice channel, as in notice-press.spec.ts.
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "ru");
      const bridge = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            transformCallback(callback: (message: unknown) => void): number;
            invoke(command: string, args: unknown): Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const callbacks = new Map<number, (message: unknown) => void>();
      const { transformCallback, invoke } = bridge;
      bridge.transformCallback = (callback) => {
        const id = transformCallback(callback);
        callbacks.set(id, callback);
        return id;
      };
      bridge.invoke = (command, args) => {
        if (command === "editor_options") return Promise.resolve([]);
        if (command !== "window_watch_opens") return invoke(command, args);
        const { channel } = args as { channel: { id: number } };
        Object.assign(window, {
          ADE_PRESS: (message: string) =>
            callbacks.get(channel.id)?.({ index: 0, message }),
        });
        return Promise.resolve(null);
      };
    });
    await page.goto(tabUrl(teamId, workerTerminal));
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    await page.waitForFunction(() => "ADE_PRESS" in window);
    await leaveChosenDialogue(page);

    await page.evaluate(
      (address) =>
        (window as unknown as { ADE_PRESS(address: string): void }).ADE_PRESS(
          address,
        ),
      `?project=${teamId}&terminal=${workerTerminal}`,
    );

    await expect(shownTab(page)).toHaveAttribute(
      "data-terminal",
      workerTerminal,
    );
    await shows(page, "Диалог");
  },
);

test(
  "ADE-1193 control: a palette command keeps the chosen «Диалог», 390",
  { tag: "@chromium" },
  async ({ page }) => {
    await open(page, besideOtherTabs(), {
      width: 390,
      url: tabUrl(teamId, workerTerminal),
    });
    await leaveChosenDialogue(page);

    // «Восстановление» opens the role's tab and its settings, no view of it.
    await page.keyboard.press("Control+K");
    const palette = page.locator("dialog.command-palette[open]");
    await palette.getByRole("combobox").fill("Восстановление");
    const command = palette.getByRole("option", {
      name: "Восстановление",
      exact: true,
    });
    await command.click();
    await command.filter({ hasText: "Разработчик 2" }).first().click();

    await expect(page.locator(".role-recovery-form")).toBeVisible();
    await expect(shownTab(page)).toHaveAttribute(
      "data-terminal",
      workerTerminal,
    );
    await shows(page, "Диалог");
  },
);

// «Агенты» of the rail takes the project's page away, and the choice with it,
// so this one is about an agent whose view is the dialogue by itself.
test(
  "ADE-1193 control: the global roster leaves a stopped agent in its «Диалог», 390",
  { tag: "@chromium" },
  async ({ page }) => {
    const { waiting, roles: ended } = stoppedSingleWaits();
    await page.setViewportSize({ width: 390, height: 844 });
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      roles: ended.filter(({ id }) => id === agentRole),
      terminals: waiting.terminals
        .filter(({ id }) => id === agentTerminal)
        .map(({ account_move_blocked: _block, ...tab }) => tab),
      launches: [{ chooseFullAccountAt: ahead(60) }],
    });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await page.goto("/?section=agents");
    await page
      .locator(".global-roster-relaunch")
      .getByRole("button", { name: "Продолжить", exact: true })
      .click();

    // The refusal's button opens the project's tab and its account list.
    await page
      .locator(".global-roster-refusal")
      .getByRole("button", { name: "Выбрать аккаунт и запустить", exact: true })
      .click();

    await expect(
      page.getByRole("form", { name: "Заменить агента" }),
    ).toBeVisible();
    await expect(shownTab(page)).toHaveAttribute(
      "data-terminal",
      agentTerminal,
    );
    await shows(page, "Диалог");
  },
);
