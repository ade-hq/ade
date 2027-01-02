// ADE-622: a project's card in the list of projects shows what its agent does
// whole, in every state and in both languages, and the branch gives way to it.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type {
  Common_AccountMoveSkip,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import { expectColumns } from "./support/columns";
import {
  addControlCore,
  ago,
  ahead,
  mainAccount,
  nightAccount,
  project,
  terminals,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { drawnCards } from "./support/project-cards";
import { nothingWaits } from "./support/waiting-core";

const catalogs = { ru, en };
type Language = keyof typeof catalogs;
type Theme = "dark" | "light";
type Agent = NonNullable<Common_Terminal["agent"]>;
type Reason = NonNullable<Common_Terminal["waits"]>["reason"];

const id = (kind: number, n: number) =>
  `01a254bc-f780-70${String(kind)}-80${String(kind)}-5eed0622${String(n).padStart(4, "0")}`;

type State = {
  /** The words on the card, with the client's name where they show it. */
  words: string;
  /** The project's one tab; without it no agent runs there. */
  tab?: Partial<Common_Terminal>;
  /** A project with one agent and no team. */
  single?: true;
};

/** Every state the card has words for, the longest words first. */
function states(language: Language): State[] {
  const { shell, team, accounts } = catalogs[language];
  const { card } = shell;
  const agent = terminals[0]!.agent!;
  const waits = (reason: Reason): Partial<Common_Terminal> => ({
    waits: { id: `${reason}:1`, reason, since: ago(9) },
  });
  /** The move that the account or the model of `skip` holds back. */
  const blocked = (
    skip: Omit<Common_AccountMoveSkip, "account_id">,
  ): Partial<Common_Terminal> => ({
    ...waits("move_blocked"),
    account_move_blocked: {
      block_id: id(15, 0),
      terminal_id: id(12, 0),
      role_id: agent.role_id,
      client: "claude_code",
      from_account_id: mainAccount,
      evidence: {
        signal: "claude_stop_failure_rate_limit",
        detail: "Limit reached",
        reading: null,
      },
      skipped: [{ account_id: nightAccount, ...skip }],
      created_at: ago(9),
    },
  });
  const waitTabs = {
    account_held: blocked({ reason: "account_held", until: ahead(60) }),
    model_overloaded: blocked({ reason: "model_overloaded", until: ahead(60) }),
    hold_ended: blocked({ reason: "account_held" }),
    payer_changed: {
      waits: {
        ...waits("payer_changed").waits!,
        paid_elsewhere: { kind: "key" },
      },
    },
    payer_unanswered: waits("payer_changed"),
  } satisfies Record<string, Partial<Common_Terminal>>;
  const byHand: Partial<Common_Terminal> = {
    agent: undefined,
    hand_session: { client: "antigravity" },
  };
  const client = accounts.clients.antigravity;
  const all: State[] = [
    ...(Object.keys(card.agentState) as Agent["state"][]).map((state) => ({
      words: card.agentState[state],
      tab: {
        ...(state === "ended" ? { state: "exited" as const } : {}),
        agent: { ...agent, state },
      },
    })),
    ...(Object.keys(card.waits) as (keyof typeof card.waits)[]).map(
      (reason) => ({
        words: card.waits[reason],
        tab:
          reason in waitTabs
            ? waitTabs[reason as keyof typeof waitTabs]
            : waits(reason as Reason),
      }),
    ),
    {
      words: card.firstMessage,
      tab: {
        agent: {
          ...agent,
          client: "codex",
          state: "unknown",
          notes: [],
          session: { ...agent.session, verification: "pending" },
        },
      },
    },
    { words: card.noAgent },
    { words: `${client} ${team.global.outsideRole}`, tab: byHand },
    {
      words: `${client} ${team.global.handStarted.toLocaleLowerCase(language)}`,
      tab: byHand,
      single: true,
    },
  ];
  return all.sort((a, b) => b.words.length - a.words.length);
}

const longBranch = "release/2026-12-refunds-and-partial-payments";

/** The list of projects, one of them in each state; returns their words. */
async function open(
  page: Page,
  language: Language,
  theme: Theme,
  size: { width: number; height: number },
  branch: string,
) {
  await page.setViewportSize(size);
  await page.addInitScript(
    ([language, theme]) => {
      localStorage.setItem("ade.ui.language.v1", language);
      localStorage.setItem("ade.ui.theme.v1", theme);
    },
    [language, theme] as const,
  );
  const all = states(language);
  const setup = nothingWaits();
  setup.waiting.projects = all.map(({ single }, n): Common_Project => ({
    ...project(
      id(11, n),
      `card-${String(n + 1)}`,
      `${language === "ru" ? "Проект" : "Project"} ${String(n + 1).padStart(2, "0")}`,
      single ? "single" : "team",
    ),
    default_branch: branch,
  }));
  setup.waiting.terminals = all.flatMap(({ tab }, n) =>
    tab
      ? [
          {
            ...terminals[0]!,
            id: id(12, n),
            project_id: id(11, n),
            ...tab,
          },
        ]
      : [],
  );
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    roles: [],
    ...setup,
  });
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await expect
    .poll(async () => (await cards(page)).map(({ words }) => words))
    .toEqual(all.map(({ words }) => words));
  return all.map(({ words }) => words);
}

const cards = (page: Page) =>
  drawnCards(page.locator("#projects .project-item"));

async function frame(page: Page, info: TestInfo, name: string) {
  await expectColumns(page);
  await shot(page, {
    path: info.outputPath(`ade-622-${name}.png`),
    animations: "disabled",
  });
}

const views: [number, Theme][] = [
  [390, "dark"],
  [390, "light"],
  [768, "dark"],
  [1024, "dark"],
  [1200, "dark"],
  [1440, "dark"],
  [1440, "light"],
];

for (const language of ["ru", "en"] as const) {
  for (const [width, theme] of views) {
    const at = `${language}-${String(width)}-${theme}`;

    test(`a project's card shows every state whole, ${at}`, async ({
      page,
    }, info) => {
      const { running } = catalogs[language].shell.card.agentState;
      // Beside the project the branch has a line of its own (ADE-206).
      const ownLine = width >= 768 && width < 1440;
      const height = width === 390 ? 844 : 900;
      for (const branch of ["main", longBranch]) {
        await open(page, language, theme, { width, height: 4200 }, branch);
        const all = await cards(page);
        expect(all.filter(({ cut }) => cut.length)).toEqual([]);
        expect(all.filter((card) => card.branch.shown === "in part")).toEqual(
          [],
        );
        if (ownLine)
          expect(all.filter((card) => !card.branch.shown)).toEqual([]);
        // A short branch is whole or gives way, never a letter of it.
        if (branch === "main")
          expect(all.filter((card) => !card.branch.whole)).toEqual([]);
        const works = all.find(({ words }) => words === running)!;
        expect(works.branch).toEqual({
          shown: true,
          whole: branch === "main",
        });
        const name = branch === "main" ? "cards" : "long-branch";
        await frame(page, info, `every-state-${name}-${at}`);
        await page.setViewportSize({ width, height });
        await frame(page, info, `${name}-${at}`);
      }
    });
  }
}
