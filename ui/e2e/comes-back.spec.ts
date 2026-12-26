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
  accounts,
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

/** An account of the plan with a name as long as people give them. */
const longName = {
  ...accounts[accounts.length - 1]!,
  label: "Claude, резервный для ночных смен и выходных дней",
};

const cases = [
  {
    name: "starting",
    own: recovery({ state: "starting" }),
    color: "--text-muted",
  },
  {
    // The longest line: the time has its day, and the account a long name.
    name: "waiting",
    own: recovery({
      waiting: "limit",
      next_check_at: ahead(5),
      reset_at: ahead(60 * 48),
      reset_account_id: longName.id,
    }),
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

/**
 * The words of a menu's line that leave its chip, its list or the window. The list is fixed on the
 * window, so the boxes around its button do not clip it, and `cutWords` would count them.
 */
function cutInMenu(shown: Locator) {
  return shown.evaluate((element) => {
    const list = element.closest(".more-menu-list");
    if (!list) return ["no menu list"];
    const found: string[] = [];
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
        const range = new Range();
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        for (const part of range.getClientRects())
          for (const box of [element, list, document.documentElement]) {
            const room = box.getBoundingClientRect();
            if (part.left < room.left - 0.5 || part.right > room.right + 0.5)
              found.push(`cut off: ${word[0]}`);
          }
      }
    }
    return found;
  });
}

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
async function openCore(page: Page, own: Common_RoleRecovery, url: string) {
  const setup = nothingWaits();
  setup.waiting.terminals = [stopped];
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
    ...(own.reset_account_id && {
      accounts: [...accounts.slice(0, -1), longName],
    }),
    ...setup,
  });
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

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

/** The page's own words for a day and a time, as the app writes a time of another day. */
const dayAndTime = (page: Page, at: Date, language: "ru" | "en") =>
  page.evaluate(
    ([iso, locale]) =>
      new Intl.DateTimeFormat(locale, {
        day: "numeric",
        month: "short",
        hour: "2-digit",
        minute: "2-digit",
        hourCycle: "h23",
      }).format(new Date(iso!)),
    [at.toISOString(), language === "ru" ? "ru-RU" : "en-US"],
  );

/**
 * Whether the line is whole on the screen up to the end of its time. Its clamp and ellipsis are
 * taken away while it is measured: WebKit reports what an ellipsis hides as if it stood inside the
 * line.
 */
const timeOnScreen = (shown: Locator) =>
  shown.evaluate((element) => {
    const boxes = [element, ...element.querySelectorAll("*")] as HTMLElement[];
    const styles = boxes.map((box) => box.getAttribute("style"));
    // What does not fit now ends in an ellipsis, which takes room at the end of the last line.
    const cut = boxes.some(
      (box) =>
        box.scrollWidth > box.clientWidth + 1 ||
        box.scrollHeight > box.clientHeight + 1,
    );
    for (const box of boxes) {
      box.style.maxBlockSize = `${String(box.getBoundingClientRect().height)}px`;
      box.style.setProperty("-webkit-line-clamp", "none");
      box.style.textOverflow = "clip";
    }
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    let whole = false;
    while (walker.nextNode()) {
      const node = walker.currentNode;
      const time = /\d{1,2}:\d{2}/.exec(node.textContent ?? "");
      if (!time) continue;
      const range = new Range();
      range.setStart(node, 0);
      range.setEnd(node, time.index + time[0].length);
      const parts = [...range.getClientRects()];
      whole = parts.length > 0;
      for (const part of parts)
        for (
          let box: Element | null = node.parentElement;
          box;
          box = box.parentElement
        ) {
          const style = getComputedStyle(box);
          if (style.overflowX === "visible" && box !== document.documentElement)
            continue;
          const room = box.getBoundingClientRect();
          const last = part.bottom + part.height / 2 > room.bottom;
          const ellipsis =
            cut && last && element.contains(box)
              ? parseFloat(style.fontSize)
              : 0;
          if (
            part.left < room.left - 0.5 ||
            part.right > room.right - ellipsis + 0.5 ||
            part.top < room.top - 0.5 ||
            (box !== document.documentElement &&
              part.bottom > room.bottom + 0.5)
          )
            whole = false;
        }
    }
    boxes.forEach((box, index) => {
      const style = styles[index];
      if (style == null) box.removeAttribute("style");
      else box.setAttribute("style", style);
    });
    return whole;
  });

