// ADE-933: whom it concerns that an agent does not listen for messages. Of a
// worker's letters the core tells whoever gave its task or the PM, so its mark is
// grey and asks nothing of the person. The core is the bridge of `control-core.ts`.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type {
  Common_ControlSet,
  Common_TaskDetail,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  leadRole,
  publishTerminal,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { everythingWaits, nothingWaits } from "./support/waiting-core";

const words = ru.terminal.role;
const tabUrl = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
const rosterUrl = `/?project=${teamId}&tab=agents`;
const base = terminals.find((item) => item.id === workerTerminal)!;
const deaf: Common_Terminal = {
  ...base,
  deaf: true,
  agent: {
    ...base.agent!,
    state: "waiting_input",
    state_since: ago(4),
    idle_confirmed_at: ago(3),
    session: { ...base.agent!.session, verification: "verified" },
  },
};
/** A letter lies there, and somebody of the team is told of it. */
const queued: Common_Terminal = {
  ...deaf,
  unread_mail: true,
  unread_mail_count: 1,
};
/** The same letter once the core makes it the person's to see to. */
const mine = {
  ...queued,
  read_waiting_mail: true as const,
  waits: {
    id: "unread:1:1796718330000",
    reason: "unread",
    since: ago(2),
  } as const,
};

const holder = { kind: "role", role_id: workerRole } as const;
const task: Common_TaskDetail = {
  ...everythingWaits().waiting.tasks[0]!,
  step: "worker",
  status: "working",
  holder: {
    holder,
    purpose: "work",
    assignment_id: "01a254bc-f780-7938-8003-000000000001",
  },
  assignments: [],
};

const otherRole = "01a254bc-f780-7003-8003-5eed00000933";

async function stand(
  page: Page,
  set: Common_ControlSet,
  tasks: Common_TaskDetail[],
  terminal = deaf,
  /** Its starter is removed; a PM that does not run is all the team has. */
  starterGone = false,
  language: "ru" | "en" = "ru",
) {
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  const { waiting } = nothingWaits();
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    unreadWait: "unread_wait_routing",
    terminals: [terminal],
    waiting: { ...waiting, terminals: [terminal], tasks },
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            state: terminal.agent!.state,
            control: {
              ...role.control!,
              set,
              started_by:
                set === "worker"
                  ? ({ kind: "role", role_id: leadRole } as const)
                  : ({ kind: "owner" } as const),
              launch: null,
            },
          }
        : starterGone && role.id === leadRole
          ? {
              ...role,
              id: otherRole,
              title: "PM",
              control: { ...role.control!, set: "pm" },
            }
          : role,
    ),
  });
}

const header = (page: Page) =>
  page.locator(".role-tab-header").filter({ visible: true });
const read = (page: Page) =>
  header(page).getByRole("button", { name: "Дать прочитать", exact: true });
const mark = (page: Page) =>
  page.locator(".deaf-mark").filter({ visible: true });

/** The mark as the person sees it: amber asks for them, grey does not. */
async function expectMark(page: Page, tone: "amber" | "grey") {
  await expect(mark(page)).toHaveText(words.deaf);
  const [color, amber] = await mark(page).evaluate((each) => {
    const probe = document.createElement("span");
    probe.style.color = "var(--warn)";
    each.parentElement!.append(probe);
    const warn = getComputedStyle(probe).color;
    probe.remove();
    return [getComputedStyle(each).color, warn];
  });
  if (tone === "amber") expect(color).toBe(amber);
  else expect(color).not.toBe(amber);
}

const unfold = (page: Page) => page.locator(".row-fold-toggle").click();
const attention = (page: Page) => page.locator(".row-fold-attention");

test.use({ viewport: { width: 1200, height: 900 } });

const readToo = {
  tag: "@nightly-webkit",
  annotation: {
    type: "why-engines",
    description: "a person reads it: WebKit only in the night run",
  },
};

