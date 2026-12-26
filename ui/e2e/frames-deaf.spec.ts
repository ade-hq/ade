// ADE-933: whom it concerns that an agent does not listen for messages. For a
// worker with a task the core tells whoever gave it or the PM, so its mark is
// grey and asks nothing of the person. The core is the bridge of `control-core.ts`.
import { expect, test, type Page } from "@playwright/test";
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

async function stand(
  page: Page,
  set: Common_ControlSet,
  tasks: Common_TaskDetail[],
  terminal = deaf,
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

for (const [width, height, set, terminal, tasks, name] of [
  [800, 600, "worker", deaf, [task], "worker-task"],
  [800, 600, "worker", mine, [task], "worker-letter"],
  [800, 600, "lead", mine, [], "lead-letter"],
  [390, 844, "worker", deaf, [task], "worker-task"],
  [390, 844, "worker", deaf, [], "worker-no-task"],
  [1200, 900, "worker", deaf, [task], "worker-task"],
  [800, 900, "worker", deaf, [], "worker-no-task"],
  [390, 844, "worker", mine, [task], "worker-letter"],
  [1200, 900, "worker", mine, [task], "worker-letter"],
  [1440, 900, "worker", mine, [task], "worker-letter"],
] as const)
  test(`deaf ${name} ${width}`, async ({ page }, info) => {
    await page.setViewportSize({ width, height });
    await stand(page, set, [...tasks], terminal);
    await page.goto(tabUrl);
    await expect(mark(page)).toBeVisible();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    for (const each of [".role-tab-header", ".terminal-head", ".deaf-mark", ".unread-mail-mark", ".role-tab-state"]) {
      const box = await page.locator(each).filter({ visible: true }).first().boundingBox({ timeout: 500 }).catch(() => null);
      if (box) console.log(name, width, each, [box.x, box.y, box.width, box.height].map((n) => n.toFixed(1)).join(" "));
    }
    await page.screenshot({ path: info.outputPath(`tab-${name}-${width}.png`), animations: "disabled" });
    await page.goto(rosterUrl);
    if (set === "worker") await unfold(page);
    await expect(page.locator(".roster .agent-row").first()).toBeVisible();
    await page.screenshot({ path: info.outputPath(`agents-${name}-${width}.png`), animations: "disabled" });
  });
void [attention, expectMark, header];
