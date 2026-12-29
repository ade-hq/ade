import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_person_stopped_work,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  agentRole,
  agentTerminal,
  roles,
  teamId,
  teamProject,
  terminals,
  workerRole,
} from "./support/control-core";

type Request = {
  t: "req";
  id: number;
  op: string;
  op_id?: string;
  args: Record<string, unknown>;
};

type Bridge = {
  invoke: (command: string, args: unknown) => Promise<unknown>;
  transformCallback: (
    callback: (frame: unknown) => void,
    once?: boolean,
  ) => number;
};

type Fixture = {
  ADE_CONTROL_ROLE: (role: Common_AdapterRole) => void;
  ADE_CONTROL_TERMINAL: (terminal: Common_Terminal) => void;
  ADE_PERSON_STOP: {
    actions: Request[];
    dispatch: () => void;
  };
};

const team = [
  { id: workerRole, title: "Development", task: "ADE-20" },
  { id: agentRole, title: "Reviewer", task: "ADE-21" },
].map(({ id, title, task }, position) => {
  const tab = terminals[position]!;
  const role: Common_AdapterRole = {
    ...roles[1]!,
    control: {
      ...roles[1]!.control!,
      launch: {
        generation: tab.generation,
        state: "brief_running",
        evidence: "UserPromptSubmit",
        spawned_at: tab.created_at,
        at: roles[1]!.updated_at,
      },
    },
    id,
    title,
    key: title.toLowerCase(),
    terminal_id: tab.id,
    state: "waiting_input",
  };
  const terminal: Common_Terminal = {
    ...tab,
    project_id: teamId,
    title,
    title_user: title,
    position,
    agent: {
      ...tab.agent!,
      role_id: id,
      state: "waiting_input",
      session: {
        ...tab.agent!.session,
        verification: "verified",
        resumable: true,
      },
    },
  };
  return { role, terminal, task };
});