test(
  "a worker with a task that does not listen asks nothing of the person until its letter is theirs",
  readToo,
  async ({ page }) => {
    await stand(page, "worker", [task], queued);
    await page.goto(tabUrl);
    await expect(header(page).getByText(words.deafIdle)).toBeVisible();
    await expectMark(page, "grey");
    await expect(mark(page)).toHaveAttribute("title", words.deafIdle);
    await expect(read(page)).toHaveCount(0);

    await page.goto(rosterUrl);
    await expect(page.locator(".row-fold")).toBeVisible();
    await expect(attention(page)).toHaveCount(0);
    await unfold(page);
    await expectMark(page, "grey");
    const letter = page.locator(".roster-branch .unread-mail-mark");
    await expect(letter).toHaveCount(0);

    // Nobody of the team could be told, so the core gives the wait to the person.
    await publishTerminal(page, mine);
    await expect(attention(page)).toBeVisible();
    await expect(letter).toHaveCount(0);
    await expectMark(page, "amber");
    // The page's own way to the tab: a reload would bring the first state back.
    await page.locator(".roster-branch .agent-row").click();
    await expect(read(page)).toBeVisible();
    await expect(header(page).getByText(words.deafIdle)).toHaveCount(0);
    await expectMark(page, "amber");
  },
);

test(
  "a letter comes to the person and into sight when whoever gave the task is gone",
  readToo,
  async ({ page }) => {
    await stand(page, "worker", [task], queued, true);
    await page.goto(rosterUrl);
    await expect(page.locator(".row-fold")).toBeVisible();
    const nested = page.locator(".roster-branch .agent-row");
    await expect(nested).toHaveCount(0);
    await expect(attention(page)).toHaveCount(0);
    await publishTerminal(page, mine);
    await expect(nested).toBeVisible();
    await expect(attention(page)).toBeVisible();
    await nested.click();
    await expect(read(page)).toBeVisible();
    await expectMark(page, "amber");
  },
);

test(
  "a worker that does not listen and stopped without handing its task in is in sight by its task, with a grey mark",
  readToo,
  async ({ page }) => {
    const assignment = task.holder!.assignment_id;
    const stopped: Common_TaskDetail = {
      ...task,
      status: "waiting",
      assignments: [
        {
          id: assignment,
          task_id: task.id,
          parent_id: null,
          holder,
          purpose: "work",
          attempt: 1,
          by: { kind: "role", role_id: leadRole },
          note: null,
          subject: null,
          continues: null,
          same_maker_id: null,
          state: "open",
          end: null,
          worker_ended: {
            reason: "turn_ended",
            evidence: "turn_report",
            at: ago(1),
          },
          generations: [],
          started_at: ago(60),
        },
      ],
    };
    await stand(page, "worker", [stopped]);
    await page.goto(rosterUrl);
    const nested = page.locator(".roster-branch .agent-row");
    await expect(nested).toBeVisible();
    await expect(attention(page)).toBeVisible();
    await expectMark(page, "grey");
    await expect(mark(page)).toHaveAttribute("title", words.deafIdle);
    // The mark, the task's key and the client's mark are whole, and the name
    // and the reason still to be read: a long one ends in an ellipsis.
    for (const width of [390, 800]) {
      await page.setViewportSize({ width, height: 900 });
      if (width === 390) await expect(mark(page)).toBeVisible();
      else await expect(nested.locator(".deaf-mark")).toBeHidden();
      await expect(attention(page)).toBeVisible();
      const ended = nested.locator(".roster-task-ended");
      await expect(ended).toBeVisible();
      const cut = await nested.evaluate(
        (row, phone) =>
          (
            [
              phone
                ? ([".deaf-mark", ".agent-row-title"] as const)
                : ([".roster-task-ended", ".agent-row-note"] as const),
              [".agent-row-name", ".agent-row-title"],
              [".roster-task-key", ".agent-row-note"],
              [".agent-row-model .client-mark", ".agent-row-model"],
            ] as const
          )
            .filter(([part, room]) => {
              const [inner, outer] = [part, room].map((each) =>
                row.querySelector(each)!.getBoundingClientRect(),
              );
              return inner!.right > outer!.right + 0.5;
            })
            .map(([part]) => part),
        width === 390,
      );
      expect(cut, `cut off at ${String(width)}`).toEqual([]);
      const reason = (await ended.boundingBox())!;
      if (width === 800) {
        await expect(ended).toHaveAttribute(
          "title",
          (await ended.innerText()).trim(),
        );
        expect(reason.width).toBeGreaterThanOrEqual(72);
      }
      const note = (await nested.locator(".agent-row-note").boundingBox())!;
      expect(reason.x + 72).toBeLessThanOrEqual(note.x + note.width);
      expect((await nested.boundingBox())!.height).toBeLessThanOrEqual(
        width === 390 ? 84 : 56,
      );
    }
    await page.setViewportSize({ width: 1200, height: 900 });
    await nested.click();
    await expectMark(page, "grey");
    await expect(mark(page)).toHaveAttribute("title", words.deafIdle);
    await expect(read(page)).toHaveCount(0);
  },
);

