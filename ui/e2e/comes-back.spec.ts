// ADE-750: what adehq does about a stopped agent, as the tab, the agents list and the project card
// draw it: the colour, whole words and the button. Which text stands when is in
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
          const open = async (url: string) => {
            const setup = nothingWaits();
            setup.waiting.terminals = [stopped];
            await addControlCore(page, {
              available: true,
              sessions: [],
              consents: [],
              // The worker is the project's PM here, so its overview has the PM card.
              roles: roles.map((role) =>
                role.id === workerRole
                  ? {
                      ...role,
                      state: "ended" as const,
                      control: {
                        ...role.control!,
                        set: "pm" as const,
                        launch: null,
                      },
                    }
                  : role,
              ),
              recovery: { [workerRole]: own },
              ...setup,
            });
            await page.goto(url);
            await expect(page.locator("[data-ui-ready]")).toBeVisible();
            await page.evaluate(() =>
              document.fonts.ready.then(() => undefined),
            );
          };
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
          if (name === "starting") await expect(note).toHaveCount(0);
          else await whole(note);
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
        },
      );
