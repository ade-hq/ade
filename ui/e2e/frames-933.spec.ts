// Probe only: the frames of ADE-933 and the proposal of ADE-940. Not for main.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_ControlRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  changeTeam,
  roles,
  teamId,
  terminals,
} from "./support/control-core";
import { everythingWaits, nothingWaits } from "./support/waiting-core";

let ending: unknown;
test.describe.configure({ mode: "parallel" });

const id = (kind: number, n: number) =>
  `01a254bc-f780-7${String(kind).padStart(3, "0")}-8003-${String(n).padStart(12, "0")}`;
type State = NonNullable<Common_Terminal["agent"]>["state"];
interface Member {
  terminal: Common_Terminal;
  role: Common_AdapterRole;
}
const words = {
  ru: {
    dev: "Development", pm: "PM", lead: "Lead", design: "Design",
    maker: "Worker", reviewer: "Reviewer",
    long: "Исполнитель переноса расчёта комиссии платёжного шлюза в отдельную службу",
    task: "Проверка срока карты", under: "Под «Lead»:",
    steps: ["Bash: npm run check · 2 мин назад", "Edit: src/pay/card.ts · сейчас", "Read: docs/refunds.md · 14 мин назад", "Закончил ход · 1 ч назад"],
  },
  en: {
    dev: "Development", pm: "PM", lead: "Lead", design: "Design",
    maker: "Worker", reviewer: "Reviewer",
    long: "Worker moving the payment gateway's commission calculation into a separate service",
    task: "Card expiry check", under: "Under “Lead”:",
    steps: ["Bash: npm run check · 2 min ago", "Edit: src/pay/card.ts · now", "Read: docs/refunds.md · 14 min ago", "Finished its turn · 1 h ago"],
  },
} as const;
type Language = keyof typeof words;

function member(n: number, title: string, set: Common_ControlRole["set"], started_by: Common_ControlRole["started_by"], state: State, ended?: "exited" | "lost"): Member {
  const base = terminals[0]!;
  const role_id = id(933, n);
  const terminal: Common_Terminal = {
    ...base, id: id(934, n), title, title_user: title, position: n,
    ...(ended ? { state: ended, exit: { status: { kind: "unix_code", code: 0 }, reason: "exited", forced: false, at: ago(20) } } : {}),
    agent: { ...base.agent!, role_id, state: ended ? "ended" : state, state_since: ago(4), idle_confirmed_at: state === "waiting_input" ? ago(3) : null },
  };
  return {
    terminal,
    role: { ...roles[1]!, id: role_id, key: `role-${n}`, title, terminal_id: terminal.id, state, created_at: ago(200 - n), control: { set, started_by, keep: null, launch: null } },
  };
}

function team(language: Language, agents: number, orphan = false) {
  const text = words[language];
  const owner = { kind: "owner" } as const;
  const pm = member(1, text.pm, "pm", owner, "waiting_input");
  const lead = member(2, text.lead, "lead", { kind: "role", role_id: pm.role.id }, "running");
  const by = { kind: "role", role_id: lead.role.id } as const;
  const states: State[] = ["running", "running", "waiting_input", "running", "waiting_approval", "running", "running"];
  const made = Array.from({ length: agents }, (_, n) =>
    member(3 + n, n === 1 || n === 5 ? text.long : `${n % 3 === 2 ? text.reviewer : text.maker} ${n + 1}`, n % 3 === 2 ? "reviewer" : "worker", by, states[n % states.length]!, n === 3 ? "exited" : n === 7 ? "lost" : undefined));
  for (const [n, { terminal }] of made.entries())
    if (n % 3 !== 2) Object.assign(terminal, { worktree_id: id(936, n), cwd: `/projects/.worktrees/payments/pay-${7 + n}-cards` });
  return {
    first: [member(0, text.dev, "worker", owner, "running"), pm, lead, ...made, member(90, text.design, "worker", owner, "waiting_input")],
    next: member(3 + agents, `${text.maker} ${agents + 1}`, "worker", by, "running"),
    made,
  };
}