test(
  "a worker without a task that does not listen asks nothing of the person until a letter of theirs lies there",
  readToo,
  async ({ page }) => {
    await stand(page, "worker", []);
    await page.goto(tabUrl);
    await expect(header(page).getByText(words.deafIdle)).toBeVisible();
    await expect(read(page)).toHaveCount(0);
    await expectMark(page, "grey");
    await expect(mark(page)).toHaveAttribute("title", words.deafIdle);

    await page.goto(rosterUrl);
    await expect(page.locator(".row-fold")).toBeVisible();
    await expect(attention(page)).toHaveCount(0);
    const nested = page.locator(".roster-branch .agent-row");
    await expect(nested).toHaveCount(0);
    await publishTerminal(page, mine);
    await expect(attention(page)).toBeVisible();
    await nested.click();
    await expect(read(page)).toBeVisible();
    await expectMark(page, "amber");
  },
);

test(
  "a lead without waiting letters shows the deaf mark even when it holds a task",
  readToo,
  async ({ page }) => {
    await stand(page, "lead", [task]);
    await page.goto(tabUrl);
    await expect(read(page)).toHaveCount(0);
    await expectMark(page, "grey");
    await expect(mark(page)).toHaveAttribute("title", words.deafIdle);
  },
);

test(
  "a mark in a nested row is whole beside a long name, and a grey one gives way to the task",
  { tag: "@webkit" },
  async ({ page }) => {
    const title = "Исполнитель переноса расчёта комиссии платёжного шлюза";
    const long = { ...queued, title, title_user: title };
    await stand(page, "worker", [task], long);
    await page.goto(rosterUrl);
    await unfold(page);
    const line = page.locator(".roster-branch .agent-row-line");
    const whole = async (each: Locator) => {
      await expect(each).toBeVisible();
      const [own, room] = await each.evaluate((element) =>
        [element, element.closest(".agent-row-title")!].map((box) => {
          const { left, right } = box.getBoundingClientRect();
          return { left, right };
        }),
      );
      expect(own!.right).toBeLessThanOrEqual(room!.right + 0.5);
      const name = (await line.locator(".agent-row-name").boundingBox())!;
      expect(name.width).toBeGreaterThan(72);
      expect(name.x + name.width).toBeLessThanOrEqual(own!.left + 0.5);
    };
    for (const width of [390, 800, 1200]) {
      await page.setViewportSize({ width, height: 900 });
      await publishTerminal(page, long);
      if (width === 800) {
        await expect(line.locator(".deaf-mark")).toBeHidden();
        await expect(line.locator(".roster-task-key")).toBeVisible();
      } else await whole(line.locator(".deaf-mark"));
      await publishTerminal(page, { ...mine, title, title_user: title });
      await expect(line.locator(".unread-mail-mark")).toHaveCount(0);
      await whole(line.locator(".deaf-mark"));
      await expectMark(page, "amber");
    }
  },
);

