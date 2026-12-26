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
    dev: "Разработка", pm: "ПМ", lead: "Лид", design: "Дизайн",
    maker: "Исполнитель", reviewer: "Ревьюер",
    long: "Исполнитель переноса расчёта комиссии платёжного шлюза в отдельную службу",
    task: "Проверка срока карты", under: "Под «Лид»:",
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

function team(language: Language, agents: number) {
  const text = words[language];
  const owner = { kind: "owner" } as const;
  const pm = member(1, text.pm, "pm", owner, "waiting_input");
  const lead = member(2, text.lead, "lead", { kind: "role", role_id: pm.role.id }, "running");
  const by = { kind: "role", role_id: lead.role.id } as const;
  const states: State[] = ["running", "running", "waiting_input", "running", "waiting_approval", "running", "running"];
  const made = Array.from({ length: agents }, (_, n) =>
    member(3 + n, n === 1 ? text.long : `${n % 3 === 2 ? text.reviewer : text.maker} ${n + 1}`, n % 3 === 2 ? "reviewer" : "worker", by, states[n % states.length]!, n === 3 ? "exited" : n === 7 ? "lost" : undefined));
  return {
    first: [member(0, text.dev, "worker", owner, "running"), pm, lead, ...made, member(90, text.design, "worker", owner, "waiting_input")],
    next: member(3 + agents, `${text.maker} ${agents + 1}`, "worker", by, "running"),
    made,
  };
}

async function open(page: Page, language: Language, width: number, height: number, members: Member[], held: Member | undefined) {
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
      tasks: held ? [{ ...sample, title: words[language].task, step: "work", holder: { ...sample.holder!, holder: { kind: "role", role_id: held.role.id }, purpose: "work" } }] : [],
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
  if (heights.length) console.log(`HEIGHTS ${name} ${heights.join(" ")}`);
  await shot(page, { path: info.outputPath(`${name}.png`), animations: "disabled" });
}

for (const language of ["ru", "en"] as const)
  for (const [width, height, tall] of [[390, 844, 2300], [800, 600, 1500], [1024, 768, 1300], [1200, 900, 1300], [1440, 900, 1300]] as const) {
    const at = `${language}-${width}`;
    test(`frames ${at}`, async ({ page }, info) => {
      const { first, next, made } = team(language, 4);
      await open(page, language, width, height, first, made[0]);
      await frame(page, info, `${at}-1-folded`);
      await page.setViewportSize({ width, height: tall });
      await page.getByRole("button", { name: words[language].under }).click();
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

for (const [width, tall, count] of [[390, 3200, 9], [800, 1900, 9], [1200, 1500, 9], [390, 8000, 30], [800, 5200, 30], [1200, 3600, 30]] as const)
  test(`many ${width} ${count}`, async ({ page }, info) => {
    const { first, made } = team("ru", count);
    await open(page, "ru", width, width === 390 ? 844 : width === 800 ? 600 : 900, first, made[0]);
    if (count === 30) await frame(page, info, `ru-${width}-n${count}-folded`);
    await page.setViewportSize({ width, height: tall });
    await page.getByRole("button", { name: words.ru.under }).click();
    await frame(page, info, `ru-${width}-n${count}-open`);
  });

for (const [language, width, tall] of [["ru", 390, 2600], ["ru", 800, 1700], ["ru", 1200, 1400], ["ru", 1440, 1200], ["en", 1440, 1200]] as const)
  test(`proposal ${language} ${width}`, async ({ page }, info) => {
    const { first, made } = team(language, 4);
    await open(page, language, width, tall, first, made[0]);
    await page.getByRole("button", { name: words[language].under }).click();
    await page.evaluate((steps) => {
      [...document.querySelectorAll<HTMLElement>(".roster-branch .roster-item")].forEach((item, n) => {
        const line = document.createElement("p");
        line.textContent = steps[n % steps.length]!;
        const slot = item.querySelector<HTMLElement>(".roster-slot")!;
        const wide = innerWidth >= 1440;
        const pad = getComputedStyle(slot);
        line.style.cssText = `margin:0;height:1.5rem;line-height:1.5rem;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--text-muted);font-size:var(--text-sm);${wide ? "margin-inline-start:auto" : `padding-inline:${pad.paddingInlineStart} ${pad.paddingInlineEnd}`}`;
        if (wide) slot.append(line);
        else slot.after(line);
      });
    }, [...words[language].steps]);
    await frame(page, info, `${language}-${width}-940-proposal`);
  });
