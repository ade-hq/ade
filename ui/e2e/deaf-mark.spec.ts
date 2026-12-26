// ADE-933: whom it concerns that an agent does not listen for messages. Of a
// worker's letters the core tells whoever gave its task or the PM, so its mark is
// grey and asks nothing of the person. The core is the bridge of `control-core.ts`.
import { expect, test, type Locator, type Page } from "@playwright/test";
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
const mine: Common_Terminal = {
  ...queued,
  waits: { id: "unread:1:1796718330000", reason: "unread", since: ago(2) },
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
) {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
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
    await expect(header(page).getByText(words.deafTeamTold)).toBeVisible();
    await expectMark(page, "grey");
    await expect(mark(page)).toHaveAttribute("title", words.deafTeamTold);
    await expect(header(page).getByText(words.deafAdvice)).toHaveCount(0);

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
    await expect(letter).toBeVisible();
    // The letter says it and more, and a nested row has room for one of them.
    await expect(mark(page)).toHaveCount(0);
    // The page's own way to the tab: a reload would bring the first state back.
    await page.locator(".roster-branch .agent-row").click();
    await expect(header(page).getByText(words.deafAdvice)).toBeVisible();
    await expect(header(page).getByText(words.deafTeamTold)).toHaveCount(0);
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
    await expect(header(page).getByText(words.deafAdvice)).toBeVisible();
    await expectMark(page, "amber");
  },
);

test(
  "a worker that does not listen and stopped without handing its task in is in sight in amber",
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
    await expectMark(page, "amber");
    // The mark, the task's key and the client's mark are whole, and the name
    // and the reason still to be read: a long one ends in an ellipsis.
    for (const width of [390, 800]) {
      await page.setViewportSize({ width, height: 900 });
      await expect(mark(page)).toBeVisible();
      await expect(nested.locator(".roster-task-ended")).toBeVisible();
      const cut = await nested.evaluate((row) =>
        (
          [
            [".deaf-mark", ".agent-row-title"],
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
      );
      expect(cut, `cut off at ${String(width)}`).toEqual([]);
      const reason = (await nested
        .locator(".roster-task-ended")
        .boundingBox())!;
      const note = (await nested.locator(".agent-row-note").boundingBox())!;
      expect(reason.x + 72).toBeLessThanOrEqual(note.x + note.width);
      expect((await nested.boundingBox())!.height).toBeLessThanOrEqual(
        width === 390 ? 84 : 56,
      );
    }
    for (const width of [390, 800, 1200, 1440]) {
      await page.setViewportSize({ width, height: 900 });
      await page.evaluate(() => new Promise((go) => requestAnimationFrame(() => requestAnimationFrame(go))));
      await page.screenshot({ path: `artifacts/browser/fold-deaf-${test.info().project.name}-${String(width)}.png` });
    }
    await page.setViewportSize({ width: 1200, height: 900 });
    await nested.click();
    await expect(header(page).getByText(words.deafAdvice)).toBeVisible();
  },
);

test(
  "a worker without a task that does not listen asks nothing of the person until a letter of theirs lies there",
  readToo,
  async ({ page }) => {
    await stand(page, "worker", []);
    await page.goto(tabUrl);
    await expect(header(page).getByText(words.deafTeamTold)).toBeVisible();
    await expect(header(page).getByText(words.deafAdvice)).toHaveCount(0);
    await expectMark(page, "grey");
    await expect(mark(page)).toHaveAttribute("title", words.deafTeamTold);

    await page.goto(rosterUrl);
    await expect(page.locator(".row-fold")).toBeVisible();
    await expect(attention(page)).toHaveCount(0);
    const nested = page.locator(".roster-branch .agent-row");
    await expect(nested).toHaveCount(0);
    await publishTerminal(page, mine);
    await expect(attention(page)).toBeVisible();
    await nested.click();
    await expect(header(page).getByText(words.deafAdvice)).toBeVisible();
    await expectMark(page, "amber");
  },
);

test(
  "a lead that does not listen asks the person to write to it, whatever it holds",
  readToo,
  async ({ page }) => {
    await stand(page, "lead", [task]);
    await page.goto(tabUrl);
    await expect(header(page).getByText(words.deafAdvice)).toBeVisible();
    await expectMark(page, "amber");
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
      await whole(line.locator(".unread-mail-mark"));
      await expect(line.locator(".deaf-mark")).toBeHidden();
    }
  },
);

test.describe("the low header", () => {
  test.use({ viewport: { width: 800, height: 600 } });

  test(
    "the state under a mark begins where the mark does, as far from the edge as from the mark",
    { tag: "@webkit" },
    async ({ page }) => {
      await stand(page, "worker", [task]);
      await page.goto(tabUrl);
      const summary = page.locator(
        ".terminal-head[data-compact] .role-summary",
      );
      const state = summary.locator(":scope > .role-tab-state");
      await expect(state).toHaveText(words.state.waiting_input);
      await expect(mark(page)).toBeVisible();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      const [upper, lower, card] = await Promise.all(
        [mark(page), state, page.locator(".terminal-head[data-compact]")].map(
          async (each) => (await each.boundingBox())!,
        ),
      );
      const between = lower!.y - (upper!.y + upper!.height);
      const below = card!.y + card!.height - (lower!.y + lower!.height);
      // They do not fit beside each other here, so the state has its own line.
      expect(between).toBeGreaterThan(0);
      expect(Math.abs(lower!.x - upper!.x)).toBeLessThanOrEqual(1);
      expect(below).toBeGreaterThanOrEqual(between - 3);
      expect(below).toBeLessThanOrEqual(between + 3);
    },
  );
});
