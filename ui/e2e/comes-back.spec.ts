// ADE-750: what adehq does about a stopped agent, as the tab, the agents list, the project card and
// the list of projects draw it: the colour, whole words and the button. Which text stands when is in
// ui/src/core/comes-back.test.ts. The core is the bridge of `control-core.ts`.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Common_RoleRecovery,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  ahead,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const catalogs = { ru, en };

const source = terminals.find((item) => item.id === workerTerminal)!;
const stopped: Common_Terminal = {
  ...source,
  state: "exited",
  exit: {
    status: { kind: "unix_code", code: 1 },
    reason: "exited",
    forced: false,
    at: ago(10),
  },
  agent: { ...source.agent!, state: "ended", state_since: ago(10) },
};

const recovery = (own: Partial<Common_RoleRecovery>): Common_RoleRecovery => ({
  on_reboot: true,
  on_reset: true,
  on_crash: true,
  pm_role_id: null,
  authority: "ade",
  revision: 1,
  duty_role_id: null,
  state: "waiting",
  cause: "crash",
  attempts: 1,
  waiting: null,
  next_check_at: null,
  deadline_at: ahead(60 * 24 * 7),
  last: null,
  ...own,
});

const cases = [
  {
    name: "starting",
    own: recovery({ state: "starting" }),
    color: "--text-muted",
  },
  {
    // The longest line: the time has its day.
    name: "waiting",
    own: recovery({ waiting: "limit", next_check_at: ahead(60 * 48) }),
    color: "--warn",
  },
  {
    name: "held",
    own: recovery({ waiting: "project_paused", next_check_at: ahead(5) }),
    color: "--warn",
  },
  {
    name: "failed",
    own: recovery({
      state: "idle",
      cause: null,
      last: {
        outcome: "failed",
        cause: "crash",
        reason: "sign_in",
        at: ago(5),
      },
    }),
    color: "--danger",
  },
] as const;

/** The words that leave the window or a box that clips them, and those broken inside. */
function cutWords(shown: Locator) {
  return shown.evaluate((element) => {
    const found: string[] = [];
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      if (node.parentElement?.closest(".visually-hidden")) continue;
      for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
        const range = new Range();
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        const parts = [...range.getClientRects()];
        if (parts.length !== 1) found.push(`broken: ${word[0]}`);
        for (const part of parts)
          for (
            let box: Element | null = node.parentElement;
            box;
            box = box.parentElement
          ) {
            const clips = getComputedStyle(box).overflowX !== "visible";
            const room = box.getBoundingClientRect();
            if (
              (clips || box === document.documentElement) &&
              (part.left < room.left - 0.5 || part.right > room.right + 0.5)
            )
              found.push(`cut off: ${word[0]}`);
          }
      }
    }
    return found;
  });
}

/** The dot is round and stands beside the text, however many lines that has. */
const dotStands = (shown: Locator) =>
  shown.evaluate((element) => {
    const dot = element.querySelector(".state-dot");
    if (!dot) {
      const { width, height } = getComputedStyle(element, "::before");
      return width === height;
    }
    const box = dot.getBoundingClientRect();
    const text = dot.nextElementSibling!.getBoundingClientRect();
    return (
      Math.abs(box.width - box.height) < 0.5 &&
      box.right <= text.left &&
      box.top >= text.top - 0.5 &&
      box.bottom <= text.bottom + 0.5
    );
  });

const isColor = (shown: Locator, token: string) =>
  shown.evaluate((element, name) => {
    const probe = document.createElement("i");
    probe.style.color = `var(${name})`;
    element.append(probe);
    const same =
      getComputedStyle(probe).color === getComputedStyle(element).color;
    probe.remove();
    return same;
  }, token);

