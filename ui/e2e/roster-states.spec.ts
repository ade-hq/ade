// ADE-615: every state a role can have stands whole in the state's column of
// «Агенты», in both languages. The words are measured against the cell's own
// box, letter by letter: a cell that cuts its last letter still has its text.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  leadRole,
  roles,
  teamId,
  terminals,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const catalogs = { ru, en };
type Language = keyof typeof catalogs;
type Agent = NonNullable<Common_Terminal["agent"]>;

const id = (kind: number, n: number) =>
  `01a254bc-f780-70${String(kind)}-80${String(kind)}-5eed0615${String(n).padStart(4, "0")}`;

/** A tab in each state that `roleStateLabel` has words for. */
function states(language: Language) {
  const words = catalogs[language].terminal.role;
  const tab = terminals[0]!;
  const agent = tab.agent!;
  const own: { label: string; tab: Partial<Common_Terminal> }[] = [
    ...(Object.keys(words.state) as (keyof typeof words.state)[]).map(
      (state) => ({
        label: words.state[state],
        tab: {
          ...(state === "ended" ? { state: "exited" as const } : {}),
          agent: { ...agent, state } satisfies Agent,
        },
      }),
    ),
    {
      label: words.limitWasReset,
      tab: {
        waits: { id: "limit_reset:1", reason: "limit_reset", since: ago(9) },
        agent: { ...agent, state: "at_limit" },
      },
    },
    {
      label: words.firstMessage,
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
    { label: words.lost, tab: { state: "lost" } },
    // ADE-709: the longest words of all, with the minutes of a whole day.
    {
      label: words.background.commandFor(1440),
      tab: {
        background: {
          kind: "command",
          // Counted from now: the page shows whole minutes.
          since: new Date(Date.now() - 1440 * 60_000).toISOString(),
        },
        agent: { ...agent, state: "waiting_input" },
      },
    },
    {
      label: words.background.unknown,
      tab: {
        background: { kind: "unknown", since: ago(9) },
        agent: { ...agent, state: "waiting_input" },
      },
    },
  ];
  return own.map((item, n) => ({
    label: item.label,
    tab: {
      ...tab,
      id: id(12, n),
      title: `${language === "ru" ? "Разработчик" : "Developer"} ${String(n + 1)}`,
      title_user: null,
      position: n,
      ...item.tab,
      agent: { ...(item.tab.agent ?? agent), role_id: id(13, n) },
    } satisfies Common_Terminal,
  }));
}

async function open(
  page: Page,
  language: Language,
  width: number,
  url: string,
  /** An agent started by hand gives the table other columns. */
  byHand = false,
) {
  await page.setViewportSize({ width, height: 2400 });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  const all = states(language);
  const lead = roles.find((role) => role.id === leadRole)!;
  const worker = roles.find((role) => role.control?.set === "worker")!;
  const { agent: _, ...shell } = terminals[0]!;
  const setup = nothingWaits();
  setup.waiting.terminals = [
    ...all.map(({ tab }) => tab),
    ...(byHand
      ? [
          {
            ...shell,
            id: id(12, 99),
            title_user: null,
            position: 99,
            hand_session: { client: "claude_code" as const },
          },
        ]
      : []),
  ];
  const listed: Common_AdapterRole[] = [
    lead,
    ...all.map(({ tab }, n) => ({
      ...worker,
      id: id(13, n),
      key: `dev-${String(n + 1)}`,
      title: tab.title,
      terminal_id: tab.id,
      state: tab.agent.state,
      control: { ...worker.control!, launch: null },
    })),
  ];
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    roles: listed,
    ...setup,
  });
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  return all.map(({ label }) => label);
}

/** The words that leave the room of their cell or are broken inside. */
function cutWords(cells: Locator) {
  return cells.evaluateAll((elements) => {
    const found: string[] = [];
    for (const cell of elements) {
      const style = getComputedStyle(cell);
      const box = cell.getBoundingClientRect();
      const left = box.left + parseFloat(style.paddingLeft);
      const right = box.right - parseFloat(style.paddingRight);
      const walker = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const node = walker.currentNode;
        for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
          const range = new Range();
          range.setStart(node, word.index);
          range.setEnd(node, word.index + word[0].length);
          const parts = [...range.getClientRects()];
          if (parts.length !== 1) found.push(`broken: ${word[0]}`);
          for (const part of parts)
            if (
              part.left < left - 0.5 ||
              part.right > right + 0.5 ||
              part.top < box.top - 0.5 ||
              part.bottom > box.bottom + 0.5
            )
              found.push(
                `${word[0]}: ${part.right.toFixed(1)} of ${right.toFixed(1)}`,
              );
        }
      }
    }
    return found;
  });
}

async function expectWhole(cells: Locator, labels: readonly string[]) {
  const shown = cells.filter({ visible: true });
  await expect
    .poll(async () => (await shown.allTextContents()).sort())
    .toEqual([...labels].sort());
  expect(await cutWords(shown)).toEqual([]);
}

for (const language of ["ru", "en"] as const)
  for (const width of [1024, 1200, 1440]) {
    const at = `${language}-${String(width)}`;

    test(`every state of a role is whole in both lists, ${at}`, async ({
      page,
    }, info) => {
      const { team, terminal } = catalogs[language];
      const frame = async (name: string) => {
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(`ade-615-states-${name}-${at}.png`),
          animations: "disabled",
        });
      };
      for (const byHand of [false, true]) {
        const labels = await open(
          page,
          language,
          width,
          `/?project=${teamId}&tab=agents`,
          byHand,
        );
        // The second pass finds the branch as it was left.
        if (!byHand) await page.locator(".row-fold-toggle").click();
        await expectWhole(page.locator(".project-body .agent-row-state"), [
          ...labels,
          team.roster.live.waiting,
          ...(byHand ? [terminal.standalone] : []),
        ]);
        await frame(byHand ? "by-hand" : "roles");
      }
      const labels = await open(page, language, width, "/?section=agents");
      await expectWhole(
        page.locator(".global-roster .agent-row[data-live] .agent-row-state"),
        labels,
      );
      await frame("all-projects");
    });
  }