async function addPersonStopCore(page: Page) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: team.map(({ role }) => role),
    terminals: team.map(({ terminal }) => terminal),
  });
  await page.addInitScript((team) => {
    const fixture = window as unknown as Fixture;
    const desktop = window as unknown as { __TAURI_INTERNALS__: Bridge };
    const encoder = new TextEncoder();
    const decoder = new TextDecoder();
    const actions: Request[] = [];
    const replies = new Map<number, (result: object) => object>();
    let work: Common_person_stopped_work[] = [];
    function publish(member: (typeof team)[number], stopped: boolean) {
      const state = stopped ? "ended" : "waiting_input";
      const role: Common_AdapterRole = {
        ...member.role,
        state,
        control: {
          ...member.role.control!,
          launch: {
            generation: member.terminal.generation + (stopped ? 0 : 1),
            state: stopped ? "exited" : "spawned",
            spawned_at: member.terminal.created_at,
            at: member.role.updated_at,
          },
        },
      };
      const terminal: Common_Terminal = {
        ...member.terminal,
        state: stopped ? "exited" : "running",
        exit: stopped
          ? {
              status: { kind: "unknown" },
              reason: "exited",
              forced: false,
              at: role.updated_at,
            }
          : null,
        generation: member.terminal.generation + (stopped ? 0 : 1),
        agent: { ...member.terminal.agent!, state },
      };
      fixture.ADE_CONTROL_TERMINAL(terminal);
      member.role = role;
      fixture.ADE_CONTROL_ROLE(role);
      return { role, terminal };
    }
    function queue({ role, task }: (typeof team)[number]) {
      work = [...work, { project_id: role.project_id, role_id: role.id, task }];
    }
    fixture.ADE_PERSON_STOP = {
      actions,
      dispatch() {
        const reviewer = team[1]!;
        queue(reviewer);
        // Model the held-queue invalidation. No terminal or launch changed.
        fixture.ADE_CONTROL_ROLE(reviewer.role);
      },
    };

    // Extend the shared bridge only on this page. Let it frame replies and
    // events so request IDs and channel message indexes stay in its sequence.
    function wrap(base: Bridge): Bridge {
      return {
        ...base,
        transformCallback(callback, once) {
          return base.transformCallback((frame) => {
            const message = frame as { index: number; message?: Uint8Array };
            if (message.message?.[0] !== 0) return callback(frame);
            const reply = JSON.parse(
              decoder.decode(message.message.subarray(1)),
            ) as {
              t: string;
              id: number;
              ok: boolean;
              result: object;
            };
            const result = reply.t === "res" && replies.get(reply.id);
            if (!result) return callback(frame);
            replies.delete(reply.id);
            if (!reply.ok) return callback(frame);
            const payload = encoder.encode(
              JSON.stringify({ ...reply, result: result(reply.result) }),
            );
            const bytes = new Uint8Array(payload.length + 1);
            bytes.set(payload, 1);
            callback({ ...message, message: bytes });
          }, once);
        },
        async invoke(command, args) {
          if (command !== "core_send") return base.invoke(command, args);
          const req = JSON.parse(
            decoder.decode((args as Uint8Array).subarray(1)),
          ) as Request;
          if (req.t !== "req") return base.invoke(command, args);

          if (req.op === "role.list") {
            const { project_id } = req.args;
            const held_work = work.filter(
              (entry) => !project_id || entry.project_id === project_id,
            );
            replies.set(req.id, (result) => ({ ...result, held_work }));
            return base.invoke(command, args);
          }

          if (
            req.op !== "project.agents.stop_all" &&
            req.op !== "agent.relaunch" &&
            req.op !== "project.agents.start_all"
          )
            return base.invoke(command, args);

          actions.push(req);
          const projectId = team[0]!.role.project_id;
          let result: object = { held_projects: [], failures: [] };
          switch (req.op) {
            case "project.agents.stop_all":
              queue(team[0]!);
              for (const member of team) publish(member, true);
              result = {
                held_projects: [
                  { project_id: projectId, role_ids: [team[0]!.role.id] },
                ],
                failures: [],
              };
              break;
            case "agent.relaunch": {
              const member = team.find(
                ({ role }) => role.id === req.args.role_id,
              );
              if (!member) throw new Error("Unknown role");
              work = work.filter((entry) => entry.role_id !== member.role.id);
              result = publish(member, false);
              break;
            }
            case "project.agents.start_all": {
              const held = work;
              work = [];
              for (const member of team)
                if (held.some((entry) => entry.role_id === member.role.id))
                  publish(member, false);
              break;
            }
          }
          replies.set(req.id, () => result);
          const body = encoder.encode(
            JSON.stringify({ ...req, op: "role.list" }),
          );
          const bytes = new Uint8Array(body.length + 1);
          bytes.set(body, 1);
          return base.invoke(command, bytes);
        },
      };
    }

    // Playwright does not order separate init scripts.
    let bridge =
      desktop.__TAURI_INTERNALS__ && wrap(desktop.__TAURI_INTERNALS__);
    Object.defineProperty(desktop, "__TAURI_INTERNALS__", {
      configurable: true,
      get: () => bridge,
      set: (base: Bridge) => {
        bridge = wrap(base);
      },
    });
  }, team);
}

const copy = {
  en: {
    stopAll: "Stop all",
    yes: "Yes, stop all",
    unverified: "Launch not confirmed",
    overview: "Overview",
    waiting: "Stopped by you. Work is waiting: ADE-21",
    start: "Start",
    group: "You stopped: Development, Reviewer. Work is waiting for them.",
    one: "You stopped: Development. Work is waiting for it.",
    startAll: "Start all",
  },
  ru: {
    stopAll: "Остановить всех",
    yes: "Да, остановить всех",
    unverified: "Запуск не подтверждён",
    overview: "Обзор",
    waiting: "Остановлен вами. Ждёт работа: ADE-21",
    start: "Запустить",
    group: "Вы остановили: Development, Reviewer. Их ждёт работа.",
    one: "Вы остановили: Development. Агента ждёт работа.",
    startAll: "Запустить всех",
  },
} as const;

async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  subject: Locator,
) {
  const viewport = page.viewportSize()!;
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await subject.scrollIntoViewIfNeeded();
    await expect(subject).toBeVisible();
    if (width === 390) {
      const outside = await subject.evaluate((row) =>
        [row, ...row.querySelectorAll("button")]
          .filter((part) => {
            const box = part.getBoundingClientRect();
            return (
              box.left < 0 ||
              box.right > document.documentElement.clientWidth ||
              part.scrollWidth > part.clientWidth
            );
          })
          .map((part) => part.textContent),
      );
      expect(outside).toEqual([]);
    }
    const filename = `${name}-${width}.png`;
    const path = info.outputPath(filename);
    await shot(page, { path, animations: "disabled" });
    await info.attach(filename, { path, contentType: "image/png" });
  }
  await page.setViewportSize(viewport);
}