/** The separator before the account can be seen, and which line the account is on. */
const separator = (shown: Locator) =>
  shown.evaluate((state) => {
    const [, label, account] = state.children;
    const box = account!.getBoundingClientRect();
    const mark = getComputedStyle(account!, "::before");
    const end = box.right - parseFloat(mark.right);
    const room = state.getBoundingClientRect();
    return {
      sameLine: box.top < label!.getBoundingClientRect().bottom,
      seen:
        mark.position !== "absolute" ||
        getComputedStyle(state).overflowX === "visible" ||
        end > room.left + 0.5,
      covers:
        mark.position === "absolute" &&
        end - parseFloat(mark.width) <
          label!.getBoundingClientRect().right - 0.5 &&
        end > room.left + 0.5,
    };
  });

/** The project with the stopped agent as its PM, so its overview has the PM card. */
async function openCore(
  page: Page,
  own: Common_RoleRecovery,
  url: string,
  tab = stopped,
) {
  const setup = nothingWaits();
  setup.waiting.terminals = [tab];
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            state: "ended" as const,
            control: { ...role.control!, set: "pm" as const, launch: null },
          }
        : role,
    ),
    recovery: { [workerRole]: own },
    ...setup,
  });
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

test(
  "an Antigravity agent waiting for subscription proof says it will retry",
  {
    tag: "@nightly-webkit",
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    const tab: Common_Terminal = {
      ...stopped,
      agent: {
        ...stopped.agent!,
        client: "antigravity",
        session: { ...stopped.agent!.session, client: "antigravity" },
      },
    };
    await openCore(
      page,
      recovery({
        waiting: "antigravity_subscription_unverified",
        next_check_at: ahead(5),
      }),
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
      tab,
    );
    const note = page.locator(
      ".project-panel-terminals [data-comes-back-note]",
    );
    await expect(note).toBeVisible();
    await expect(note).toHaveText(
      "Не удалось подтвердить подписку Antigravity. adehq попробует снова сам.",
    );
  },
);