for (const size of [
  { width: 390, height: 844 },
  // The narrowest window in which the header folds, and the smallest of the desktop app.
  { width: 704, height: 600 },
  { width: 800, height: 600 },
  { width: 1440, height: 900 },
])
  for (const language of ["ru", "en"] as const)
    test(
      `a wait that names its account, ${language}-${String(size.width)}`,
      {
        annotation: [
          {
            type: "why-widths",
            description:
              "the narrowest phone, the narrowest window that folds the header, the smallest one of the app and a desktop",
          },
          {
            type: "why-languages",
            description: "the lines differ in length",
          },
          {
            type: "why-engines",
            description:
              "WebKit reports text behind an ellipsis as inside its line, so each engine is measured",
          },
        ],
      },
      async ({ context }, info) => {
        const words = catalogs[language];
        const folded = size.height === 600;
        // The page reads at noon, so a reset at 14:35 is today's and one two days on is not.
        const read = new Date();
        read.setHours(12, 0, 0, 0);
        for (const [day, days] of [
          ["today", 0],
          ["another-day", 2],
        ] as const)
          for (const named of [true, false]) {
            // A page of its own: what stands in for the core is set once on a page.
            const page = await context.newPage();
            await page.setViewportSize(size);
            await page.addInitScript(
              (value) => localStorage.setItem("ade.ui.language.v1", value),
              language,
            );
            await page.clock.setFixedTime(read);
            const reset = new Date(read);
            reset.setDate(reset.getDate() + days);
            reset.setHours(14, 35);
            // The next look comes before the reset and is not the time that the row says.
            await openCore(
              page,
              recovery({
                waiting: "limit",
                next_check_at: new Date(
                  read.getTime() + 5 * 60_000,
                ).toISOString(),
                reset_at: reset.toISOString(),
                ...(named && { reset_account_id: longName.id }),
              }),
              `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
            );
            const panel = page.locator(".project-panel-terminals");
            // In a short window the header folds, and its closed menu holds the line too.
            const state = panel
              .locator(".role-tab-header .role-tab-state")
              .filter({ visible: true });
            const time = days
              ? await dayAndTime(page, reset, language)
              : "14:35";
            const sentence = {
              ru: `adehq запустит агента снова ${days ? "" : "в "}${time}`,
              en: `adehq will start the agent again ${days ? "on " : "at "}${time}`,
            }[language];
            const account = {
              ru: ` на аккаунте «${longName.label}»`,
              en: ` on the account “${longName.label}”`,
            }[language];
            await expect(state).toHaveText(
              named ? `${sentence}${account}` : sentence,
            );
            const name = `${day}-${named ? "named" : "unnamed"}-${language}-${String(size.width)}`;
            await shot(page, {
              path: info.outputPath(`ade-871-${name}.png`),
              animations: "disabled",
            });
            await expectColumns(page);
            expect.soft(await timeOnScreen(state), name).toBe(true);
            // On a phone the long sentence has the whole row of the header.
            if (size.width === 390 && named) {
              const head = panel.locator(".role-tab-header");
              const [line, row] = [
                (await state.boundingBox())!,
                (await head.boundingBox())!,
              ];
              expect(
                Math.abs(line.x + line.width - row.x - row.width),
              ).toBeLessThan(1.5);
            }
            if (!folded) {
              expect(await cutWords(state)).toEqual([]);
              await page.close();
              continue;
            }
            await expect(
              panel.getByRole("button", {
                name: words.terminal.role.start,
                exact: true,
              }),
            ).toBeInViewport({ ratio: 1 });
            for (const button of await panel
              .locator(".role-tab-row button")
              .filter({ visible: true })
              .all())
              await expect(button).toBeInViewport({ ratio: 1 });
            // The whole sentence is one press away.
            const line = (await state.textContent())!;
            await panel.locator(".role-details .more-menu-toggle").click();
            const inMenu = page.locator(".role-details .role-tab-state");
            await expect(inMenu).toHaveText(line);
            await expect(inMenu).toBeInViewport();
            await shot(page, {
              path: info.outputPath(`ade-871-menu-${name}.png`),
              animations: "disabled",
            });
            expect(await cutInMenu(inMenu)).toEqual([]);
            await page.close();
          }
      },
    );

// ADE-871: with no time to name, the row says that adehq starts the agent, as its task does.
for (const language of ["ru", "en"] as const)
  test(
    `a wait for a limit that names no time, ${language}-390`,
    {
      annotation: [
        { type: "why-widths", description: "the narrowest phone" },
        {
          type: "why-languages",
          description: "the sentence is another one in each",
        },
      ],
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width: 390, height: 844 });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await openCore(
        page,
        recovery({
          waiting: "limit",
          next_check_at: new Date(Date.now() + 60_000).toISOString(),
        }),
        `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
      );
      const state = page
        .locator(".project-panel-terminals .role-tab-header .role-tab-state")
        .filter({ visible: true });
      await expect(state).toHaveText(
        catalogs[language].control.recovery.comesBack.later,
      );
      await shot(page, {
        path: info.outputPath(`ade-871-row-no-date-${language}-390.png`),
        animations: "disabled",
      });
      await expectColumns(page);
      expect(await cutWords(state)).toEqual([]);
    },
  );