for (const language of ["ru", "en"] as const) {
  test(`a task dispatched after Stop all appears live and starts by role or project (${language})`, async ({
    page,
  }, info) => {
    const words = copy[language];
    const narrow = language === "ru";
    await page.setViewportSize(
      narrow ? { width: 390, height: 844 } : { width: 1440, height: 900 },
    );
    await page.addInitScript(
      (value) => localStorage.setItem("ade.ui.language.v1", value),
      language,
    );
    await addPersonStopCore(page);
    await page.goto(`/?project=${teamId}&tab=agents`);

    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    const openOverview = async () => {
      if (narrow) await page.locator(".topbar-menu").click();
      await page
        .getByRole("link", { name: words.overview, exact: true })
        .click();
      await expect(page.locator(".waiting-page")).toBeVisible();
    };
    const stopAll = button(words.stopAll);
    await expect(stopAll).toBeEnabled();
    await capture(page, info, `${language}-stop-all`, stopAll);
    await stopAll.click();
    const question = page.getByRole("group", {
      name: words.stopAll,
      exact: true,
    });
    await capture(page, info, language + "-stop-question", question);
    expect(
      await page.evaluate(
        () => (window as unknown as Fixture).ADE_PERSON_STOP.actions,
      ),
    ).toEqual([]);
    await question
      .getByRole("button", { name: words.yes, exact: true })
      .click();
    await expect(stopAll).toHaveCount(0);

    await page.locator(`[data-opener="roster:${agentTerminal}"]`).click();
    const reviewer = page.locator(
      `.terminal-tab[data-terminal="${agentTerminal}"]`,
    );
    await expect(reviewer).toHaveAttribute("aria-selected", "true");
    await expect(reviewer).toHaveAttribute("data-state", "exited");
    const banner = page
      .locator(".role-tab-limit")
      .filter({ hasText: words.waiting });
    const start = page.locator(".stopped-role").getByRole("button", {
      name: words.start,
      exact: true,
    });
    await expect(banner).toHaveCount(0);
    await page.evaluate(() =>
      (window as unknown as Fixture).ADE_PERSON_STOP.dispatch(),
    );
    await expect(banner).toBeVisible();
    await expect(page.getByText(words.unverified, { exact: true })).toHaveCount(
      0,
    );
    await expect(button(words.start)).toHaveCount(1);
    await expect(start).toBeEnabled();
    await capture(page, info, `${language}-held-role`, banner);

    const grouped = page
      .locator(".waiting-page .waiting-row")
      .filter({ has: button(words.startAll) });
    await openOverview();
    await expect(grouped).toHaveCount(1);
    await expect(
      grouped.getByText(teamProject.name, { exact: true }),
    ).toBeVisible();
    await expect(grouped.getByText(words.group, { exact: true })).toBeVisible();
    await capture(page, info, `${language}-grouped-waiting`, grouped);

    await page.goBack();
    // Back restores Terminals. Select Reviewer in the terminal strip.
    await reviewer.click();
    await expect(banner).toBeVisible();
    await expect(start).toBeEnabled();
    await start.click();
    await expect(reviewer).toHaveAttribute("data-state", "running");
    await expect(banner).toHaveCount(0);
    await capture(page, info, `${language}-role-started`, reviewer);

    await openOverview();
    await expect(grouped.getByText(words.one, { exact: true })).toBeVisible();
    await grouped
      .getByRole("button", { name: words.startAll, exact: true })
      .click();
    await expect(grouped).toHaveCount(0);
    await expect(page.getByText(words.one, { exact: true })).toHaveCount(0);
    await capture(
      page,
      info,
      `${language}-group-started`,
      page.locator("#section-title"),
    );

    const actions = await page.evaluate(
      () => (window as unknown as Fixture).ADE_PERSON_STOP.actions,
    );
    expect(actions.map(({ op, args }) => ({ op, args }))).toEqual([
      { op: "project.agents.stop_all", args: { project_id: teamId } },
      {
        op: "agent.relaunch",
        args: { role_id: agentRole, expect_generation: 1, session: "resume" },
      },
      { op: "project.agents.start_all", args: { project_id: teamId } },
    ]);
    expect(new Set(actions.map(({ op_id }) => op_id)).size).toBe(3);
    for (const { op_id } of actions) expect(op_id).toMatch(/^[0-9a-f-]{36}$/);
  });
}