for (const width of [390, 1440] as const)
  for (const language of ["ru", "en"] as const)
    for (const { name, own, color } of cases)
      test(
        `a stopped agent, ${name}, ${language}-${String(width)}`,
        {
          tag: "@webkit",
          annotation: [
            {
              type: "why-widths",
              description:
                "the list is cards at 390 and a table at 1440, and the state wraps differently",
            },
            {
              type: "why-languages",
              description:
                "the lines differ in length and wrap in other places",
            },
          ],
        },
        async ({ page }, info) => {
          const words = catalogs[language];
          const open = (url: string) => openCore(page, own, url);
          const whole = async (shown: Locator) => {
            await expect(shown).toBeVisible();
            expect(await cutWords(shown)).toEqual([]);
          };
          const wholeState = async (shown: Locator) => {
            await whole(shown);
            expect(await dotStands(shown)).toBe(true);
          };
          const frame = async (page: Page, place: string) => {
            await expectColumns(page);
            await shot(page, {
              path: info.outputPath(
                `ade-750-${name}-${place}-${language}-${String(width)}.png`,
              ),
              animations: "disabled",
            });
          };
          await page.setViewportSize({
            width,
            height: width === 390 ? 844 : 900,
          });
          await page.addInitScript(
            (value) => localStorage.setItem("ade.ui.language.v1", value),
            language,
          );

          await open(
            `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          );
          const header = page.locator(
            ".project-panel-terminals .role-tab-header",
          );
          const state = header.locator(".role-tab-state");
          await wholeState(state);
          expect(await isColor(state, color)).toBe(true);
          const note = header.locator("[data-comes-back-note]");
          if (width === 390) {
            const warning = header.locator(".role-warning");
            const details = header.getByRole("button", {
              name: new RegExp(`^${words.terminal.role.details}(?:$|,)`),
            });
            if (name === "starting") {
              await expect(warning).toHaveCount(0);
              await expect(note).toHaveCount(0);
              await details.click();
              await expect(note).toHaveCount(0);
              await details.click();
            } else {
              const recoveryWords = words.control.recovery;
              const expectedWarning =
                name === "waiting"
                  ? recoveryWords.waitingFor(recoveryWords.waiting.limit!)
                  : name === "held"
                    ? recoveryWords.comesBack.act.project_paused!
                    : [
                        recoveryWords.comesBack.because(
                          recoveryWords.reasons.sign_in!,
                        ),
                        recoveryWords.comesBack.act.sign_in!,
                        recoveryWords.comesBack.press(
                          words.terminal.role.start,
                        ),
                      ].join(" ");
              await expect(warning).toBeVisible();
              await expect(warning).toHaveAttribute(
                "data-tone",
                name === "failed" ? "danger" : "warn",
              );
              await expect(warning).toHaveText(expectedWarning);
              await expect(note).toBeHidden();
              await warning.click();
              await whole(note);
              await details.click();
            }
          } else if (name === "starting") {
            await expect(note).toHaveCount(0);
          } else {
            await whole(note);
          }
          if (name === "failed")
            // On the stopped role's card, under the header.
            await expect(
              page.locator(".project-panel-terminals").getByRole("button", {
                name: words.terminal.role.start,
                exact: true,
              }),
            ).toBeVisible();
          await frame(page, "tab");

          await open(`/?project=${teamId}&tab=agents`);
          await wholeState(
            page
              .locator(".project-body .agent-row-state")
              .filter({ visible: true })
              .first(),
          );
          await frame(page, "list");

          await open(`/?project=${teamId}`);
          await wholeState(
            page.locator(".project-panel-overview .ov-pm-state"),
          );
          await frame(page, "card");

          // The list of projects, on a phone a page of its own (ADE-763).
          if (width === 390) await open("/");
          const line = page.locator(
            `.project-item[data-project-id="${teamId}"] .project-item-state`,
          );
          const { agentState } = words.shell.card;
          await expect(line).toHaveText(
            `${words.accounts.clients.claude_code} ${
              {
                starting: agentState.starting,
                waiting: words.control.recovery.comesBack.short,
                held: agentState.ended,
                failed: agentState.ended,
              }[name]
            }`,
          );
          await whole(line);
          await frame(page, "projects");
        },
      );

test(
  "ADE-1072 a stopped tab names the program it is waiting for",
  { tag: "@webkit" },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await openCore(
      page,
      recovery({
        cause: "reboot",
        waiting: "extra_charges_unanswered",
        next_check_at: ahead(1),
        deadline_at: null,
      }),
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const header = page.locator(".project-panel-terminals .role-tab-header");
    const state = header.locator(".role-tab-state");
    await expect(state).toHaveAttribute("data-comes-back", "waiting");
    const note = header.locator("[data-comes-back-note]");
    const warning = header.locator(".role-warning");
    await expect(warning).toBeVisible();
    await expect(warning).toHaveAttribute("data-tone", "warn");
    await expect(warning).toHaveText(
      "Агент вернётся, когда Claude Code ответит, есть ли доплата.",
    );
    await expect(note).toBeHidden();
    await warning.click();
    await expect(note).toBeVisible();
    await expect(note).toHaveText(
      "Агент вернётся, когда Claude Code ответит, есть ли доплата.",
    );
    expect(await cutWords(note)).toEqual([]);
    await expectColumns(page);
    await shot(page, {
      path: info.outputPath("ade-1072-waiting-for-extra-charges-ru-390.png"),
      animations: "disabled",
    });
  },
);

test(
  "the account has its separator only beside the state",
  { tag: "@webkit" },
  async ({ page }) => {
    const state = page.locator(".project-panel-overview .ov-pm-state");
    await page.setViewportSize({ width: 640, height: 844 });
    await openCore(
      page,
      recovery({ state: "idle", cause: null }),
      `/?project=${teamId}`,
    );
    await expect(state).toBeVisible();
    expect(await separator(state)).toEqual({
      sameLine: true,
      seen: true,
      covers: false,
    });

    await page.setViewportSize({ width: 390, height: 844 });
    await openCore(page, cases[1].own, `/?project=${teamId}`);
    await expect(state).toBeVisible();
    expect(await separator(state)).toEqual({
      sameLine: false,
      seen: false,
      covers: false,
    });
  },
);