test.describe("the low header", () => {
  test.use({ viewport: { width: 800, height: 600 } });

  for (const [language, catalog] of [
    ["ru", ru],
    ["en", en],
  ] as const) {
    test(
      `the mark and state fit below the header controls (${language})`,
      {
        tag: "@webkit",
        annotation: {
          type: "why-languages",
          description: "The localized mark and state have different widths.",
        },
      },
      async ({ page }) => {
        const labels = catalog.terminal.role;
        const minutes = 12_345;
        const now = Date.now();
        await page.clock.setFixedTime(now);
        await stand(page, "worker", [task], deaf, false, language);
        await page.goto(tabUrl);

        const head = page.locator(".terminal-head[data-compact]");
        const summary = head.locator(".role-summary");
        const badge = summary.locator(":scope > .deaf-mark");
        const state = summary.locator(":scope > .role-tab-state");
        const details = summary.getByRole("button", {
          name: labels.details,
          exact: true,
        });
        const measure = () =>
          head.evaluate((card) => {
            const bounds = (element: Element) => {
              const { x, y, width, height, right, bottom } =
                element.getBoundingClientRect();
              return { x, y, width, height, right, bottom };
            };
            const box = (selector: string) => {
              const element = card.querySelector(selector);
              if (!element)
                throw new Error(`Missing header element: ${selector}`);
              const rect = bounds(element);
              if (!rect.width || !rect.height)
                throw new Error(`Empty header box: ${selector}`);
              return rect;
            };
            const textFits = (selector: string) => {
              const element = card.querySelector(selector)!;
              const room = element.getBoundingClientRect();
              const range = document.createRange();
              range.selectNodeContents(element);
              const lines = [...range.getClientRects()];
              return (
                lines.length > 0 &&
                element.scrollWidth <= element.clientWidth &&
                element.scrollHeight <= element.clientHeight &&
                lines.every(
                  (line) =>
                    line.left >= room.left &&
                    line.right <= room.right &&
                    line.top >= room.top &&
                    line.bottom <= room.bottom,
                )
              );
            };
            const markSelector = ".role-summary > .deaf-mark";
            const stateSelector = ".role-summary > .role-tab-state";
            const summaryBox = card.querySelector(".role-summary")!;
            const summaryStyle = getComputedStyle(summaryBox);
            return {
              card: bounds(card),
              roomRight:
                summaryBox.getBoundingClientRect().right -
                parseFloat(summaryStyle.paddingRight) -
                parseFloat(summaryStyle.borderRightWidth),
              gap: parseFloat(summaryStyle.columnGap),
              details: box(".role-summary > .role-details > button"),
              upper: box(markSelector),
              lower: box(stateSelector),
              wholeMark: textFits(markSelector),
              wholeState: textFits(stateSelector),
              controls: [
                box(".role-tab-actions"),
                box(".terminals-bar"),
                box(".role-views"),
              ],
            };
          });
        type Layout = Awaited<ReturnType<typeof measure>>;
        function whole({
          card,
          details,
          upper,
          lower,
          controls,
          wholeMark,
          wholeState,
        }: Layout) {
          expect(wholeMark, "the full mark is painted").toBe(true);
          expect(wholeState, "the full state is painted").toBe(true);
          for (const item of [details, upper, lower, ...controls]) {
            expect(item.x).toBeGreaterThanOrEqual(card.x);
            expect(item.right).toBeLessThanOrEqual(card.right);
            expect(item.y).toBeGreaterThanOrEqual(card.y);
            expect(item.bottom).toBeLessThanOrEqual(card.bottom);
          }
          for (const control of controls) {
            expect(details.right).toBeLessThanOrEqual(control.x);
            expect(details.y).toBeLessThan(control.bottom);
            expect(control.y).toBeLessThan(details.bottom);
          }
          const rowBottom = Math.max(
            details.bottom,
            ...controls.map(({ bottom }) => bottom),
          );
          expect(upper.y).toBeGreaterThanOrEqual(rowBottom);
          expect(lower.y).toBeGreaterThanOrEqual(rowBottom);
        }
        function alongside({ upper, lower }: Layout) {
          expect(lower.x - upper.right).toBeGreaterThanOrEqual(0);
          expect(
            Math.abs(lower.y + lower.height / 2 - (upper.y + upper.height / 2)),
          ).toBeLessThanOrEqual(1);
        }
        async function expectReadable() {
          await expect(badge).toHaveText(labels.deaf);
          for (const part of [details, badge, state]) {
            await expect(part).toBeVisible();
            await expect(part).toBeInViewport({ ratio: 1 });
          }
        }

        await expect(state).toHaveText(labels.state.waiting_input);
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await expectReadable();
        const idle = await measure();
        whole(idle);
        alongside(idle);

        // A command can keep running after the agent's turn ends.
        await publishTerminal(page, {
          ...deaf,
          background: {
            kind: "command",
            since: new Date(now - minutes * 60_000).toISOString(),
          },
        });
        await expect(state).toHaveText(labels.background.commandFor(minutes));
        await expectReadable();
        const long = await measure();
        whole(long);
        const { upper, lower, card } = long;
        const wrapped = lower.y >= upper.bottom;
        expect(wrapped).toBe(
          lower.width > long.roomRight - upper.right - long.gap,
        );
        if (wrapped) {
          const between = lower.y - upper.bottom;
          const below = card.bottom - lower.bottom;
          expect(between).toBeGreaterThan(0);
          expect(Math.abs(lower.x - upper.x)).toBeLessThanOrEqual(1);
          expect(below).toBeGreaterThanOrEqual(between - 3);
          expect(below).toBeLessThanOrEqual(between + 3);
        } else {
          alongside(long);
        }
      },
    );
  }
});