async function open(page: Page, language: Language, width: number, height: number, members: Member[], held: Member[]) {
  await page.setViewportSize({ width, height });
  await page.addInitScript((value) => localStorage.setItem("ade.ui.language.v1", value), language);
  const sample = everythingWaits().waiting.tasks[0]!;
  await addControlCore(page, {
    available: true, approvals: [], sessions: [], consents: [],
    terminals: members.map(({ terminal }) => terminal),
    roles: members.map(({ role }) => role),
    waiting: {
      ...nothingWaits().waiting,
      terminals: members.map(({ terminal }) => terminal),
      tasks: held.map(({ role }, n) => ({ ...sample, id: n ? id(937, n) : sample.id, key: `PAY-${7 + n}`, title: words[language].task, step: "work", holder: { ...sample.holder!, holder: { kind: "role", role_id: role.id }, purpose: "work" } })).map((task, n) => ({ ...task, ...(ending ? { id: id(937, n + 1) } : {}) })).concat(ending ? [ending as never] : []),
    } as never,
  });
  await page.goto(`/?project=${teamId}&tab=agents`);
  await expect(page.locator(".row-fold").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

async function frame(page: Page, info: TestInfo, name: string) {
  await page.waitForTimeout(250);
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  if (wide > 0) console.log(`SIDEWAYS ${name} ${wide}`);
  const heights = await page.locator(".roster-branch .roster-item").evaluateAll((all) => [...new Set(all.map((each) => each.getBoundingClientRect().height.toFixed(1)))]);
  const main = await page.locator(".roster-table > .roster > .roster-item").evaluateAll((all) => [...new Set(all.map((each) => each.getBoundingClientRect().height.toFixed(1)))]);
  console.log(`MAIN ${name} ${main.join(" ")}`);
  const cut = await page.locator(".row-fold, .row-fold *, .roster-branch .agent-row, .roster-branch .agent-row *").evaluateAll((all) => [...new Set(all.filter((each) => {
    const style = getComputedStyle(each);
    return each instanceof HTMLElement && !each.closest(".visually-hidden") && style.display !== "inline" && style.display !== "contents" && each.scrollWidth > each.clientWidth + 1 && style.textOverflow !== "ellipsis";
  }).map((each) => `${each.className || each.tagName}:${(each.textContent ?? "").trim().slice(0, 40)}:${each.scrollWidth}>${each.clientWidth}`))]);
  if (cut.length) console.log(`CUT ${name} ${cut.join(" | ")}`);
  if (heights.length) console.log(`HEIGHTS ${name} ${heights.join(" ")}`);
  await shot(page, { path: info.outputPath(`${name}.png`), animations: "disabled" });
}

for (const language of ["ru", "en"] as const)
  for (const [width, height, tall] of [[390, 844, 2300], [800, 600, 1500], [1024, 768, 1300], [1200, 900, 1300], [1440, 900, 1300]] as const) {
    const at = `${language}-${width}`;
    test(`frames ${at}`, async ({ page }, info) => {
      const { first, next, made } = team(language, 4);
      await open(page, language, width, height, first, made.slice(0, 2));
      await frame(page, info, `${at}-1-folded`);
      await page.setViewportSize({ width, height: tall });
      await page.locator(".row-fold-toggle").click();
      await frame(page, info, `${at}-2-open-before`);
      await changeTeam(page, { terminal: next.terminal });
      await changeTeam(page, { role: next.role });
      await expect(page.locator(`[data-opener="roster:${next.terminal.id}"]`)).toBeVisible();
      await frame(page, info, `${at}-3-open-after`);
      await changeTeam(page, { roleGone: made[2]!.role.id });
      await changeTeam(page, { terminalGone: made[2]!.terminal.id });
      await frame(page, info, `${at}-4-one-removed`);
    });
  }

for (const language of ["ru", "en"] as const)
  for (const [width, height, count, tall] of [[390, 844, 9, 1700], [800, 600, 9, 1300], [1200, 900, 9, 1300], [1440, 900, 9, 1300], [390, 844, 30, 3600], [1200, 900, 30, 2600]] as const)
    test(`many ${language} ${width} ${count}`, async ({ page }, info) => {
      const { first, made } = team(language, count);
      await open(page, language, width, height, first, made.slice(0, 2));
      await frame(page, info, `${language}-${width}-n${count}-folded`);
      await page.locator(".row-fold-toggle").click();
      await frame(page, info, `${language}-${width}-n${count}-open`);
      await page.setViewportSize({ width, height: tall });
      await frame(page, info, `${language}-${width}-n${count}-open-tall`);
    });

for (const [language, width, tall] of [["ru", 390, 2600], ["ru", 800, 1700], ["ru", 1200, 1400], ["ru", 1440, 1200], ["en", 1440, 1200]] as const)
  test(`proposal ${language} ${width}`, async ({ page }, info) => {
    const { first, made } = team(language, 4);
    await open(page, language, width, tall, first, made.slice(0, 2));
    await page.locator(".row-fold-toggle").click();
    await page.evaluate((steps) => {
      [...document.querySelectorAll<HTMLElement>(".roster-branch .roster-item")].forEach((item, n) => {
        const line = document.createElement("span");
        line.textContent = steps[n % steps.length]!;
        const more = item.querySelector<HTMLElement>(".agent-row-more")!;
        line.style.cssText = "margin:0;margin-inline-start:auto;overflow:hidden;text-overflow:ellipsis;white-space:nowrap";
        more.append(line);
      });
    }, [...words[language].steps]);
    await frame(page, info, `${language}-${width}-940-proposal`);
  });

for (const language of ["ru", "en"] as const)
  for (const [width, height] of [[390, 844], [800, 600], [1200, 900], [1440, 900]] as const)
    test(`after the press ${language} ${width}`, async ({ page }, info) => {
      const { first, made } = team(language, 9);
      await open(page, language, width, height, first, made.slice(0, 2));
      await page.locator(".row-fold-attention").click();
      await expect(page.locator(`[data-opener="roster:${made[4]!.terminal.id}"]`)).toBeFocused();
      await frame(page, info, `${language}-${width}-n9-after-press`);
    });

for (const [width, height] of [[390, 1700], [800, 1300], [1200, 1300], [1440, 1300]] as const)
  test(`acceptance ru ${width}`, async ({ page }, info) => {
    const { first, made } = team("ru", 9);
    const over = made[3]!;
    Object.assign(made[6]!.terminal, { background: { kind: "command", since: new Date(Date.now() - 12 * 60_000).toISOString() } });
    Object.assign(made[6]!.terminal.agent!, { state: "waiting_input", idle_confirmed_at: ago(12) });
    Object.assign(made[5]!.terminal, { unread_mail: true });
    const sample = everythingWaits().waiting.tasks[0]!;
    const holder = { kind: "role", role_id: over.role.id } as const;
    const open9 = { ...sample, key: "PAY-10", title: words.ru.task, step: "worker", status: "waiting", holder: { holder, purpose: "work", assignment_id: id(938, 1) },
      assignments: [{ id: id(938, 1), task_id: sample.id, parent_id: null, holder, purpose: "work", attempt: 1, by: { kind: "owner" }, note: null, subject: null, continues: null, same_maker_id: null, state: "open", end: null, worker_ended: { reason: "exited", evidence: "process_exit", at: ago(20) }, generations: [], started_at: ago(60) }] };
    ending = open9;
    await open(page, "ru", width, height, first, made.slice(0, 2));
    await page.locator(".row-fold-toggle").click();
    await expect(page.locator(".roster-branch .roster-task-ended")).toBeVisible();
    await frame(page, info, `ru-${width}-acceptance`);
  });
