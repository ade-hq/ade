// Probe only, no expectation about the change: frames of the cards.
// ADE-622: a project's card in the list of projects shows what its agent does
// whole, in every state and in both languages, and the branch gives way to it.
// As in roster-states.spec.ts the words are measured letter by letter, here
// against every box that clips them: a box that cuts its last letter still has
// its text.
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
  };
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

/** Each card's state and branch, as they are drawn. */
function cards(page: Page) {
  return page.locator("#projects .project-item").evaluateAll((items) =>
    items.map((item) => {
      const line = item.querySelector<HTMLElement>(".project-item-line")!;
      const state = line.querySelector<HTMLElement>(".project-item-state")!;
      const branch = line.querySelector<HTMLElement>(".project-item-branch")!;
      const clips: DOMRect[] = [];
      for (
        let box: HTMLElement | null = state;
        box && item.contains(box);
        box = box.parentElement
      )
        if (getComputedStyle(box).overflowX !== "visible")
          clips.push(box.getBoundingClientRect());
      let words = "";
      /** What leaves a box that clips it, and what is broken inside a word. */
      const cut: string[] = [];
      let left = Infinity;
      let right = -Infinity;
      const walker = document.createTreeWalker(state, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const node = walker.currentNode;
        // The client shows as its mark, and its name is only read.
        if (node.parentElement?.closest(".visually-hidden")) continue;
        words += node.textContent ?? "";
        for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
          const range = new Range();
          range.setStart(node, word.index);
          range.setEnd(node, word.index + word[0].length);
          const parts = [...range.getClientRects()];
          if (parts.length !== 1) cut.push(`broken: ${word[0]}`);
          for (const part of parts) {
            left = Math.min(left, part.left);
            right = Math.max(right, part.right);
            for (const clip of clips)
              if (
                part.left < clip.left - 0.5 ||
                part.right > clip.right + 0.5 ||
                part.top < clip.top - 0.5 ||
                part.bottom > clip.bottom + 0.5
              )
                cut.push(
                  `${word[0]}: ${part.right.toFixed(1)} of ${clip.right.toFixed(1)}`,
                );
          }
        }
      }
      const lineBox = line.getBoundingClientRect();
      const branchBox = branch.getBoundingClientRect();
      const inLine = (box: DOMRect) =>
        box.top >= lineBox.top - 0.5 && box.bottom <= lineBox.bottom + 0.5;
      return {
        words: words.trim(),
        cut,
        lines: Math.round(
          lineBox.height / parseFloat(getComputedStyle(line).lineHeight),
        ),
        /** Whether the state is longer than the whole line, mark and all. */
        tooLong:
          right -
            left +
            (state.getBoundingClientRect().left -
              state.parentElement!.getBoundingClientRect().left) >
          lineBox.width,
        branch: {
          /** `false`: it left the line. Nothing between the two is right. */
          shown: inLine(branchBox)
            ? true
            : branchBox.top >= lineBox.bottom - 0.5
              ? false
              : "in part",
          whole: branch.scrollWidth <= branch.clientWidth,
        },
      };
    }),
  );
}

async function frame(page: Page, info: TestInfo, name: string) {
  await expectColumns(page);
  await shot(page, {
    path: info.outputPath(`ade-622-${name}.png`),
    animations: "disabled",
  });
}

for (const [language, width, theme] of [
  ["ru", 390, "dark"],
  ["ru", 768, "dark"],
  ["ru", 1024, "dark"],
  ["ru", 1200, "dark"],
  ["ru", 1440, "dark"],
  ["en", 390, "dark"],
  ["en", 1440, "dark"],
  ["ru", 390, "light"],
  ["ru", 1440, "light"],
] as const)
  test(`frames of the cards, ${language}-${String(width)}-${theme}`, async ({
    page,
  }, info) => {
    const size = { width, height: width === 390 ? 844 : 900 };
    const at = `${language}-${String(width)}-${theme}`;
    for (const [name, branch] of [
      ["main", "main"],
      ["long", longBranch],
    ] as const) {
      await open(page, language, theme, size, branch);
      await frame(page, info, `probe-${name}-longest-states-${at}`);
      await page
        .locator("#projects .project-item")
        .last()
        .scrollIntoViewIfNeeded();
      await frame(page, info, `probe-${name}-shortest-states-${at}`);
    }
  });
