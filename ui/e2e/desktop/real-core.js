// The desktop e2e scenario (scripts/desktop-e2e.sh). The e2e build of the
// window evaluates this file after the interface reports ready; it drives the
// real window against a test core with two scratch repositories, alpha and
// beta, and reports each check through the e2e commands. Wide windows run the
// whole scenario; a smaller window, on the same core afterwards, checks
// and photographs the list, the page and the Worktree tab. The last run
// (`ADE_E2E_LAN`) turns on browser access on the home network and pairs a
// second browser through notes in the output directory. The first failed
// check ends the run at once: every wait is bounded, and later checks depend
// on earlier ones, so going on would only add time.
//
// The script starts each window with a system locale and no saved language
// choice: LANG=ru_RU.UTF-8 for the Russian scenario, LANG=th_TH.UTF-8 with
// ADE_E2E_LANGUAGE = "en" prepended for a short English run, and Russian
// LC_MESSAGES with an English LC_CTYPE and ADE_E2E_MESSAGES = true prepended
// for a short Russian run (ADE-19). The header's window buttons
// and drags reach the window through window_action, which this e2e build
// records once the window call returned (e2e_window_actions).
(async () => {
  const internals = window.__TAURI_INTERNALS__;
  const call = (command, args) => internals.invoke(command, args);
  const log = (line) => call("e2e_log", { line });
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  let failures = 0;
  /** Thrown by a failed check to end the scenario. */
  class Stop extends Error {}

  const all = (selector, scope = document) => [
    ...scope.querySelectorAll(selector),
  ];
  const shown = (element) =>
    element instanceof Element && element.getClientRects().length > 0;
  const text = (element) => element?.textContent?.trim() ?? "";
  const button = (label, scope = document) =>
    all("button", scope).find(
      (element) =>
        shown(element) &&
        (text(element) === label ||
          element.getAttribute("aria-label") === label),
    );

  async function until(label, probe, timeout = 15_000) {
    const end = Date.now() + timeout;
    for (;;) {
      const value = probe();
      if (value) return value;
      if (Date.now() > end) throw new Error(`timed out waiting for ${label}`);
      await sleep(100);
    }
  }

  function fill(input, value) {
    const setter = Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    ).set;
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  }

  async function press(label, scope) {
    const target = await until(`button «${label}»`, () => {
      const found = button(label, scope);
      return found &&
        !found.disabled &&
        found.getAttribute("aria-disabled") !== "true"
        ? found
        : null;
    });
    target.click();
  }

  async function check(name, body) {
    try {
      await body();
      await log(`pass ${name}`);
    } catch (error) {
      failures += 1;
      await log(`fail ${name}: ${error?.message ?? error}`);
      throw new Stop(name);
    }
  }

  /** A screenshot; a failed capture is a failure but does not end the run. */
  async function shot(name) {
    try {
      await document.fonts.ready;
      await new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
      await sleep(400);
      const taken = await call("e2e_shot", { name });
      await log(
        taken
          ? `pass screenshot ${name}`
          : `screenshot ${name} skipped: no display capture`,
      );
    } catch (error) {
      failures += 1;
      await log(`fail screenshot ${name}: ${error?.message ?? error}`);
    }
  }

  const railNames = () =>
    all("#projects .project-item")
      .filter(shown)
      .map((item) => text(item.querySelector(".project-item-name")))
      .sort();
  const candidates = () =>
    all(".first-run .candidate")
      .filter(shown)
      .map((item) => item.dataset.repository)
      .sort();
  const worktreeTab = () =>
    all('[role="tab"]').find((tab) => text(tab) === "Worktree");
  const worktreePanel = () =>
    document.getElementById(worktreeTab()?.getAttribute("aria-controls"));
  const worktreeRow = (task) =>
    worktreePanel()?.querySelector(
      `li.core-worktree[data-task="${CSS.escape(task)}"]`,
    ) ?? null;
  const createForm = () => worktreePanel()?.querySelector("form.core-form");
  const pathRow = (end) =>
    all("li.core-worktree", worktreePanel() ?? document).find((row) =>
      row.dataset.path?.endsWith(end),
    ) ?? null;
  /** The worktree count the rail's row and the project header put in words. */
  const railCount = (name) =>
    text(
      all("#projects .project-item")
        .find((item) => text(item.querySelector(".project-item-name")) === name)
        ?.querySelector(".project-item-counts .visually-hidden"),
    );
  const headerKind = () => text(document.querySelector(".project-head-kind"));
  async function counted(label, words, rail = true) {
    await until(label, () =>
      (!rail || railCount("alpha").includes(words)) &&
      headerKind().includes(words)
        ? true
        : null,
    );
  }

  async function live() {
    await until(
      "the core connection",
      () =>
        shown(document.getElementById("projects")) &&
        !document.querySelector("[data-core]"),
      30_000,
    );
  }

  async function sandboxProject(width) {
    await check(`sandbox lifecycle at ${width}px`, async () => {
      await press("Создать песочницу", document.getElementById("projects"));
      const group = await until("working sandbox roles", () => {
        const found = document.querySelector('[aria-label="Роли песочницы"]');
        const tabs = all("button", found ?? document)
          .filter(shown)
          .map(text);
        const expected = ["PM", "Lead", "Worker 1", "Worker 2", "Reviewer"];
        return found &&
          tabs.length === expected.length &&
          expected.every((role) => tabs.includes(`${role} · Работает`))
          ? found
          : null;
      });
      if (text(document.getElementById("project-title")) !== "Песочница ADE")
        throw new Error("the Worktree tab is not in the sandbox project");
      group.scrollIntoView({ block: "nearest" });
      await shot(`sandbox-${width}`);
      const overview = await projectPanel("Обзор");
      await press(
        "Открыть терминал",
        overview.querySelector('[data-block="pm"]'),
      );
      await until("the sandbox PM terminal is visible from Overview", () => {
        const tab = terminalsTab();
        if (tab?.getAttribute("aria-selected") !== "true") return false;
        const panel = document.getElementById(
          tab.getAttribute("aria-controls"),
        );
        return shown(panel?.querySelector(".terminal-screen"));
      });
      const page = document.querySelector(".project-page");
      await press("Настройки", page);
      await press("Удалить песочницу", page);
      const confirmation = page.querySelector(
        '.core-confirm[aria-label="Удалить песочницу"]',
      );
      const wording = text(confirmation);
      await press("Да, удалить песочницу", confirmation);
      await until(
        "sandbox leaves the Projects list",
        () =>
          shown(document.getElementById("projects")) &&
          !all("#projects .project-item-name").some(
            (name) => text(name) === "Песочница ADE",
          ),
      );
      if (
        !wording.includes("/ade-sandbox") ||
        !wording.includes("рабочими копиями")
      )
        throw new Error(
          `missing sandbox path or worktrees in confirmation: ${wording}`,
        );
    });
  }

  /**
   * ADE-171 (tasks.md S3-T6): the task path on a real core, at 1440 and 800.
   * scripts/desktop-e2e.sh gives this run its own core, where alpha is in
   * team mode with a PM and a lead (the stand-in of
   * ui/e2e-phone/fake-claude.mjs). For each step the window asks for, the
   * harness types the step's `ade` commands into the roles' tabs; the window
   * sees each step arrive without a reload, answers the PM's question in
   * «Ждёт вас», reloads in the middle and follows the task to its merge. The
   * wide run starts on an empty journal: the board shows its empty text and
   * no demo task.
   */
  const tasksMark = "ade-e2e-tasks";
  const taskQuestion = "Спрашивать ли подтверждение перед сбросом?";
  const taskAnswer = "Нет, сбрасывать сразу";
  const taskPlan = (width) =>
    width !== 1440
      ? { key: "ALPHA-2", title: "Сброс счётчика на телефоне" }
      : { key: "ALPHA-1", title: "Кнопка сброса счётчика" };

  /** One step by the harness; what it reports after «ok». */
  async function taskStep(width, step, data = {}) {
    await call("e2e_note", {
      name: `tasks-${width}-step-${step}`,
      text: JSON.stringify(data),
    });
    const outcome = (
      await call("e2e_wait", {
        name: `tasks-${width}-done-${step}`,
        timeoutMs: 90_000,
      })
    ).trim();
    if (!outcome.startsWith("ok"))
      throw new Error(`the harness, step ${step}: ${outcome}`);
    return outcome.slice(2).trim();
  }

  async function projectPanel(name) {
    const tab = await until(`the ${name} tab`, () =>
      all(".project-tab").find((item) => shown(item) && text(item) === name),
    );
    tab.click();
    return until(`the ${name} panel`, () => {
      const panel = document.getElementById(tab.getAttribute("aria-controls"));
      return shown(panel) ? panel : null;
    });
  }

  const taskRow = (key) =>
    all("[data-board-card]").find(
      (row) => shown(row) && text(row.querySelector(".task-id")) === key,
    );
  const rowMeta = (key) =>
    text(taskRow(key)?.querySelector(".board-card-state"));

  /** As `live`, for a window started on a row: «Обзор» has no project list. */
  async function liveOnRow() {
    await until(
      "the core connection",
      () =>
        shown(document.querySelector(".waiting-page")) &&
        !document.querySelector("[data-core]"),
      30_000,
    );
  }

  // ADE-452: the task core's own notices, pressed as the desktop reports a
  // press. Whether the desktop then lets the window forward is not shown
  // here: this display has one window and no other in front of it.
  async function noticePresses(mode) {
    const waitingRow = (id) =>
      document.querySelector(`[data-waiting="${CSS.escape(id)}"]`);
    const opened = (id) =>
      until(`the row ${id} open and focused`, () => {
        const row = waitingRow(id);
        const opener = row?.querySelector("button");
        return shown(row) &&
          opener.getAttribute("aria-expanded") === "true" &&
          document.activeElement === opener
          ? row
          : null;
      });
    const ids = async () =>
      JSON.parse(
        await call("e2e_wait", { name: "notices-rows", timeoutMs: 60_000 }),
      );
    if (mode === "start") {
      const [first, second] = await ids();
      await check("a window started on a row opens it", async () => {
        await opened(first);
        const other = waitingRow(second)?.querySelector("button");
        if (other?.getAttribute("aria-expanded") !== "false")
          throw new Error("the other question is not there closed");
      });
      await shot("notice-start");
      return;
    }
    // The notice of an agent in a tab without a role offers no press, and no
    // role of this core waits or ends a turn here.
    const pressable = async (count) => {
      const end = Date.now() + 60_000;
      for (;;) {
        const notices = (await call("e2e_notices")).filter(
          ({ actions }) => actions[0] === "default" && actions[1],
        );
        if (notices.length >= count) return notices;
        if (Date.now() > end)
          throw new Error(`${notices.length} of ${count} notices came`);
        await sleep(200);
      }
    };
    await call("e2e_notices_start");
    await call("e2e_note", { name: "notices-service", text: "" });
    await check("a press on each notice opens its own row", async () => {
      await pressable(1);
      await call("e2e_note", { name: "notices-first", text: "" });
      const [first, second] = await pressable(2);
      const [firstRow, secondRow] = await ids();
      await call("e2e_press_notice", { id: second.id, token: "ade-e2e" });
      await opened(secondRow);
      if (
        waitingRow(firstRow)
          ?.querySelector("button")
          ?.getAttribute("aria-expanded") !== "false"
      )
        throw new Error("the other question is not there closed");
      await call("e2e_press_notice", { id: first.id, token: null });
      await opened(firstRow);
    });
    await shot("notice-row");
  }

  async function overviewTeam(width) {
    await enableTerminalScreenReader();
    await openProject("Overview team");
    const panel = await projectPanel("Обзор");
    const pm = () => panel.querySelector(".ov-pm-body");
    await check(
      `Overview shows the live PM and the three roles at ${width}px`,
      async () => {
        await until("the PM after its start", () =>
          text(pm()?.querySelector(".ov-pm-state")).includes("Свободен"),
        );
        const model = pm()?.querySelector(".ov-picker-value");
        if (
          text(model) !== "Claude Opus 4.8" ||
          model.scrollWidth > model.clientWidth + 1
        )
          throw new Error(`PM model is missing or clipped: ${text(model)}`);
        if (
          model.title !== "claude-opus-4-8" ||
          model.getAttribute("aria-description") !== "claude-opus-4-8"
        )
          throw new Error("the PM model does not expose its raw ID");
        if (
          !text(panel.querySelector('[data-block="pm"]')).includes("Команда 3")
        )
          throw new Error("the PM card does not count three roles");
        // A finished turn waits for nobody (docs/contracts/waiting.md).
        const waiting = panel.querySelector('[data-block="waiting"]');
        await until("the card «Ждёт вас» with nothing in it", () => {
          const card = waiting?.querySelector(".ov-waiting");
          return shown(card) && text(card).includes("Ничего не ждёт");
        });
        if (
          waiting.querySelector(".ov-waiting-row") ||
          button("Открыть терминал", waiting)
        )
          throw new Error("the PM's finished turn has a row in «Ждёт вас»");
      },
    );
    await check(
      `Overview rows stay at content height at ${width}px`,
      async () => {
        await document.fonts.ready;
        const grid = panel.querySelector(".ov-grid");
        const gap = parseFloat(getComputedStyle(grid).rowGap);
        const rows = new Map();
        for (const cell of grid.children) {
          const box = cell.getBoundingClientRect();
          const top = Math.round(box.top);
          rows.set(top, Math.max(rows.get(top) ?? 0, box.bottom));
        }
        const ordered = [...rows].sort(([a], [b]) => a - b);
        for (const [index, [, bottom]] of ordered.entries()) {
          const next = ordered[index + 1];
          if (next && next[0] - bottom - gap > 1)
            throw new Error(
              `${Math.round(next[0] - bottom)}px gap between Overview rows`,
            );
        }
      },
    );
    await shot(`ade-178-overview-${width}`);
    await check(`the PM card opens the same roster at ${width}px`, async () => {
      panel.querySelector('[data-block="pm"] .ov-link').click();
      const roster = await until("three roster rows", () => {
        const rows = all(".roster-table[data-live] .agent-row").filter(shown);
        return rows.length === 3 ? rows : null;
      });
      const [started, ...planned] = roster;
      if (
        !text(started).includes("Свободен") ||
        !text(started.querySelector(".agent-row-identity")).includes(
          "Запустили вы",
        )
      )
        throw new Error(
          "the PM row does not show its state and starter together",
        );
      for (const [key, note] of [
        ["lead", "Для Codex нет аккаунта"],
        ["design", "Для Qwen Code нет аккаунта"],
      ]) {
        await until(`${key}'s missing account and add button`, () => {
          const row = document.querySelector(
            `.roster-table[data-live] .agent-row[data-role-key="${key}"]`,
          );
          const words = text(row);
          return (
            shown(row) &&
            row.dataset.state === "never_started" &&
            words.includes(note) &&
            button("Добавить аккаунт", row) &&
            !words.includes("Выберем при запуске")
          );
        });
      }
      await document.fonts.ready;
      const models = [
        ["Claude Opus 4.8", "claude-opus-4-8", started],
        [
          "Codex · GPT-6.2 Sol",
          "gpt-6.2-sol",
          planned.find((row) => row.dataset.roleKey === "lead"),
        ],
        [
          "Qwen3-Coder-Plus",
          "qwen3-coder-plus",
          planned.find((row) => row.dataset.roleKey === "design"),
        ],
      ];
      for (const [name, id, row] of models) {
        const model = row?.querySelector(".agent-row-model");
        if (
          !shown(model) ||
          text(model) !== name ||
          model.title !== id ||
          model.getAttribute("aria-description") !== id
        )
          throw new Error(
            `Roster model ${id} displays as ${text(model)} or lacks its raw ID`,
          );
        if (width === 1440 && model.scrollWidth > model.clientWidth + 1)
          throw new Error(`Roster model clips at ${width}px: ${name}`);
      }
      if (width === 1440) {
        const folder = started.querySelector(".agent-row-task");
        if (
          !shown(folder) ||
          text(folder) !== "overview-team" ||
          folder.scrollWidth > folder.clientWidth + 1
        )
          throw new Error(
            `Roster folder is missing or clipped: ${text(folder)}`,
          );
      }
    });
    await shot(`ade-178-agents-${width}`);
    await check(`the PM card opens its terminal at ${width}px`, async () => {
      await projectPanel("Обзор");
      await press("Диалог", panel.querySelector('[data-block="pm"]'));
      await until(
        "the PM card selects the Terminals tab",
        () => terminalsTab()?.getAttribute("aria-selected") === "true",
      );
      const views = await until("the PM role view switch", () =>
        terminalPanel().querySelector(".terminal-head .role-views"),
      );
      await press("Терминал", views);
      await until("the PM's terminal on screen", () =>
        shown(terminalPanel()?.querySelector(".terminal-screen")),
      );
      await shellOutput("Trust this folder?");
    });
    if (globalThis.ADE_E2E_TASKS)
      await check(
        `the Overview PM sends a model through its status line at ${width}px`,
        async () => {
          command(await shellInput(), "ade1145-report-overview-model");
          await shellOutput("ADE1145 status line sent");
        },
      );
    // The Projects section link keeps the selected project open. Go back to
    // the list before the task path tries to open alpha on a phone.
    history.back();
    await until(
      "the Projects list after checking Overview",
      () =>
        document.querySelector('.workspace[data-view="list"]') &&
        railNames().includes("Overview team"),
    );
    await globalRoster(width);
  }

  /**
   * ADE-182: «Агенты» in the rail lists the roles of the task core's two
   * teams, alpha and Overview team, and gives quiet, a registered project
   * without roles, its one line; a role's row opens its project's «Агенты»
   * on that role. Starts and ends on the Projects list.
   */
  async function globalRoster(width) {
    await open("agents");
    const roster = await until("the roster of every project", () => {
      const found = document.querySelector(
        '.section-page[data-section="agents"] .global-roster',
      );
      return shown(found) ? found : null;
    });
    const nameOf = (row) => text(row.querySelector(".agent-row-name"));
    const rowsOf = (name) => {
      const group = all(".global-roster-group", roster).find(
        (item) => shown(item) && text(item.querySelector("h3")) === name,
      );
      return group ? all("a.agent-row", group).filter(shown) : [];
    };
    if (globalThis.ADE_E2E_TASKS)
      await check(
        `the common roster receives the Overview PM's model at ${width}px`,
        async () => {
          await until("the Overview PM's model", () => {
            const model = rowsOf("Overview team")
              .find((row) => nameOf(row) === "ПМ")
              ?.querySelector(".agent-row-model");
            return (
              shown(model) &&
              model.title === "claude-opus-4-8" &&
              text(model) === "Claude Opus 4.8"
            );
          });
        },
      );
    await check(
      `«Агенты» lists both teams' roles and quiet's line at ${width}px`,
      async () => {
        const team = await until("Overview team's three roles", () => {
          const found = rowsOf("Overview team");
          return found.length === 3 ? found : null;
        });
        const alpha = await until("alpha's PM and lead", () => {
          const found = rowsOf("alpha");
          const names = found.map(nameOf);
          return names.includes("ПМ") && names.includes("Лид") ? found : null;
        });
        for (const [name, model, id] of [
          ["ПМ", "Claude Opus 4.8", "claude-opus-4-8"],
          ["Разработка", "Codex · GPT-6.2 Sol", "gpt-6.2-sol"],
          ["Дизайн", "Qwen3-Coder-Plus", "qwen3-coder-plus"],
        ]) {
          const cell = team
            .find((row) => nameOf(row) === name)
            ?.querySelector(".agent-row-model");
          if (!shown(cell) || text(cell) !== model || cell.title !== id)
            throw new Error(
              `${name} shows ${text(cell)} (${cell?.title}), not ${model} (${id})`,
            );
        }
        const design = team.find((row) => nameOf(row) === "Дизайн");
        if (
          text(design.querySelector(".agent-row-state")) !== "Ждёт запуска" ||
          text(design.querySelector(".agent-row-account")) !==
            "Выберем при запуске"
        )
          throw new Error("Дизайн does not wait for its first start");
        // quiet has no roles: one line in the list of projects without
        // roles, and no group of its own.
        const quiet = await until(
          "quiet's line without roles",
          () =>
            all(".global-roster-teamless li", roster).find(
              (item) => shown(item) && item.dataset.project === "quiet",
            ) ?? null,
        );
        const parts = all("span", quiet).filter(shown);
        const tops = parts.map((part) => part.getBoundingClientRect().top);
        if (
          !text(quiet).endsWith("Агент не запущен") ||
          parts.length !== 2 ||
          Math.max(...tops) - Math.min(...tops) > 6
        )
          throw new Error(`quiet's line reads «${text(quiet)}»`);
        const listed = all(".global-roster-teamless li", roster).map(
          (item) => item.dataset.project,
        );
        if (listed.includes("alpha") || listed.includes("overview-team"))
          throw new Error(`a team is listed without roles: ${listed}`);
        if (
          all(".global-roster-group", roster).some(
            (item) => item.dataset.project === "quiet",
          )
        )
          throw new Error("quiet has a group of its own");
        if (width >= 1440) {
          await document.fonts.ready;
          for (const row of [...team, ...alpha]) {
            const name = row.querySelector(".agent-row-name");
            if (name?.getAttribute("title") !== nameOf(row))
              throw new Error(`the full name of ${nameOf(row)} is unavailable`);
            const tops = all(
              ".agent-row-name, .agent-row-model, .agent-row-account, .agent-row-state, .agent-row-task",
              row,
            ).map((cell) => cell.getBoundingClientRect().top);
            if (tops.length !== 5 || Math.max(...tops) - Math.min(...tops) > 6)
              throw new Error(`the row of ${nameOf(row)} is not one line`);
          }
        }
      },
    );
    await shot(`ade-182-agents-${width}`);
    await check(
      `a role's row opens its project's «Агенты» at ${width}px`,
      async () => {
        rowsOf("Overview team")
          .find((row) => nameOf(row) === "Дизайн")
          .click();
        // ADE-809: Qwen Code has no account here, so the row's card says so and takes the focus.
        const card = await until("Дизайн's card in focus", () => {
          const active = document.activeElement;
          return active?.matches(
            '[data-role-key="design"] .saved-role-start[data-waiting-start]',
          ) && shown(active)
            ? active
            : null;
        });
        await until(
          "the way to an account in Дизайн's card",
          () =>
            text(card).includes("Для Qwen Code нет аккаунта") &&
            button("Добавить аккаунт", card),
        );
        // On the screen, not only in the page: a phone scrolls to it.
        await until("Дизайн's card on the screen", () => {
          const box = card.getBoundingClientRect();
          return document.activeElement === card &&
            box.top >= 0 &&
            box.bottom <= innerHeight
            ? true
            : null;
        });
        const tab = all(".project-tab").find(
          (item) => shown(item) && text(item) === "Агенты",
        );
        if (tab?.getAttribute("aria-selected") !== "true")
          throw new Error("the project's «Агенты» tab is not selected");
        if (new URLSearchParams(location.search).has("role"))
          throw new Error("the address still names the role");
      },
    );
    await shot(`ade-182-agents-role-${width}`);
    history.back();
    await until("«Агенты» after the role's page", () =>
      shown(document.querySelector('.section-page[data-section="agents"]')),
    );
    history.back();
    await until(
      "the Projects list after «Агенты»",
      () =>
        document.querySelector('.workspace[data-view="list"]') &&
        railNames().includes("Overview team"),
    );
  }

  const taskView = () => {
    const view = document.querySelector(".task-detail");
    return shown(view) ? view : null;
  };
  /** A part of the open task, unfolded on a phone. */
  function taskPart(name) {
    const part = taskView()?.querySelector(`[data-part="${name}"]`);
    const toggle = part?.querySelector(".task-part-toggle");
    if (toggle?.getAttribute("aria-expanded") === "false") toggle.click();
    return part && shown(part.querySelector(".task-part-body")) ? part : null;
  }
  const viewBadge = () =>
    text(taskView()?.querySelector(".team-view-head .team-badges"));

  /** Opens the task from the board, unless its page is open already. */
  async function openTaskRow(key, title) {
    const heading = () => {
      const found = taskView()?.querySelector("h3[data-view-title]");
      return text(found) === title && found?.getAttribute("title") === title
        ? found
        : null;
    };
    if (heading()) return;
    const row = await until(`the row of ${key}`, () => taskRow(key));
    row.querySelector("button.board-card-title").click();
    await until(`the page of ${key}`, heading);
  }

  function fillText(field, value) {
    const prototype =
      field instanceof HTMLTextAreaElement
        ? HTMLTextAreaElement.prototype
        : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(prototype, "value").set.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  }

  async function tasksFlow(width) {
    const { key, title } = taskPlan(width);
    await overviewTeam(width);
    await openProject("alpha");
    const panel = await projectPanel("Задачи");
    if (width === 1440)
      await check(
        "with a core and no tasks the board shows its empty text",
        () =>
          until("the empty text", () => {
            if (all("[data-board-card]", panel).some(shown))
              throw new Error("a task row on an empty journal");
            return text(panel).includes("Задач пока нет");
          }),
      );
    await check(`the PM's new task appears at ${width}px`, async () => {
      await taskStep(width, 1, { title });
      await until(`${key} on the board`, () =>
        text(taskRow(key)?.querySelector(".board-card-name")).includes(title),
      );
    });
    await check(`the PM hands ${key} to the lead`, async () => {
      await taskStep(width, 2);
      await until("the lead as holder", () => rowMeta(key).includes("Лид"));
    });
    await check(
      `the lead starts a worker on ${key}, and the row settles on waiting`,
      async () => {
        await taskStep(width, 3);
        await until("the worker as holder", () =>
          rowMeta(key).includes("Разработчик"),
        );
        // The fake ends its launch turn at once (UserPromptSubmit, then Stop).
        // The assignment's event may show «working» for up to a second; the
        // core's coalesced status-only update then brings «waiting», the
        // worker's steady state, so this proves that update reaches the row.
        let seen = taskRow(key)?.dataset.status;
        try {
          await until("the row to settle on waiting", () => {
            seen = taskRow(key)?.dataset.status;
            return seen === "waiting";
          });
        } catch {
          throw new Error(`the row is ${seen ?? "gone"}, not waiting`);
        }
      },
    );
    await check(`${key} is in the In progress column`, async () => {
      await until(`${key} in In progress`, () =>
        taskRow(key)?.closest('[data-column="in_progress"]'),
      );
    });
    await shot(`tasks-${width}-board`);
    await check(`the path of ${key} names each holder`, async () => {
      await openTaskRow(key, title);
      await until("the path with the worker", () => {
        const path = text(taskPart("task-path"));
        return ["ПМ", "Лид", "Разработчик"].every((name) =>
          path.includes(name),
        );
      });
    });
    await check("the PM's question waits in «Ждёт вас»", async () => {
      await taskStep(width, 4, { text: taskQuestion });
      await until("the task waiting for the owner", () =>
        viewBadge().includes("ждёт вас"),
      );
      await projectPanel("Обзор");
      const item = await until("the question", () =>
        all(".ov-question").find(
          (row) => shown(row) && text(row).includes(taskQuestion),
        ),
      );
      item.querySelector("button.ov-row").click();
      const field = await until("the answer field", () => {
        const found = item.querySelector("textarea, input");
        return shown(found) ? found : null;
      });
      await until(
        "the answer field to take the focus",
        () => document.activeElement === field,
      );
      if (
        !button(`Открыть задачу ${key}`, item) ||
        text(item).includes(`${key} · ПМ`)
      )
        throw new Error(`the question says: ${text(item)}`);
      await shot(`tasks-${width}-question`);
      fillText(field, taskAnswer);
      await press("Ответить", item);
      await until("the question to leave «Ждёт вас»", () =>
        all(".ov-question").every((row) => !text(row).includes(taskQuestion)),
      );
    });
    // The overview keeps one row for a team from the core, with its numbers.
    await check("the overview's team row counts the core's team", async () => {
      await projectPanel("Обзор");
      const row = await until("the team row", () => {
        const found = document.querySelector('.ov [data-block="pm"] .team-row');
        return shown(found) ? found : null;
      });
      await until("one open task in the team row", () =>
        text(row).includes("1 задача"),
      );
      // In the wide run the project has the PM, the lead and the worker; in
      // the second run the first run's roles may still be there.
      if (width === 1440 && !text(row).includes("3 агента"))
        throw new Error(`the team row does not count 3 agents: ${text(row)}`);
      if (text(row).includes("0 агентов"))
        throw new Error(`the team row counts no agents: ${text(row)}`);
    });
    await shot(`tasks-${width}-overview`);
    // The page goes away here; its next ready starts this file again, and
    // `tasksResumed` takes the path up.
    sessionStorage.setItem(tasksMark, JSON.stringify({ failures, width }));
    location.reload();
    await new Promise(() => {});
  }

  /** The rest of `tasksFlow`, after its reload; true when this start was it. */
  async function tasksResumed() {
    const mark = globalThis.ADE_E2E_TASKS && sessionStorage.getItem(tasksMark);
    if (!mark) return false;
    sessionStorage.removeItem(tasksMark);
    const before = JSON.parse(mark);
    failures = before.failures;
    try {
      // The reload may come back on the project's page rather than the list.
      await until(
        "the core connection after the reload",
        () =>
          !document.querySelector("[data-core]") &&
          (shown(document.getElementById("projects")) ||
            shown(document.getElementById("project-title"))),
        30_000,
      );
      await tasksAfterReload(before.width);
    } catch (error) {
      if (!(error instanceof Stop)) {
        failures += 1;
        await log(`fail scenario: ${error?.message ?? error}`);
      }
      await shot(`failed-tasks-${before.width}`);
    }
    return true;
  }

  async function tasksAfterReload(width) {
    const { key, title } = taskPlan(width);
    await check(`after a reload ${key} keeps its path and thread`, async () => {
      const page = document.getElementById("project-title");
      if (!shown(page) || text(page) !== "alpha") await openProject("alpha");
      await projectPanel("Задачи");
      await openTaskRow(key, title);
      await until("the question, then the answer, in the thread", () => {
        const part = taskPart("task-messages");
        const items = part ? all(".thread > li", part).map(text) : [];
        const asked = items.findIndex((item) => item.includes(taskQuestion));
        return (
          asked >= 0 &&
          items.slice(asked + 1).some((item) => item.includes(taskAnswer))
        );
      });
      if (viewBadge().includes("ждёт вас"))
        throw new Error("the answered task still waits for the owner");
    });
    await shot(`tasks-${width}-after-reload`);
    await check(`the worker hands ${key} in`, async () => {
      await taskStep(width, 5);
      await until("the return in the path", () =>
        text(taskPart("task-path")).includes("вернул"),
      );
    });
    await check(`the lead sends ${key} to review`, async () => {
      await taskStep(width, 6);
      await until("the reviewer in the path", () =>
        text(taskPart("task-path")).includes("Ревьюер"),
      );
    });
    await check(`the reviewer approves ${key}`, async () => {
      await taskStep(width, 7);
      await until("the approval", () =>
        text(taskPart("task-review")).includes("одобрено"),
      );
    });
    await shot(`tasks-${width}-review`);
    await check(`the lead approves the merge of ${key}`, async () => {
      await taskStep(width, 8);
      // The merge part names who approved before anything is merged.
      await until("the approval in the merge part", () =>
        text(taskPart("task-merge")).includes("слияние одобрил Лид"),
      );
      if (viewBadge().includes("влита"))
        throw new Error(`${key} shows merged before the merge`);
    });
    await shot(`tasks-${width}-approved`);
    await check(`the lead merges ${key}`, async () => {
      const head = await taskStep(width, 9);
      await until("the merged task", () => viewBadge().includes("влита"));
      // The badge comes with the task's row; the merge part with its record,
      // which the window reads again a moment later (SETTLE_MS in
      // ui/src/team/core-team-source.ts), so the part is awaited too.
      const short = head.slice(0, 7);
      const named = await until("the merge part", () => {
        const merge = taskPart("task-merge");
        return merge && text(merge).includes(short) ? merge : null;
      }).catch(() => null);
      if (!named) throw new Error(`the merge part does not name ${short}`);
    });
    await shot(`tasks-${width}-merged`);
    await check(`${key} is among the merged tasks`, async () => {
      await press("Все задачи", taskView());
      await until(`${key} merged in Done`, () => {
        const card = taskRow(key);
        return (
          card?.dataset.status === "merged" &&
          card.closest('[data-column="done"]')
        );
      });
    });
  }

  /**
   * ADE-459: keys pressed on the X display (scripts/desktop-e2e.sh), in the
   * Latin and the Russian layout, in a role's tab, beside an agent started by
   * hand and in the shell after it ended. The program in the tab records the
   * bytes it receives. Each press logs what the page saw; a wrong result is
   * counted and the next press still runs.
   */
  async function terminalKeys() {
    const { claude, node, program, notes } = globalThis.ADE_E2E_KEYS;
    const word = "ADE459-word";
    const clip = "ADE459 first\nsecond";
    const hex = (value) =>
      [...new TextEncoder().encode(value)]
        .map((byte) => byte.toString(16).padStart(2, "0"))
        .join("");
    /** One bracketed paste; a terminal sends a line feed as a return. */
    const pasted = (value) =>
      hex(`\x1b[200~${value.replaceAll("\n", "\r")}\x1b[201~`);
    const layouts = [
      {
        name: "Latin",
        c: "c",
        v: "v",
        b: "b",
        r: "r",
      },
      {
        name: "Russian",
        c: "Cyrillic_es",
        v: "Cyrillic_em",
        b: "Cyrillic_i",
        r: "Cyrillic_ka",
      },
    ];

    let holding;
    let held;
    const seen = [];
    window.addEventListener(
      "keydown",
      (event) => {
        // The clipboard is filled inside a real press, as WebKit asks.
        if (event.key === "F9") {
          event.preventDefault();
          event.stopImmediatePropagation();
          held = navigator.clipboard.write([new ClipboardItem(holding)]);
          held.catch(() => {});
        } else if (!["Control", "Shift", "Alt"].includes(event.key))
          seen.push(event);
      },
      { capture: true },
    );
    let presses = 0;
    async function pressKey(chord) {
      presses += 1;
      await call("e2e_note", { name: `keys-press-${presses}`, text: chord });
      await call("e2e_wait", {
        name: `keys-pressed-${presses}`,
        timeoutMs: 10_000,
      });
    }
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 2;
    canvas.getContext("2d").fillRect(0, 0, 2, 2);
    const png = await new Promise((done) => canvas.toBlob(done, "image/png"));
    const typed = (type, value) => new Blob([value], { type });
    async function hold(kind) {
      holding = {
        text: { "text/plain": typed("text/plain", clip) },
        "a picture": { "image/png": png },
        "a picture with HTML": {
          "image/png": png,
          "text/html": typed("text/html", '<img src="x.png">'),
        },
      }[kind];
      held = undefined;
      await pressKey("F9");
      await until("the press that fills the clipboard", () => held);
      await held;
    }

    /** Presses a chord in the tab and compares what its program received. */
    async function expectKeys(tab, name, chord, expected) {
      const record = () =>
        call("e2e_wait", { name: `keys-${tab}`, timeoutMs: 2_000 });
      const label = `${tab}: ${name}`;
      try {
        const before = (await record()).length;
        const first = seen.length;
        await pressKey(chord);
        // A press that must send nothing gets the same time to be wrong.
        const end = Date.now() + 1_000;
        let received = "";
        while (!received && Date.now() < end) {
          await sleep(50);
          received = (await record()).slice(before);
        }
        if (received) {
          await sleep(150);
          received = (await record()).slice(before);
        }
        const events = seen.slice(first);
        await log(
          `key ${label}: page ${
            events
              .map(
                (event) =>
                  `key=${JSON.stringify(event.key)} code=${event.code} keyCode=${event.keyCode}`,
              )
              .join("; ") || "saw no key"
          }, program ${received || "nothing"}`,
        );
        if (
          chord.includes("Cyrillic") &&
          !/^\p{Script=Cyrillic}$/u.test(events[0]?.key ?? "")
        )
          throw new Error("the press did not use the Russian layout");
        if (received !== expected)
          throw new Error(
            `the program received ${received || "nothing"}, expected ${expected || "nothing"}`,
          );
        await log(`pass ${label}`);
      } catch (error) {
        failures += 1;
        await log(`fail ${label}: ${error?.message ?? error}`);
      }
    }

    const selected = () =>
      Boolean(terminalPanel()?.querySelector(".xterm-selection > div"));
    async function selectWord() {
      const line = await until("the word to select", () =>
        all(".xterm-rows > div", terminalPanel()).findLast((row) =>
          text(row).startsWith(word),
        ),
      );
      const at = line.getBoundingClientRect();
      const twice = {
        bubbles: true,
        cancelable: true,
        button: 0,
        detail: 2,
        clientX: at.left + 20,
        clientY: at.top + at.height / 2,
      };
      line.dispatchEvent(new MouseEvent("mousedown", twice));
      line.dispatchEvent(new MouseEvent("mouseup", twice));
      await until("the selected word", selected);
    }

    await openProject("keys");
    const role = await until("the role's tab", () =>
      all('[role="tab"]', terminalPanel() ?? document).find(
        (tab) =>
          tab.dataset.terminal &&
          text(tab.querySelector(".terminal-tab-name")).startsWith("Агент"),
      ),
    );
    chooseTerminal(role.dataset.terminal);
    (await shellInput()).focus();
    await call("e2e_wait", { name: "keys-role", timeoutMs: 15_000 });

    await expectKeys("role", "Shift+Enter", "shift+Return", "1b0d");
    // Nothing has been copied on this display yet.
    for (const { name, c, v, b, r } of layouts) {
      const press = (keys, chord, expected) =>
        expectKeys("role", `${name} layout, ${keys}`, chord, expected);
      await press("Ctrl+V, empty clipboard", `ctrl+${v}`, "16");
      await press("Ctrl+C", `ctrl+${c}`, "03");
      await press("Ctrl+R", `ctrl+${r}`, "12");
      await press("Alt+B", `alt+${b}`, "1b62");
      await press("Ctrl+Shift+C, no selection", `ctrl+shift+${c}`, "");
    }
    for (const { name, c, v } of layouts) {
      const press = (keys, chord, expected) =>
        expectKeys("role", `${name} layout, ${keys}`, chord, expected);
      await hold("text");
      await press("Ctrl+V, text", `ctrl+${v}`, pasted(clip));
      await press("Ctrl+Shift+V, text", `ctrl+shift+${v}`, pasted(clip));
      await selectWord();
      await press("Ctrl+C, a selection", `ctrl+${c}`, "03");
      await check(`role: ${name} layout, Ctrl+C clears the selection`, () =>
        until("no selection", () => !selected()),
      ).catch(() => {});
      await press("Ctrl+C left the clipboard alone", "ctrl+v", pasted(clip));
      await selectWord();
      await press("Ctrl+Shift+C, a selection", `ctrl+shift+${c}`, "");
      await press("Ctrl+Shift+C copied the word", "ctrl+v", pasted(word));
      for (const kind of ["a picture", "a picture with HTML"]) {
        await hold(kind);
        await press(`Ctrl+V, ${kind}`, `ctrl+${v}`, "16");
      }
    }

    // An agent started by hand in a shell, then another program there.
    const before = activeTerminal();
    await press("Новый терминал", terminalPanel());
    await until("the shell's tab", () => activeTerminal() !== before);
    const tabName = () =>
      text(
        terminalTabs()?.querySelector(
          '[role="tab"][aria-selected="true"] .terminal-tab-name',
        ),
      );
    /** Runs the recorder; the shell then prints a mark the typed line lacks. */
    async function startRecorder(executable, tab) {
      command(
        await shellInput(),
        `'${executable}' '${program}' '${notes}/keys-${tab}'; printf 'ADE459-%s\\n' ${tab}-ended`,
      );
      await call("e2e_wait", { name: `keys-${tab}`, timeoutMs: 15_000 });
    }
    // Typed sooner, the next command could reach the recorder with the exit.
    async function endRecorder(tab) {
      paste(await shellInput(), "ADE459-exit");
      await shellOutput(`ADE459-${tab}-ended`);
    }
    await startRecorder(claude, "hand");
    await until("the hand-started agent in the tab's name", () =>
      tabName().startsWith("Claude Code"),
    );
    await expectKeys("hand", "Shift+Enter", "shift+Return", "1b0d");
    for (const { name, v } of layouts) {
      await hold("text");
      await expectKeys(
        "hand",
        `${name} layout, Ctrl+V, text`,
        `ctrl+${v}`,
        pasted(clip),
      );
      await hold("a picture");
      await expectKeys(
        "hand",
        `${name} layout, Ctrl+V, a picture`,
        `ctrl+${v}`,
        "16",
      );
    }

    await endRecorder("hand");
    await until(
      "the shell's own name after the agent ended",
      () => !tabName().startsWith("Claude Code"),
    );
    // The core, not the view, answers a program's question for mode 2026.
    command(
      await shellInput(),
      `IFS= read -rsd y -p $'\\e[?2026$p' answer; printf 'ADE459-mode%s\\n' "\${answer#*[?]}"`,
    );
    await check("shell: mode 2026 is answered", () =>
      shellOutput("ADE459-mode2026;2$"),
    ).catch(() => {});
    // A program's own copy, OSC 52. Nothing tells when the window has written
    // the clipboard, so the paste is repeated until the text comes.
    const copied = "ADE459 from the program";
    command(
      await shellInput(),
      `printf '\\033]52;c;${btoa(copied)}\\a'; printf 'ADE459-%s\\n' copy-sent`,
    );
    await shellOutput("ADE459-copy-sent");
    await startRecorder(node, "osc52");
    await check(
      "osc52: Ctrl+Shift+V pastes what the program copied",
      async () => {
        const end = Date.now() + 10_000;
        for (;;) {
          await pressKey("ctrl+shift+v");
          await sleep(250);
          const received = await call("e2e_wait", {
            name: "keys-osc52",
            timeoutMs: 2_000,
          });
          if (received.endsWith(pasted(copied))) return;
          if (Date.now() > end)
            throw new Error(`the program received ${received || "nothing"}`);
        }
      },
    ).catch(() => {});
    await endRecorder("osc52");
    await startRecorder(node, "shell");
    await expectKeys("shell", "Shift+Enter", "shift+Return", "0d");
    await hold("text");
    for (const { name, c, v } of layouts) {
      const press = (keys, chord, expected) =>
        expectKeys("shell", `${name} layout, ${keys}`, chord, expected);
      await press("Ctrl+V, text", `ctrl+${v}`, "16");
      await press("Ctrl+Shift+V, text", `ctrl+shift+${v}`, pasted(clip));
      await press("Ctrl+C", `ctrl+${c}`, "03");
    }
    await endRecorder("shell");
  }

  /**
   * ADE-65: single-agent mode. Beta, added by the wide run, shows no team on
   * «Обзор» but its agent; one button starts Claude Code (the stand-in of
   * ui/e2e-phone/fake-claude.mjs) on the account the harness made, the state
   * goes working then waiting, a second role is refused with its reason, and
   * Stop, New session and Resume ask first while the agent works. The checks
   * run independently (review B2): a failure is counted and logged, and the
   * next check still runs; each confirmation check brings the agent mid-turn
   * itself.
   */
  async function singleAgent(width) {
    const agent = () => document.querySelector(".single-agent");
    const header = () => agent()?.querySelector(".role-tab-header");
    const stateSpan = () => header()?.querySelector(".role-tab-state");
    const state = () => text(stateSpan());
    /** The state the core reports, not its label, which a check covers. */
    const reported = () => stateSpan()?.getAttribute("data-state") ?? "";
    const question = () =>
      header()?.querySelector(
        '.core-confirm[aria-label="Прервать работу агента?"]',
      );
    /**
     * ADE-73: the agent's terminal is on «Терминалы», which «Диалог» opens;
     * the line is typed there and the card is read on «Обзор» again.
     */
    async function typeToAgent(line) {
      await press("Диалог", header());
      const input = await until("the attached agent terminal", () => {
        const panel = terminalPanel();
        const box = panel?.querySelector("textarea.xterm-helper-textarea");
        return button("Отключить", panel) && shown(box) ? box : null;
      });
      command(input, line);
      (
        await until("the Overview tab", () =>
          all('[role="tab"]').find((tab) => text(tab) === "Обзор"),
        )
      ).click();
      await until("the agent's card", () => shown(header()));
    }
    /** Before its first start, «Запустить агента» opens the form. */
    async function startAgent() {
      const open = await until("the agent's «Запустить агента»", () =>
        button("Запустить агента", agent()),
      );
      if (open.getAttribute("aria-expanded") !== "true") open.click();
      await press("Запустить Claude Code", agent());
    }
    /** ADE-73: a shot from the top: the header and the tabs above the card. */
    function toTop() {
      for (const body of all(".project-body")) body.scrollTop = 0;
      document.scrollingElement.scrollTop = 0;
    }
    async function separately(name, body) {
      try {
        await body();
        await log(`pass ${name}`);
      } catch (error) {
        failures += 1;
        await log(`fail ${name}: ${error?.message ?? error}`);
      }
    }
    /** ADE-73: the header shows one action; the others are under «⋯». */
    async function more() {
      const toggle = await until("the agent's «⋯»", () =>
        button("Ещё действия", header()),
      );
      if (toggle.getAttribute("aria-expanded") !== "true") toggle.click();
      await until("the agent's other actions", () =>
        shown(header()?.querySelector(".role-tab-menu")),
      );
    }
    /** The agent mid-turn, whatever an earlier check left. */
    async function working() {
      await until(
        "the agent or its start",
        () => header() || button("Запустить агента", agent()),
        20_000,
      );
      if (!header()) await startAgent();
      await until(
        "a settled agent",
        () => ["running", "waiting_input", "ended"].includes(reported()),
        20_000,
      );
      if (reported() === "ended") {
        await until("Start is available", () => {
          const start = button("Запустить", header());
          return start && !start.disabled;
        });
        await more();
        if (button("Перезапустить с новой сессией", header()))
          await press("Перезапустить с новой сессией", header());
        else await press("Запустить", header());
        await until(
          "the new session",
          () => reported() === "waiting_input",
          20_000,
        );
      }
      if (reported() === "waiting_input") await typeToAgent("hello");
      await until("the agent working", () => reported() === "running", 20_000);
    }
    /** Opens the question, then cancels it; the agent keeps working. */
    async function asksFirst(action, yes) {
      await working();
      await more();
      await press(action, header());
      let checking = false;
      const asked = await until("the question and its final action", () => {
        const group = question();
        if (!group) {
          if (checking) throw new Error("the question closed during the check");
          return null;
        }
        const pending = button("Проверяем доплату…", group);
        if (!pending) return group;
        if (!pending.disabled)
          throw new Error("confirmation enabled during the charge check");
        if (!checking) void log(`waiting for the charge check before «${yes}»`);
        checking = true;
        return null;
      });
      if (!button(yes, asked))
        throw new Error(
          `the question offers no «${yes}»: ${all("button", asked).map(text).join(", ")}`,
        );
      await press("Отмена", asked);
      await until("the question to close", () => !question());
      if (reported() !== "running")
        throw new Error(`the agent did not keep working: ${reported()}`);
      return asked;
    }

    await separately(`no team in single-agent mode at ${width}px`, async () => {
      await openProject("beta");
      (
        await until("the Overview tab", () =>
          all('[role="tab"]').find((tab) => text(tab) === "Обзор"),
        )
      ).click();
      const tabs = all('[role="tab"]').filter(shown).map(text);
      if (!tabs.includes("Задачи") || tabs.includes("Агенты"))
        throw new Error(`team tabs in single-agent mode: ${tabs.join(", ")}`);
      if (document.querySelector('.ov [data-block="pm"]'))
        throw new Error("the PM block is shown in single-agent mode");
    });
    await separately(
      `one button starts the single agent at ${width}px`,
      async () => {
        await until(
          "the start with the harness's Claude Code account",
          () =>
            text(agent()?.querySelector(".start-account .dropdown-value")) ===
            "По порядку запуска: «Claude рабочий»",
          20_000,
        );
        toTop();
        await shot(`single-agent-idle-${width}`);
        const open = button("Запустить агента", agent());
        if (open?.getAttribute("aria-expanded") !== "true") open?.click();
        await until("the start form", () =>
          button("Запустить Claude Code", agent()),
        );
        toTop();
        await shot(`single-agent-start-${width}`);
        await startAgent();
        await until(
          "the agent waiting for you",
          () => reported() === "waiting_input",
          20_000,
        );
      },
    );
    await separately(
      `the single agent works, then waits at ${width}px`,
      async () => {
        await typeToAgent("hello");
        await until("the agent working", () => state() === "Работает");
        toTop();
        await shot(`single-agent-working-${width}`);
        await typeToAgent("done");
        await until("the agent waiting again", () => state() === "Свободен");
      },
    );
    await separately(
      `«Остановить» asks first while the agent works at ${width}px`,
      async () => {
        await working();
        await press("Остановить", header());
        await until("the stop question", question);
        toTop();
        await shot(`single-agent-confirm-${width}`);
        await press("Отмена", question());
        await until("the question to close", () => !question());
        if (reported() !== "running")
          throw new Error(`the agent did not keep working: ${reported()}`);
        await press("Остановить", header());
        await press("Да, остановить", header());
        await until(
          "the stopped agent",
          () => state() === "Остановлен",
          20_000,
        );
      },
    );
    await separately(
      `«Перезапустить с новой сессией» asks first while the agent works at ${width}px`,
      () =>
        asksFirst(
          "Перезапустить с новой сессией",
          "Да, перезапустить с новой сессией",
        ),
    );
    await separately(
      `restarting the current session asks first while the agent works at ${width}px`,
      () =>
        asksFirst(
          "Перезапустить ту же сессию",
          "Да, перезапустить ту же сессию",
        ),
    );
    await separately(
      `the owner confirms team mode from Overview without role control at ${width}px`,
      async () => {
        await more();
        if (button("Добавить агента", header()))
          throw new Error("the single-agent menu offered to add another agent");
        await press("Ещё действия", header());
        const tab = (label) =>
          all('[role="tab"]').find(
            (item) => shown(item) && text(item) === label,
          );
        (await until("the Settings tab", () => tab("Настройки"))).click();
        const panel = await until("the project Settings panel", () => {
          const current = document.querySelector(".project-settings");
          return shown(current) ? current : null;
        });
        if (panel.querySelector(".control-project-mode"))
          throw new Error("Settings shows a mode switch without control");
        (await until("the Overview tab", () => tab("Обзор"))).click();
        const mode = await until("the single-agent mode row", () => {
          const row = agent()?.querySelector(".role-tab-mode");
          return shown(row) ? row : null;
        });
        if (
          text(mode.querySelector(".role-tab-mode-name")) !==
          "Режим: один агент"
        )
          throw new Error("the Overview is missing its single-agent mode");
        if (!button("Собрать команду", mode)?.classList.contains("quiet"))
          throw new Error("the owner is missing the quiet mode action");
        const confirm = () => mode.querySelector(".core-confirm");
        await press("Собрать команду", mode);
        const prompt = await until("the team-mode confirmation", confirm);
        if (
          text(prompt.querySelector("p")) !==
          "В проекте можно будет запускать несколько ролей. Запущенные агенты продолжат работу."
        )
          throw new Error("the confirmation does not describe team mode");
        if (tab("Агенты"))
          throw new Error("team mode started before confirmation");
        await press("Отмена", prompt);
        await until("the team-mode confirmation closes", () => !confirm());
        if (tab("Агенты"))
          throw new Error("cancelling the confirmation enabled team mode");
        await press("Собрать команду", mode);
        await press(
          "Перейти в командный режим",
          await until("the team-mode confirmation reopens", confirm),
        );
        await until("the Agents tab after switching modes", () =>
          tab("Агенты"),
        );
      },
    );
  }

  /**
   * ADE-133: «Лимиты» and «Ресурсы» on the real core, after the single agent's
   * turns left recorded usage in beta. A Codex and a Qwen Code account are
   * made in the settings with an empty folder each: no client signs in, and
   * the single-agent stand-in records the app-server request and reading
   * its limits ends without windows. usage.spec.ts counts the requests. The
   * reload starts this file again; `usageMark` tells that second run apart.
   */
  const usageMark = "ade-e2e-usage";
  const usageModel = "claude-fake";
  const usageAccounts = [
    ["codex", "Codex", "Codex e2e"],
    ["qwen_code", "Qwen Code", "Qwen e2e"],
  ];
  const usageView = () => document.querySelector(".usage");
  const usageRow = (kind, name) =>
    all(`tr[data-${kind}]`, usageView() ?? document).find(
      (row) => shown(row) && text(row.querySelector(".usage-name")) === name,
    );
  const usageLink = async (label) => {
    (
      await until(label, () =>
        all("a", usageView() ?? document).find(
          (link) => shown(link) && text(link) === label,
        ),
      )
    ).click();
  };
  const usageChoice = (group) =>
    all(".usage-choice", usageView() ?? document).find(
      (item) => item.getAttribute("aria-label") === group,
    );
  const usageChosen = (group) =>
    text(usageChoice(group)?.querySelector('[aria-pressed="true"]'));
  const accountSection = (client) =>
    until(`the accounts of ${client}`, () => {
      const found = document.querySelector(
        `.accounts-client[data-client="${client}"]`,
      );
      return shown(found) ? found : null;
    });

  async function usageViews() {
    await check(
      "a Codex and a Qwen Code account without a sign-in",
      async () => {
        await openSettings("accounts");
        for (const [client, name, label] of usageAccounts) {
          const section = await accountSection(client);
          await press(`Добавить аккаунт ${name}`, section);
          await press("Новый аккаунт", section);
          const field = await until(`the ${name} account's name field`, () => {
            const found = all("form label", section).find(
              (item) => text(item) === "Название",
            );
            return found ? document.getElementById(found.htmlFor) : null;
          });
          fill(field, label);
          await press("Создать", section.querySelector("form"));
          await until(`the account ${label}`, () =>
            button(`Действия: ${label}`, section),
          );
        }
      },
    );
    await check(
      "«Лимиты» reads Codex on opening and not Qwen Code",
      async () => {
        await call("e2e_note", { name: "limits-armed", text: "ready" });
        const end = Date.now() + 30_000;
        await open("limits");
        await call("e2e_wait", {
          name: "limits-read",
          timeoutMs: Math.max(0, end - Date.now()),
        });
        const codex = await until(
          "the Codex row after the automatic request",
          () => usageRow("account", "Codex e2e"),
          Math.max(0, end - Date.now()),
        );
        if (
          /Не удаётся узнать лимит|Codex не вернул|Обновить/i.test(
            text(codex),
          ) ||
          button("Обновить лимиты: Codex e2e", codex)
        )
          throw new Error(
            `early Codex failure or refresh prompt: ${text(codex)}`,
          );
        const qwen = usageRow("account", "Qwen e2e");
        if (!text(qwen).includes("Окно Qwen закрыто"))
          throw new Error(`the Qwen Code row says «${text(qwen)}»`);
        if (!button("Открыть окно Qwen", qwen))
          throw new Error("the Qwen Code row has no console button");
        if (
          usageAccounts.some(([, , label]) =>
            usageRow("account", label).querySelector(".ov-bar"),
          )
        )
          throw new Error("a bar is drawn for an account without windows");
        await shot("usage-limits-1440");
      },
    );
    await check(
      "«Расход» has the single agent's tokens by project",
      async () => {
        await open("limits");
        await usageLink("Расход по моделям, ролям и видам задач");
        await until("beta in «Расход»", () => usageRow("row", "beta"));
        await press("30 д", usageChoice("Период"));
        await press("По моделям", usageChoice("Разбивка"));
        const row = await until(`${usageModel} in «Расход»`, () =>
          usageRow("row", usageModel),
        );
        if (!text(row).includes("нет цены"))
          throw new Error(`a model without a price says «${text(row)}»`);
        row.querySelector(".usage-open").click();
        const part = await until("the model's breakdown by project", () =>
          all('[data-breakdown="project"] .usage-part', usageView()).find(
            (item) => text(item.querySelector(".usage-name")) === "beta",
          ),
        );
        if (!/токен/.test(text(part)))
          throw new Error(`the breakdown says «${text(part)}»`);
        await shot("usage-spend-1440");
      },
    );
    await check("«Рейтинг моделей» and «Нагрузка» open", async () => {
      await usageLink("Рейтинг моделей");
      await until(`${usageModel} in «Рейтинг моделей»`, () =>
        usageRow("model", usageModel),
      );
      await shot("usage-models-1440");
      await press("Нагрузка", usageChoice("Что показать"));
      await until(
        "the computer's meters",
        () => all(".usage-load .ov-meter-value").filter(shown).length === 3,
      );
      await shot("usage-load-1440");
    });
    await check("the overview's links open the project's scope", async () => {
      await open("projects");
      await openProject("beta");
      (
        await until("the Overview tab", () =>
          all('[role="tab"]').find((tab) => text(tab) === "Обзор"),
        )
      ).click();
      const link = await until("«Весь расход»", () =>
        all(".ov-spend a").find(
          (item) => shown(item) && text(item) === "Весь расход",
        ),
      );
      link.click();
      await until("beta's scope", () =>
        text(document.querySelector(".usage-scope-name")) === "beta"
          ? true
          : null,
      );
      await press("24 ч", usageChoice("Период"));
      await usageLink("Расход по моделям, ролям и видам задач");
      await press("По ролям", usageChoice("Разбивка"));
      await until("a role of beta", () =>
        usageView()?.querySelector('tr[data-row^="role:"]'),
      );
    });
    await check(
      "«Рейтинг моделей» keeps the scope and the period",
      async () => {
        await usageLink("Рейтинг моделей");
        await until(`${usageModel} of beta`, () =>
          usageRow("model", usageModel),
        );
      },
    );
    // The page goes away here; its next ready starts this file again, and
    // `usageResumed` takes the scenario up.
    sessionStorage.setItem(
      usageMark,
      JSON.stringify({ failures, search: location.search }),
    );
    location.reload();
    await new Promise(() => {});
  }

  /**
   * The end of `usageViews`, after its reload. True when this start of the
   * file was that reload; the mark is good for one.
   */
  async function usageResumed() {
    const mark = globalThis.ADE_E2E_SINGLE && sessionStorage.getItem(usageMark);
    if (!mark) return false;
    sessionStorage.removeItem(usageMark);
    const before = JSON.parse(mark);
    failures = before.failures;
    try {
      await usageAfterReload(before.search);
    } catch (error) {
      if (!(error instanceof Stop)) {
        failures += 1;
        await log(`fail scenario: ${error?.message ?? error}`);
      }
      await shot("failed-usage-reload");
    }
    return true;
  }

  async function usageAfterReload(search) {
    await check(
      "a reload finds the same view of «Рейтинг моделей»",
      async () => {
        await until(`${usageModel} of beta again`, () =>
          usageRow("model", usageModel),
        );
        const found = [
          location.search,
          usageChosen("Что показать"),
          usageChosen("Период"),
          text(document.querySelector(".usage-scope-name")),
        ];
        const wanted = [search, "Рейтинг моделей", "24 ч", "beta"];
        if (found.join() !== wanted.join())
          throw new Error(`after the reload: ${found.join(", ")}`);
        const spend = new URL(location.href);
        spend.searchParams.set("section", "limits");
        spend.searchParams.delete("view");
        spend.searchParams.set("by", "role");
        history.pushState(null, "", spend);
        window.dispatchEvent(new PopStateEvent("popstate"));
        await until("a role of beta again", () =>
          usageView()?.querySelector('tr[data-row^="role:"]'),
        );
        if (usageChosen("Разбивка") !== "По ролям")
          throw new Error(`«Расход» is split by ${usageChosen("Разбивка")}`);
      },
    );
    await check("the two accounts leave", async () => {
      // The later runs choose among the accounts they know.
      await openSettings("accounts");
      for (const [client, , label] of usageAccounts) {
        const section = await accountSection(client);
        await press(`Действия: ${label}`, section);
        await press(`Убрать из adehq: ${label}`, section);
        await press("Да, убрать", section);
        await until(
          `${label} gone`,
          () => !button(`Действия: ${label}`, section),
        );
      }
    });
  }

  async function openProject(name) {
    const link = await until(`project ${name} in the list`, () =>
      all("#projects .project-item").find(
        (item) =>
          shown(item) &&
          text(item.querySelector(".project-item-name")) === name,
      ),
    );
    link.click();
    await until(`the page of ${name}`, () => {
      const title = document.getElementById("project-title");
      return shown(title) && text(title) === name;
    });
  }

  async function openWorktreeTab() {
    (await until("the Worktree tab", () => worktreeTab())).click();
    await until("the Worktree panel", () => shown(worktreePanel()));
    await until("the main worktree row", () =>
      worktreePanel()?.querySelector('li.core-worktree[data-state="ready"]'),
    );
  }

  async function openOverview() {
    const tab = await until("the Overview tab", () =>
      all('[role="tab"]').find((tab) => text(tab) === "Обзор"),
    );
    tab.click();
    return until("the project load card", () => {
      const card = document.querySelector(".ov-load");
      return shown(card) ? card : null;
    });
  }

  async function createWorktree(task) {
    // ADE-73: the form opens from «Новый worktree».
    const open = await until("the new worktree button", () =>
      button("Новый worktree", worktreePanel()),
    );
    if (open.getAttribute("aria-expanded") !== "true") open.click();
    const form = await until("the new worktree form", () =>
      shown(createForm()) ? createForm() : null,
    );
    fill(form.querySelector('input[name="task"]'), task);
    await press("Создать", form);
  }

  async function worktreeFixture(request, ready) {
    await call("e2e_note", { name: request, text: "go" });
    await call("e2e_wait", { name: ready, timeoutMs: 10_000 });
  }

  async function removeWithIgnored(row, folder, width) {
    row().querySelector('.wt-row[aria-expanded="false"]')?.click();
    await press(`Удалить worktree ${folder}`, row());
    await press("Да, удалить", row());
    const confirmation = await until(
      "confirmation listing the ignored .env file",
      () => {
        const current = row();
        const group = current?.querySelector('.core-confirm[role="group"]');
        const alert = current?.querySelector('.core-error[role="alert"]');
        if (alert)
          throw new Error(`the removal stopped at an error: ${text(alert)}`);
        if (!current)
          throw new Error("the worktree was removed without listing .env");
        return group && text(group).includes(".env") ? group : null;
      },
    );
    confirmation.scrollIntoView({ block: "center" });
    await shot(`worktree-delete-${width}`);
    await press("Да, удалить", confirmation);
    await until(`the ${folder} worktree to go`, () => {
      const current = row();
      const issue = current?.querySelector(".core-confirm, .core-error");
      if (issue && shown(issue)) throw new Error(text(issue));
      return !current;
    });
  }

  // ADE-73: the terminals have their own tab; reaching for them opens it.
  const terminalsTab = () =>
    all('[role="tab"]').find((tab) =>
      ["Терминалы", "Terminals"].includes(text(tab)),
    );
  const terminalPanel = () => {
    const tab = terminalsTab();
    if (tab && tab.getAttribute("aria-selected") !== "true") tab.click();
    return document
      .getElementById(tab?.getAttribute("aria-controls"))
      ?.querySelector(".project-terminals");
  };
  /** ADE-73: a client's CLI starts from «⋯» beside «Новый терминал». */
  async function pressLaunch(label) {
    await press("Терминал с агентом", terminalPanel());
    await press(label, terminalPanel());
  }
  /** ADE-73: the terminals are tabs of «Активный терминал». */
  const terminalTabs = () =>
    terminalPanel()?.querySelector(
      '[role="tablist"][aria-label="Активный терминал"]',
    );
  const activeTerminal = () =>
    terminalTabs()?.querySelector('[role="tab"][aria-selected="true"]')?.dataset
      .terminal ?? "";
  function chooseTerminal(id) {
    terminalTabs()
      ?.querySelector(`[role="tab"][data-terminal="${id}"]`)
      ?.click();
  }
  /** ADE-73: an option of the app's dropdown, by the start of its label. */
  function chooseOption(dropdown, match) {
    const option = all('[role="option"]', dropdown).find((item) =>
      match(text(item.querySelector(".dropdown-option-label"))),
    );
    if (!option) throw new Error("the option is missing");
    option.click();
  }

  async function shellInput() {
    const panel = await until("the project terminal controls", terminalPanel);
    return until("the attached project shell", () => {
      const input = panel.querySelector("textarea.xterm-helper-textarea");
      return button("Отключить", panel) && shown(input) ? input : null;
    });
  }

  function paste(input, line) {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", line);
    input.dispatchEvent(
      new ClipboardEvent("paste", { clipboardData, bubbles: true }),
    );
  }

  function command(input, line) {
    input.focus();
    paste(input, line);
    keyboard(input, "Enter", "Enter", 13);
  }

  function shellOutput(marker) {
    return until(`terminal output ${marker}`, () =>
      text(
        terminalPanel()?.querySelector(".xterm-accessibility-tree"),
      ).includes(marker),
    );
  }

  async function alternateScreenInput() {
    const input = await shellInput();
    // A foreground child keeps raw mode for one byte capture. Delimiter-based
    // reads could consume subsequent reports while waiting for a missing byte.
    const script = [
      "saved=$(stty -g); stty raw -echo",
      String.raw`printf '\033[?1049h\033[?1000h\033[?1006hADE36-%s\r\n' ready`,
      "bytes=$(timeout --foreground 3s dd bs=1 count=80 status=none | od -An -v -tx1 -w80)",
      String.raw`printf '\033[?1006l\033[?1000l\033[?1049l'; stty "$saved"`,
      String.raw`printf 'ADE36-%s%s:%s\n' bytes "$bytes" end`,
    ].join("; ");
    command(input, "bash -c '" + script.replaceAll("'", "'\\''") + "'");
    await shellOutput("ADE36-ready");
    const screen = terminalPanel().querySelector(".xterm-screen");
    screen.scrollIntoView({ block: "center" });
    input.focus({ preventScroll: true });
    keyboard(input, "Enter", "Enter", 13, { shiftKey: true });
    const bounds = screen.getBoundingClientRect();
    const pointer = {
      bubbles: true,
      cancelable: true,
      clientX: bounds.left + 20,
      clientY: bounds.top + 10,
      button: 0,
    };
    screen.dispatchEvent(
      new MouseEvent("mousedown", { ...pointer, buttons: 1 }),
    );
    screen.dispatchEvent(new MouseEvent("mouseup", pointer));
    screen.dispatchEvent(new WheelEvent("wheel", { ...pointer, deltaY: 100 }));
    keyboard(input, "K", "KeyK", 75, { ctrlKey: true, shiftKey: true });
    const hex = await until("the raw PTY capture", () =>
      text(terminalPanel().querySelector(".xterm-accessibility-tree")).match(
        /ADE36-bytes([\da-f\s]*):end/,
      ),
    );
    const raw = String.fromCharCode(
      ...(hex[1].match(/[0-9a-f]{2}/g) ?? []).map((byte) => parseInt(byte, 16)),
    );
    const reports = raw.slice(0, -1).split("\x1b[");
    const [newline, click, release, wheel] = reports;
    if (
      reports.length !== 4 ||
      newline !== "\r" ||
      !/^<0;\d+;\d+M$/.test(click) ||
      release !== click.slice(0, -1) + "m" ||
      !/^<65;\d+;\d+M$/.test(wheel) ||
      !raw.endsWith("\x0b")
    ) {
      throw new Error("raw PTY received " + JSON.stringify(raw));
    }
  }

  async function addressClickAndDrag() {
    const url = "https://example.invalid/ade-1210";
    const input = await shellInput();
    command(input, "capture-link");
    await shellOutput(url);
    const screen = terminalPanel().querySelector(".xterm-screen");
    screen.scrollIntoView({ block: "center" });
    const bounds = screen.getBoundingClientRect();
    const { cols, rows } = screen.closest(".terminal-screen").dataset;

    function mouse(type, column, buttons) {
      screen.dispatchEvent(
        new MouseEvent(type, {
          view: window,
          bubbles: true,
          cancelable: true,
          clientX: bounds.left + ((column - 0.5) * bounds.width) / Number(cols),
          clientY: bounds.top + bounds.height / Number(rows) / 2,
          button: 0,
          detail: type === "mousemove" ? 0 : 1,
          buttons,
        }),
      );
    }

    mouse("mousedown", 2, 1);
    mouse("mouseup", 2, 0);
    mouse("mousedown", 2, 1);
    mouse("mousemove", 12, 1);
    mouse("mouseup", 12, 0);
    paste(input, "x");
    const hex = await until("mouse bytes from the Claude PTY", () =>
      text(terminalPanel().querySelector(".xterm-accessibility-tree")).match(
        /ADE1210-bytes:([^:]*):end/,
      ),
    );
    const raw = String.fromCharCode(
      ...(hex[1].match(/[0-9a-f]{2}/g) ?? []).map((byte) => parseInt(byte, 16)),
    );
    if (raw !== "\x1b[<0;2;1M\x1b[<32;12;1M\x1b[<0;12;1m")
      throw new Error(`Claude PTY received ${JSON.stringify(hex[1].trim())}`);
  }

  function keyboard(input, key, code, keyCode, modifiers) {
    const event = new KeyboardEvent("keydown", {
      key,
      code,
      cancelable: true,
      bubbles: true,
      ...modifiers,
    });
    Object.defineProperty(event, "keyCode", { value: keyCode });
    input.dispatchEvent(event);
  }

  async function typeDuringSwitch() {
    const panel = terminalPanel();
    const first = activeTerminal();
    button("Новый терминал", panel).focus();
    await press("Новый терминал", panel);
    const second = await until("a second terminal selected", () =>
      activeTerminal() !== first ? activeTerminal() : null,
    );
    const input = await shellInput();
    const screen = input.closest(".terminal-screen");
    if (document.activeElement !== input)
      throw new Error("the second shell did not take keyboard focus");
    let captured = false;
    const observe = new MutationObserver(() => {
      if (captured || screen.dataset.attachment !== "attaching") return;
      captured = true;
      paste(input, "printf 'ADE36-switch-%s%s\\n' early");
    });
    observe.observe(screen, { attributeFilter: ["data-attachment"] });
    try {
      chooseTerminal(first);
      await until("the switch accepted input while attaching", () => captured);
      if ((await shellInput()) !== input || document.activeElement !== input)
        throw new Error("changing terminals lost terminal focus");
      command(input, " late");
      await shellOutput("ADE36-switch-earlylate");
    } finally {
      observe.disconnect();
    }
    chooseTerminal(second);
    await shellInput();
    await press("Завершить терминал", panel);
    await until(
      "the first terminal after closing the second",
      () => activeTerminal() === first,
    );
  }

  async function terminalLayout(name) {
    const terminal = terminalPanel().querySelector(".terminal-screen");
    await until("the terminal renderer", () => terminal.dataset.renderer);
    const renderer = terminal.dataset.renderer;
    const screen = terminal.querySelector(".xterm-screen");
    const rows = screen.querySelector(".xterm-rows");
    const canvases = all("canvas", screen).map(
      (canvas) => `${canvas.width}x${canvas.height}`,
    );
    const bounds = screen.getBoundingClientRect();
    await log(
      `${name}: renderer=${renderer} grid=${terminal.dataset.cols}x${terminal.dataset.rows} screen=${bounds.width}x${bounds.height} rows=${rows?.offsetWidth ?? 0}x${rows?.offsetHeight ?? 0} canvases=${canvases.join(",")}`,
    );
    return {
      renderer,
      screen,
      rows,
      gridRows: Number(terminal.dataset.rows),
      gridCols: Number(terminal.dataset.cols),
    };
  }

  async function fullWidthTerminal(width) {
    const panel = terminalPanel();
    const previous = activeTerminal();
    await press("Новый терминал", panel);
    const scratch = await until("a separate terminal for resizing", () => {
      const selected = activeTerminal();
      return selected && selected !== previous ? selected : null;
    });
    try {
      await drawFullWidthTerminal(panel, width);
    } finally {
      await press("Завершить терминал", panel);
      await until(
        "the resize test terminal closed",
        () => activeTerminal() !== scratch,
      );
      if (activeTerminal() !== previous) chooseTerminal(previous);
      await shellInput();
    }
  }

  async function drawFullWidthTerminal(panel, width) {
    const terminal = panel.querySelector(".terminal-screen");
    const mount = terminal.querySelector(".terminal-mount");
    const screen = terminal.querySelector(".xterm-screen");
    const input = await shellInput();
    const sentence =
      "This terminal draws a full width box and wraps these words at the edge of the pane. The first and last rules reach the same column when the window is narrow and when the window is wide.";
    const script = [
      "saved=$(stty -g)",
      "stty -echo",
      String.raw`trap 'stty "$saved"; printf "\033[?1049l"' EXIT`,
      String.raw`printf '\033[?1049h'`,
      String.raw`draw() { set -- $(stty size); rule=$(printf '+%*s+' "$(($2 - 2))" '' | tr ' ' '-'); printf '\033[2J\033[H%s\nPTY %sx%s\n' "$rule" "$2" "$1"; printf '%s\n' '${sentence}' | fold -sw "$2"; printf '%s\n' "$rule"; }`,
      "draw",
      'while IFS= read -r action && [ "$action" != quit ]; do draw; done',
    ].join("; ");

    const grid = () => ({
      cols: Number(terminal.dataset.cols),
      rows: Number(terminal.dataset.rows),
    });
    const frame = (expected) => {
      const { cols, rows } = grid();
      if (cols !== expected.cols || rows !== expected.rows) return false;
      const rule = `+${"-".repeat(cols - 2)}+`;
      const lines = all(
        ".xterm-accessibility-tree [role=listitem]",
        terminal,
      ).map(text);
      const top = lines.indexOf(rule);
      const bottom = lines.indexOf(rule, top + 1);
      return (
        top !== -1 &&
        lines[top + 1] === `PTY ${cols}x${rows}` &&
        bottom > top + 2 &&
        lines.slice(top + 2, bottom).join(" ") === sentence
      );
    };
    const fillsPane = () => {
      const { cols, rows } = grid();
      const box = screen.getBoundingClientRect();
      const slack = mount.clientWidth - box.width;
      const spareHeight = mount.clientHeight - box.height;
      return (
        box.width > 0 &&
        box.height > 0 &&
        slack >= -1 &&
        slack <= box.width / cols + 18 &&
        spareHeight >= -1 &&
        spareHeight <= box.height / rows + 1
      );
    };

    terminal.scrollIntoView({ block: "start" });
    const initial = await until("a grid fitted to the pane", () =>
      fillsPane() ? grid() : null,
    );
    command(input, "sh -c '" + script.replaceAll("'", "'\\''") + "'");
    try {
      await until("full-width PTY frame on first attach", () => frame(initial));
      mount.style.inlineSize = "78%";
      mount.style.blockSize = "70%";
      const smaller = await until("a grid fitted to the smaller pane", () => {
        const current = grid();
        return current.cols < initial.cols &&
          current.rows < initial.rows &&
          fillsPane()
          ? current
          : null;
      });
      command(input, "");
      await until("full-width PTY frame after pane resize", () =>
        frame(smaller),
      );

      await press("Отключить", panel);
      mount.style.removeProperty("inline-size");
      mount.style.removeProperty("block-size");
      await press("Подключить", panel);
      await shellInput();
      await until("a grid fitted to the pane after reattach", () => {
        const current = grid();
        return (
          current.cols === initial.cols &&
          current.rows === initial.rows &&
          fillsPane()
        );
      });
      command(input, "");
      await until("full-width PTY frame after reattach", () => frame(initial));
      await shot(`terminal-full-width-${width}`);
    } finally {
      mount.style.removeProperty("inline-size");
      mount.style.removeProperty("block-size");
      command(input, "quit");
    }
    await until("the full-width program exited", () => !frame(initial));
  }

  async function terminalRowInView(screen, gridRows) {
    const deadline = performance.now() + 15_000;
    let previous;
    do {
      await new Promise(requestAnimationFrame);
      const { left, top, right, height } = screen.getBoundingClientRect();
      const bottom = top + height / gridRows;
      const region = {
        left: Math.ceil(left),
        top: Math.ceil(top),
        right: Math.floor(right),
        bottom: Math.floor(bottom),
      };
      if (
        left >= 0 &&
        top >= 0 &&
        right <= window.innerWidth &&
        bottom <= window.innerHeight &&
        region.left < region.right &&
        region.top < region.bottom &&
        previous?.left === region.left &&
        previous.top === region.top &&
        previous.right === region.right &&
        previous.bottom === region.bottom
      ) {
        return region;
      }
      previous = region;
    } while (performance.now() < deadline);
    throw new Error("timed out waiting for a stable terminal row in view");
  }

  async function agentShot(name, marker) {
    await document.fonts.ready;
    const { renderer, screen, rows, gridRows, gridCols } =
      await terminalLayout(name);
    if (renderer === "dom") {
      await until(
        `visible terminal rows containing ${marker}`,
        () => rows?.offsetHeight > 0 && text(rows).includes(marker),
      );
      await shot(name);
      return;
    }
    // The fixture starts with its marker on row one. Sample that row to exclude the cursor.
    const region = await terminalRowInView(screen, gridRows);
    const cellWidth = screen.getBoundingClientRect().width / gridCols;
    const backgroundColor = getComputedStyle(screen)
      .getPropertyValue("--terminal-background")
      .trim();
    const channels = /^#([\da-f]{2})([\da-f]{2})([\da-f]{2})$/i.exec(
      backgroundColor,
    );
    if (!channels)
      throw new Error("expected the terminal background in #RRGGBB");
    const paintRegion = {
      ...region,
      background: channels
        .slice(1)
        .map((channel) => Number.parseInt(channel, 16)),
      cellWidth: Math.ceil(cellWidth),
      markerWidth: Math.ceil(cellWidth * marker.length),
    };
    if (!(await call("e2e_shot", { name, paintRegion }))) {
      throw new Error("a WebGL terminal needs a display capture");
    }
    await log(`pass screenshot ${name}`);
  }

  async function reopenTerminal() {
    await check("reopen the window and read the same terminal", async () => {
      const input = await shellInput();
      const screen = terminalPanel().querySelector(".xterm-screen");
      const scroll = (deltaY) =>
        screen.dispatchEvent(
          new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY }),
        );
      // At 800×600 later commands can push the original marker into scrollback, but only once the
      // terminal is fitted to this window: a scroll before that has nothing to move.
      const distance = screen.clientHeight * 3;
      try {
        await until("terminal output pty-ade10p", () => {
          scroll(-distance);
          return text(
            terminalPanel()?.querySelector(".xterm-accessibility-tree"),
          ).includes("pty-ade10p");
        });
      } finally {
        // However far up it is by now: the bottom stops it.
        scroll(distance * 1000);
      }
      // This variable is set only in the first window's shell.
      command(input, `printf 'same-%s\\n' "$V"`);
      await shellOutput("same-ade10p");
    });
    terminalPanel()
      ?.querySelector(".terminal-screen")
      ?.scrollIntoView({ block: "center" });
  }

  async function overviewTelemetry(width) {
    const load = await openOverview();
    await press("Нагрузка ПК", load);
    const dialog = await until("the computer load dialog", () =>
      document.querySelector(".ov-machine-dialog[open]"),
    );
    await check(
      "machine load shows real Linux CPU, RAM and occupied projects disk",
      async () => {
        await until("populated machine load dialog", () => {
          if (!shown(dialog) || !text(dialog).includes("Нагрузка")) return null;
          const meters = all(".ov-meter-value", dialog).map(text);
          const number = (value) => Number(value.replace(",", "."));
          const capacity = (value) => {
            const match = value
              ?.replace(/[\u00a0\u202f]/g, "")
              .match(/^Занято (\d+(?:,\d+)?) из (\d+(?:,\d+)?) ГиБ$/);
            if (!match) return null;
            const used = number(match[1]);
            const total = number(match[2]);
            return total > 0 && used <= total ? { used, total } : null;
          };
          const cpu = meters[0]?.match(/^Занято (\d+)\s*%$/);
          const disk = capacity(meters[2]);
          const diskMeter = dialog.querySelector(".ov-meter-project-disk");
          const free = text(diskMeter?.querySelector(".ov-meter-note"))
            .replace(/[\u00a0\u202f]/g, "")
            .match(/^Свободно (\d+(?:,\d+)?) ГиБ$/);
          const track = diskMeter?.querySelector(".ov-bar");
          const fill = track?.querySelector(".ov-bar-fill");
          if (!cpu || !disk || !free || !track?.clientWidth || !fill)
            return null;
          const expectedWidth =
            disk.used === 0
              ? 0
              : Math.max(4, (disk.used / disk.total) * track.clientWidth);
          // The label rounds to tenths of a GiB. Compare the actual width with
          // the occupied fraction from those rounded quantities.
          const roundingPixels = (0.1 / disk.total) * track.clientWidth;
          return meters.length === 3 &&
            number(cpu[1]) <= 100 &&
            capacity(meters[1]) &&
            text(diskMeter.querySelector(".ov-meter-label")) ===
              "Диск с проектами" &&
            Math.abs(disk.used + number(free[1]) - disk.total) <= 0.2 &&
            Math.abs(fill.getBoundingClientRect().width - expectedWidth) <=
              roundingPixels + 1 &&
            !text(dialog).includes("Нагрузка за минуту")
            ? dialog
            : null;
        });
      },
    );
    if (width === 1440) {
      await check("disk occupied and free values fit at 1440px", async () => {
        const disk = dialog.querySelector(".ov-meter-project-disk");
        for (const selector of [".ov-meter-value", ".ov-meter-note"]) {
          const value = disk?.querySelector(selector);
          if (
            !value ||
            !shown(value) ||
            value.scrollWidth > value.clientWidth ||
            value.scrollHeight > value.clientHeight
          ) {
            throw new Error(`clipped machine load value: ${text(value)}`);
          }
        }
      });
    }
    await press("Закрыть", dialog);
    let ci;
    await check(
      "CI headlines the project default and lists the checked-out branch",
      async () => {
        ci = await until("successful default-branch workflow", () => {
          const card = document.querySelector(".ov-ci");
          const headline = card?.querySelector(".ov-ci-headline");
          return shown(headline) &&
            card.querySelector('.ov-badge[data-status="passed"]') &&
            text(headline).includes("team/ci-overview #41") &&
            text(headline).includes("ADE gate")
            ? card
            : null;
        });
        ci.querySelector(".ov-disclosure-hit").click();
        await until("recorded current branch run in progress", () =>
          all('.ov-live-run[data-status="running"]', ci).some(
            (item) =>
              shown(item) &&
              text(item.querySelector(".ov-ci-branch")) === "main" &&
              text(item).includes("#42") &&
              text(item).includes("Идёт"),
          ),
        );
      },
    );
    ci.scrollIntoView({ block: "center" });
    await shot(`overview-ci-${width}`);
  }

  async function projectLoad(width) {
    const wide = width === 1440;
    await check(
      wide
        ? "busy terminal load stays with alpha when switching projects"
        : "phone: alpha still owns the busy terminal after reopening",
      async () => {
        if (wide) {
          // Both window sizes sample the same shell and workload. The deadline
          // also cleans up the busy child if the second window never opens.
          command(
            await shellInput(),
            `timeout 120s yes >/dev/null & LOAD_PID=$!; printf 'load-%s\\n' started`,
          );
          await shellOutput("load-started");
        }
        const cpu = (row) =>
          Number(row?.querySelector(".ov-load-cpu")?.dataset.cpu);
        const rss = (row) =>
          Number(row?.querySelector(".ov-load-rss")?.dataset.rss);
        // A continuously busy child on the ADE runners has ample headroom
        // above 1% of total CPU. Shell input alone can register a few ticks.
        const busyCpu = 100;
        const alpha = await openOverview();
        await until(
          "CPU from alpha's busy terminal",
          () =>
            cpu(alpha.querySelector(".ov-load-terminal")) >= busyCpu &&
            cpu(alpha.querySelector(".ov-load-project")) >= busyCpu,
        );
        alpha.scrollIntoView({ block: "center" });
        await shot(`overview-load-${width}`);

        await press("Нагрузка ПК", alpha);
        const dialog = await until("the computer load dialog", () =>
          document.querySelector(".ov-machine-dialog[open]"),
        );
        await until(
          "alpha above the RAM-only beta in the machine load list",
          () => {
            const rows = all(".ov-load-machine-project", dialog);
            const app = all("tbody tr", dialog).find(
              (row) => text(row.querySelector("th")) === "adehq",
            );
            return (
              rows.map((row) => text(row.querySelector("th"))).join(",") ===
                "alpha,beta" &&
              cpu(rows[0]) >= busyCpu &&
              cpu(rows[1]) === 0 &&
              rss(rows[1]) > 0 &&
              rss(app) > 0 &&
              text(dialog).includes("Система и остальное")
            );
          },
        );
        const other = all('th[scope="row"] span', dialog).find(
          (label) => text(label) === "Система и остальное",
        );
        if (!other || other.scrollWidth > other.clientWidth) {
          throw new Error("clipped label for processes outside ADE");
        }
        const toTenths = (value) => {
          const digits = value.replace(/[\s\u00a0\u202f]/g, "");
          return /^\d+(?:,\d)?$/.test(digits)
            ? Math.round(Number(digits.replace(",", ".")) * 10)
            : null;
        };
        await until("visible RAM figures add to the visible total", () => {
          const table = dialog.querySelector(".ov-load-table-machine");
          if (!table) return null;
          const total = toTenths(
            text(table.querySelector(".ov-machine-total td:last-child")),
          );
          let sum = 0;
          let projectCount = 0;
          let remainderCount = 0;
          for (const row of all("tbody tr", table).filter(shown)) {
            const label = text(row.querySelector("th"));
            const cell = row.querySelector(".ov-load-rss");
            if (!shown(cell)) return null;
            const value =
              row.matches(".ov-load-machine-project") && text(cell) === "<0,1"
                ? 0
                : toTenths(text(cell));
            if (row.matches(".ov-load-machine-project")) projectCount += 1;
            if (label === "Система и остальное") remainderCount += 1;
            if (value === null) {
              const includedInRemainder =
                cell.dataset.ramState === "included" &&
                text(cell) === "—" &&
                (label === "adehq" || label === "Терминалы adehq без проекта");
              if (!includedInRemainder) return null;
            } else {
              sum += value;
            }
          }
          return (
            projectCount === 2 &&
            remainderCount === 1 &&
            total !== null &&
            total > 0 &&
            sum === total
          );
        });
        const idleProjects = dialog.querySelector(".ov-machine-idle");
        if (idleProjects?.open)
          throw new Error("zero-load projects are initially expanded");
        await shot(`machine-load-${width}`);
        await press("Закрыть", dialog);

        if (wide) {
          await openProject("beta");
          const beta = await openOverview();
          await until(
            "beta and its live terminal with RSS and zero CPU",
            () => {
              const project = beta.querySelector(".ov-load-project");
              const terminal = beta.querySelector(".ov-load-terminal");
              return (
                text(project?.querySelector("th")) === "beta" &&
                cpu(project) === 0 &&
                cpu(terminal) === 0 &&
                rss(terminal) > 0
              );
            },
          );
          await openProject("alpha");
          const resumed = await openOverview();
          await until(
            "alpha still owns the same busy terminal",
            () => cpu(resumed.querySelector(".ov-load-terminal")) >= busyCpu,
          );
        }

        await openWorktreeTab();
        command(
          await shellInput(),
          wide
            ? `kill -0 "$LOAD_PID" && printf 'load-%s-%s\\n' alive "$V"`
            : `kill "$LOAD_PID"; wait "$LOAD_PID"; printf 'load-%s-%s\\n' stopped "$V"`,
        );
        await shellOutput(wide ? "load-alive-ade10p" : "load-stopped-ade10p");
      },
    );
  }

  const expectedLanguage = globalThis.ADE_E2E_LANGUAGE ?? "ru";
  // The messages run: LC_MESSAGES is Russian, LC_CTYPE English. WebKit's own
  // language follows LC_CTYPE, so only the locale the desktop passes can make
  // this window Russian.
  const messagesRun = globalThis.ADE_E2E_MESSAGES === true;
  const windowLabels = {
    ru: { minimize: "Свернуть", close: "Закрыть", palette: "Палитра команд" },
    en: { minimize: "Minimize", close: "Close", palette: "Command palette" },
  }[expectedLanguage];

  // The interface follows the system locale the window started with.
  async function systemLanguage() {
    const saved = localStorage.getItem("ade.ui.language.v1");
    if (saved !== null) throw new Error(`a saved language choice: ${saved}`);
    await until(
      `the ${expectedLanguage} interface`,
      () => document.documentElement.lang === expectedLanguage,
    );
  }

  const topBar = () => document.querySelector("header.topbar");
  const windowControls = () => document.querySelector(".window-controls");
  const windowButtons = () => {
    const controls = windowControls();
    return controls ? all("button", controls).filter(shown) : [];
  };

  /** The window actions recorded since the last read; waits until there are
   *  as many as expected, then compares them in order. */
  async function windowActions(expected) {
    const seen = [...(await call("e2e_window_actions"))];
    const end = Date.now() + 5_000;
    while (seen.length < expected.length && Date.now() < end) {
      await sleep(100);
      seen.push(...(await call("e2e_window_actions")));
    }
    if (seen.join() !== expected.join())
      throw new Error(
        `window actions ${JSON.stringify(seen)}, expected ${JSON.stringify(expected)}`,
      );
  }

  const middle = (box) => box.top + box.height / 2;

  /** For the report: the header's height at this width. */
  async function headerHeight() {
    const { height } = topBar().getBoundingClientRect();
    await log(`header ${window.innerWidth}px wide is ${height}px high`);
  }

  /** The window buttons sit at the top right of the header's first row (the
   *  wordmark's), inside the window and clear of every other header control. */
  function windowButtonsPlaced() {
    const controls = windowControls();
    if (!shown(controls)) throw new Error("no window buttons in the header");
    const labels = windowButtons().map((item) =>
      item.getAttribute("aria-label"),
    );
    if (
      labels.length !== 3 ||
      labels[0] !== windowLabels.minimize ||
      labels[2] !== windowLabels.close
    )
      throw new Error(`window buttons ${labels.join(", ")}`);
    for (const item of windowButtons())
      if (item.title !== item.getAttribute("aria-label") || item.tabIndex < 0)
        throw new Error(`«${item.title}» has no tooltip or no keyboard focus`);
    const box = controls.getBoundingClientRect();
    const bar = topBar().getBoundingClientRect();
    const mark = document.querySelector(".wordmark").getBoundingClientRect();
    if (
      box.right > window.innerWidth ||
      box.top < bar.top ||
      Math.abs(middle(box) - middle(mark)) > 1
    )
      throw new Error(
        `window buttons at ${JSON.stringify(box)}, wordmark at ${JSON.stringify(mark)}`,
      );
    for (const other of all("header.topbar > *").filter(
      (item) => item !== controls && shown(item),
    )) {
      const near = other.getBoundingClientRect();
      if (
        near.left < box.right &&
        box.left < near.right &&
        near.top < box.bottom &&
        box.top < near.bottom
      )
        throw new Error(`window buttons overlap ${other.className}`);
    }
    return { box, bar };
  }

  function mouse(target, type, x, y, buttons = 1, detail = 1) {
    target.dispatchEvent(
      new MouseEvent(type, {
        bubbles: true,
        cancelable: true,
        button: 0,
        buttons,
        detail,
        clientX: x,
        clientY: y,
      }),
    );
  }

  async function windowFrame() {
    await check(
      "the header holds the window buttons at its top right, one row high",
      async () => {
        // One 44 px row, 0.375rem of padding above and below, a 1 px border.
        const { bar } = windowButtonsPlaced();
        if (bar.height > 57.5)
          throw new Error(`the header is ${bar.height}px high`);
        // Nothing earlier in the scenario asked the window for anything.
        await windowActions([]);
      },
    );
    await headerHeight();

    // The header's own padding beside the window buttons is empty space.
    const { box } = windowButtonsPlaced();
    const x = box.left - 6;
    const y = box.top + box.height / 2;

    await check(
      "a drag on the header's empty space moves the window",
      async () => {
        const space = document.elementFromPoint(x, y);
        if (space !== topBar())
          throw new Error(`the point is on ${space?.className ?? "nothing"}`);
        mouse(space, "mousedown", x, y);
        mouse(space, "mousemove", x + 2, y);
        // Within the threshold a press is still a click.
        await windowActions([]);
        mouse(space, "mousemove", x + 12, y + 4);
        await windowActions(["drag"]);
        // A press on a control never moves the window.
        const palette = button(windowLabels.palette);
        const at = palette.getBoundingClientRect();
        mouse(palette, "mousedown", at.left + 4, at.top + 4);
        mouse(palette, "mousemove", at.left + 40, at.top + 30);
        mouse(palette, "mouseup", at.left + 40, at.top + 30, 0);
        await windowActions([]);
      },
    );

    await check(
      "a double-click on the header maximizes and restores",
      async () => {
        for (let i = 0; i < 2; i++) {
          mouse(topBar(), "dblclick", x, y, 0, 2);
          await windowActions(["toggle-maximize"]);
        }
      },
    );

    await check(
      "the header buttons maximize, restore, minimize and close the window",
      async () => {
        windowButtons()[1].click();
        await windowActions(["toggle-maximize"]);
        windowButtons()[1].click();
        await windowActions(["toggle-maximize"]);
        button(windowLabels.minimize, windowControls()).click();
        await windowActions(["minimize"]);
        // This e2e build records the close request and keeps the window.
        button(windowLabels.close, windowControls()).click();
        await windowActions(["close", "close-requested"]);
      },
    );
  }

  /** The English run: the interface, the header and its window buttons. */
  async function english() {
    await check("English: the projects list and the header", async () => {
      await until("«Projects» in the list", () =>
        text(document.getElementById("projects-heading")) === "Projects"
          ? true
          : null,
      );
      windowButtonsPlaced();
    });
    await firstRow();
    await headerHeight();
    await shot(`header-en-${window.innerWidth}`);
  }

  /** The messages run after its locale check: the header at this width. */
  async function messages() {
    await check("the header with the Russian interface", () =>
      windowButtonsPlaced(),
    );
    await firstRow();
    await headerHeight();
    await shot(`header-messages-${window.innerWidth}`);
  }

  /** At phone width the icons keep the first row beside the window buttons,
   *  as they do under a system title bar. */
  async function firstRow() {
    if (window.innerWidth >= 600) return;
    await check(
      "phone: the icons share the first row with the window buttons",
      () => {
        const { box } = windowButtonsPlaced();
        const icons = document
          .querySelector(".topbar-actions")
          .getBoundingClientRect();
        if (Math.abs(middle(icons) - middle(box)) > 1)
          throw new Error(
            `icons at ${JSON.stringify(icons)}, window buttons at ${JSON.stringify(box)}`,
          );
      },
    );
  }

  async function reopenAgent() {
    await check(
      "reopen the window and reattach to the same Claude process",
      async () => {
        const tab = all('[role="tab"]', terminalTabs()).find((item) =>
          text(item.querySelector(".terminal-tab-name")).startsWith(
            "Claude Code ·",
          ),
        );
        if (!tab) throw new Error("the Claude Code terminal is missing");
        chooseTerminal(tab.dataset.terminal);
        // Scroll before waiting for the restored output, away from capture.
        terminalPanel().scrollIntoView({ block: "start" });
        await shellOutput("ADE18-CLAUDE-alpha-1");
        command(await shellInput(), "prove");
        await shellOutput("ADE18-SAME-yes");
      },
    );
  }

  async function wide() {
    await check(
      "a hidden native WebView still runs asynchronous JavaScript",
      () => call("e2e_hidden_webview"),
    );
    await check(
      "first-run hint lists the scratch repositories beside Add existing",
      async () => {
        const rail = document.getElementById("projects");
        // ADE-114: a core that offers `create_project` folds the path
        // dialog into «Новый проект» (projects.md 11).
        await until(
          "alpha and beta beside «Добавить существующий» or «Новый проект»",
          () =>
            candidates().join(",") === "alpha,beta" &&
            (button("Добавить существующий", rail) ||
              button("Новый проект", rail)),
        );
        if (
          text(rail.querySelector("[data-projects-root-hint]")) !==
          "Папку проектов можно изменить в «Настройках»."
        )
          throw new Error("the first-run Settings hint is missing");
      },
    );
    await shot("first-run-1440");
    await enableTerminalScreenReader();

    await check("add a project from the first-run list", async () => {
      await press("Добавить alpha в adehq");
      await until("alpha in the project list", () =>
        railNames().includes("alpha"),
      );
    });

    await check(
      "the palette opens the real project registration dialog",
      async () => {
        await press("Палитра команд");
        const palette = await until("the open command palette", () =>
          document.querySelector("dialog.command-palette[open]"),
        );
        await until(
          "the palette's new project command",
          () =>
            button("Добавить существующий", palette) ||
            button("Новый проект", palette),
        );
        if (!button("Добавить существующий", palette)) {
          await press("Новый проект", palette);
          const wizard = await until("the new project wizard", () => {
            const found = document.querySelector("section.wizard");
            return shown(found) ? found : null;
          });
          await press("Отмена", wizard);
          await until(
            "the wizard to close",
            () => !shown(document.querySelector("section.wizard")),
          );
          return;
        }
        await press("Добавить существующий", palette);
        const dialog = await until("the new project dialog", () =>
          document.querySelector("dialog.core-dialog[open]"),
        );
        await press("Отмена", dialog);
        await until("the dialog to close", () => !dialog.open);
      },
    );

    await check(
      "add a project by path with «Добавить существующий»",
      async () => {
        // ADE-114: with `create_project` the dialog is the wizard's
        // «Уже есть репозиторий», which starts agents too; the first-run
        // list registers beta alone, as the dialog did.
        if (!button("Добавить существующий")) {
          await press("Добавить beta в adehq");
          return;
        }
        await press("Добавить существующий");
        const dialog = await until("the new project dialog", () =>
          document.querySelector("dialog.core-dialog[open]"),
        );
        const input = dialog.querySelector('input[name="path"]');
        fill(input, `${input.value.replace(/\/+$/, "")}/beta`);
        await press("Добавить", dialog);
        await until("the dialog to close", () => !dialog.open);
      },
    );

    await check(
      "the project list shows both projects from the core",
      async () => {
        await until("alpha and beta in the list", () =>
          railNames().join(",") === "alpha,beta" ? true : null,
        );
        // ADE-73 (d): the path is in each card's tooltip.
        const paths = all("#projects .project-item").map(
          (item) => item.getAttribute("title") ?? "",
        );
        if (!paths.some((path) => path.endsWith("/project/alpha")))
          throw new Error(`no alpha path in ${paths.join(", ")}`);
      },
    );
    await shot("projects-1440");

    await check(
      "the first-run hint closes when every repository is added",
      async () => {
        await until(
          "the hint to close",
          () => !document.querySelector(".first-run"),
        );
      },
    );

    await check(
      "the chrome shows the core's state, not the demo's",
      async () => {
        await until("«Ядро: работает» in the sections footer", () =>
          all(".system-state").filter(shown).map(text).join() ===
          "Ядро: работает"
            ? true
            : null,
        );
        if (document.querySelector(".user-row"))
          throw new Error("the demo owner row is still shown");
      },
    );

    await check("open a shell that stays idle in beta", async () => {
      await openProject("beta");
      await openWorktreeTab();
      await press("Новый терминал", terminalPanel());
      command(await shellInput(), `printf 'beta-%s\\n' idle`);
      await shellOutput("beta-idle");
    });

    // ADE-681: the window's content policy refuses the <style> element in
    // which xterm brings its scrollbar's colours; a browser page has no such
    // policy, so only here is it seen that the app's own styles give them.
    await check("the terminal's scrollbar has its colour", async () => {
      command(await shellInput(), "seq 300; printf 'ADE681-%s\\n' end");
      await shellOutput("ADE681-end");
      const terminal = terminalPanel().querySelector(".terminal-screen");
      const screen = terminal.querySelector(".xterm-screen");
      const { left, top } = screen.getBoundingClientRect();
      const pointer = {
        bubbles: true,
        cancelable: true,
        clientX: left + 20,
        clientY: top + 10,
      };
      // A pointer over the rows keeps the bar on the screen.
      screen.dispatchEvent(new MouseEvent("mouseover", pointer));
      screen.dispatchEvent(
        new WheelEvent("wheel", { ...pointer, deltaY: -300 }),
      );
      const slider = await until("the scrollbar after scrolling back", () =>
        terminal.querySelector(
          ".xterm-scrollbar.xterm-visible > .xterm-slider",
        ),
      );
      const sample = document.createElement("i");
      sample.style.backgroundColor = "var(--terminal-scrollbar)";
      terminal.append(sample);
      const wanted = getComputedStyle(sample).backgroundColor;
      sample.remove();
      const colour = getComputedStyle(slider).backgroundColor;
      if (colour !== wanted || colour === "rgba(0, 0, 0, 0)")
        throw new Error(`the slider is ${colour}, the theme says ${wanted}`);
    });

    // ADE-686: without WebGL xterm draws the rows as page elements and brings
    // their look in styles which the same policy refuses.
    await check("the terminal keeps its look without WebGL", async () => {
      command(
        await shellInput(),
        String.raw`clear; printf '%s|\n' iiiiiiii WWWWWWWW; printf '\033[31m%s\033[0m \033[38;2;255;136;0m%s\033[0m\n' palette own; printf 'ADE686-%s\n' end`,
      );
      await shellOutput("ADE686-end");
      const terminal = terminalPanel().querySelector(".terminal-screen");
      const gl = [...terminal.querySelectorAll("canvas")]
        .map((canvas) => canvas.getContext("webgl2"))
        .find(Boolean);
      if (!gl) throw new Error("the terminal did not start with WebGL");
      // It does not come back, so xterm gives up on it after three seconds.
      gl.getExtension("WEBGL_lose_context").loseContext();
      await until(
        "the terminal without WebGL",
        () => terminal.dataset.renderer === "dom",
      );
      const sample = document.createElement("i");
      sample.style.color = "var(--terminal-red)";
      terminal.append(sample);
      const red = getComputedStyle(sample).color;
      sample.remove();
      // The first redraw comes after the change of the renderer, and each one
      // replaces the elements: find them and read them in the same poll.
      const seen = await until("the rows and the cursor without WebGL", () => {
        const rows = [...terminal.querySelectorAll(".xterm-rows > div")];
        const [narrow, wide, words] = [
          "iiiiiiii|",
          "WWWWWWWW|",
          "palette own",
        ].map((line) => rows.find((row) => row.textContent.trimEnd() === line));
        const cursor = terminal.querySelector(".xterm-rows .xterm-cursor");
        if (!narrow || !wide || !words || !cursor) return null;
        const width = (row) => {
          const range = document.createRange();
          range.selectNodeContents(row.firstElementChild);
          return range.getBoundingClientRect().width;
        };
        const span = (word) =>
          getComputedStyle(
            [...words.children].find((element) => element.textContent === word),
          );
        const { outlineStyle, backgroundColor } = getComputedStyle(cursor);
        return {
          font: span("palette").fontFamily.includes("JetBrains Mono"),
          palette: span("palette").color === red,
          own: span("own").color === "rgb(255, 136, 0)",
          cells: Math.abs(width(narrow) - width(wide)) < 1,
          cursor:
            outlineStyle !== "none" || backgroundColor !== "rgba(0, 0, 0, 0)",
        };
      });
      const missing = Object.keys(seen).filter((part) => !seen[part]);
      if (missing.length)
        throw new Error(`without WebGL these are lost: ${missing.join(", ")}`);
    });

    await openProject("alpha");
    await overviewTelemetry(1440);
    await openWorktreeTab();

    await check("create a worktree and see it appear", async () => {
      await createWorktree("e2e-task");
      await until("the e2e-task worktree, ready", () => {
        const row = worktreeRow("e2e-task");
        return row?.dataset.state === "ready" ? row : null;
      });
    });
    await check("the rail and the header count the new worktree", () =>
      counted("«1 worktree» in the rail and the header", "1 worktree"),
    );
    await shot("worktree-1440");

    await check(
      "Open in IDE selects an editor once and opens both checkouts",
      async () => {
        const label = "Открыть в IDE";
        await press(label, document.querySelector(".project-head"));
        const dialog = await until("the editor picker", () =>
          document.querySelector(".editor-dialog[open]"),
        );
        const field = await until("detected editors", () =>
          dialog.querySelector('[role="combobox"]:not(:disabled)'),
        );
        field.click();
        chooseOption(dialog, (option) => option === "Visual Studio Code");
        await press(label, dialog);
        await until("the editor picker closes", () => !shown(dialog));

        const codeTab = await until("the Code tab", () =>
          all('[role="tab"]').find((tab) => text(tab) === "Код"),
        );
        codeTab.click();
        const code = document.getElementById(
          codeTab.getAttribute("aria-controls"),
        );
        const checkout = await until("the checkout picker", () =>
          code.querySelector('[role="combobox"]'),
        );
        if (document.querySelector(".project-head-ide"))
          throw new Error("the Code tab repeats the header editor action");
        checkout.click();
        chooseOption(code, (option) => option === "e2e-task");
        const worktreeLabel = `${label} · e2e-task`;
        await until("the editor action names the worktree", () =>
          all("button", code).find((button) => text(button) === worktreeLabel),
        );
        await shot("ade-268-code-worktree-1440");
        await press(worktreeLabel, code);
        if (document.querySelector(".editor-dialog[open]"))
          throw new Error("the saved editor was requested again");
        await openWorktreeTab();
      },
    );

    await check(
      "confirm removal of an ignored file and its worktree",
      async () => {
        await worktreeFixture("ade37-add-ignored", "ade37-ignored");
        await removeWithIgnored(
          () => worktreeRow("e2e-task"),
          "e2e-task",
          1440,
        );
      },
    );
    await check("the rail and the header count the removal", () =>
      counted("«нет worktree» in the rail and the header", "нет worktree"),
    );

    await check("recreate the worktree with the same name", async () => {
      await createWorktree("e2e-task");
      await until("the recreated e2e-task worktree, ready", () => {
        const alert = createForm()?.querySelector('.core-error[role="alert"]');
        if (alert) throw new Error(text(alert));
        return worktreeRow("e2e-task")?.dataset.state === "ready";
      });
    });
    await check(
      "a branch with a new commit stays by default and name reuse has a plain Russian error",
      async () => {
        await worktreeFixture("ade37-advance", "ade37-advanced");
        const row = worktreeRow("e2e-task");
        row.querySelector('.wt-row[aria-expanded="false"]')?.click();
        await press("Удалить worktree e2e-task", row);
        const choice = await until("the branch deletion option", () =>
          row.querySelector('.core-confirm input[type="checkbox"]'),
        );
        if (choice.checked)
          throw new Error(
            "branch deletion was selected despite the new commit",
          );
        await press("Да, удалить", row);
        await until(
          "the checkout to go while its branch stays",
          () => !worktreeRow("e2e-task"),
        );
        await createWorktree("e2e-task");
        const alert = await until("the branch-already-exists message", () => {
          const alert = createForm()?.querySelector(
            '.core-error[role="alert"]',
          );
          return text(alert).includes("Такая ветка уже есть") ? alert : null;
        });
        if (text(alert).includes("branch_exists"))
          throw new Error("the error exposes the core code");
      },
    );
    await shot("error-1440");

    await check(
      "a new project shell shows its prompt and takes input",
      async () => {
        const panel = terminalPanel();
        await press("Новый терминал", panel);
        const input = await shellInput();
        await until("the shell prompt before input", () =>
          all(".xterm-accessibility-tree [role=listitem]", panel).some((row) =>
            /[$#]$/.test(text(row)),
          ),
        );
        if (document.activeElement !== input)
          throw new Error("the new shell did not take keyboard focus");
        paste(document.activeElement, `V=ade10p; printf 'pty-%s\\n' "$V"`);
        keyboard(document.activeElement, "Enter", "Enter", 13);
        await shellOutput("pty-ade10p");
      },
    );
    terminalPanel()
      ?.querySelector(".terminal-screen")
      ?.scrollIntoView({ block: "center" });
    await terminalLayout("terminal-1440");
    await shot("terminal-1440");
    await check("full-width PTY at 1440", () => fullWidthTerminal(1440));
    await projectLoad(1440);
    await check(
      "input stays in order while switching terminals",
      typeDuringSwitch,
    );

    await check(
      "returning to a project keeps the selected terminal detached",
      async () => {
        const selected = () => activeTerminal();
        const attachment = () =>
          terminalPanel()?.querySelector(".terminal-screen")?.dataset
            .attachment;
        const first = await until("the first selected terminal", selected);
        await press("Новый терминал", terminalPanel());
        const second = await until("the second selected terminal", () => {
          const id = selected();
          return id && id !== first ? id : null;
        });
        await shellInput();
        await press("Отключить", terminalPanel());
        await until("the second terminal to detach", () => {
          return attachment() === "detached";
        });

        await openProject("beta");
        await openProject("alpha");
        const id = await until("the restored terminal selector", selected);
        const state = await until("the restored attachment state", () => {
          const value = attachment();
          return value === "attaching" ? null : value;
        });
        if (id !== second || state !== "detached")
          throw new Error(
            `expected terminal ${second} detached, got terminal ${id} ${state}`,
          );
        await shot("terminal-selection-detached-1440");

        await press("Подключить", terminalPanel());
        await shellInput();
        await press("Завершить терминал", terminalPanel());
        await until("the first terminal after closing the second", () => {
          return selected() === first;
        });
      },
    );

    const shell = activeTerminal();
    await check("start Claude from the project terminal controls", async () => {
      await pressLaunch("Запустить Claude Code отдельно от агента проекта");
      terminalPanel().scrollIntoView({ block: "start" });
      await shellOutput("ADE18-CLAUDE-alpha-1");
      command(await shellInput(), "remember");
      await shellOutput("ADE18-REMEMBERED");
    });
    await check("Claude output paints after launch", () =>
      agentShot("agent-1440", "ADE18-CLAUDE-alpha-1"),
    );
    await check(
      "Shift+Enter differs by launch kind and the alternate screen receives mouse and shell Ctrl+K",
      async () => {
        const agent = activeTerminal();
        chooseTerminal(shell);
        await alternateScreenInput();
        chooseTerminal(agent);
        const input = await shellInput();
        command(input, "capture-enter");
        await shellOutput("ADE36-claude-enter-ready");
        keyboard(input, "Enter", "Enter", 13, { shiftKey: true });
        const bytes = await until("the raw Claude Shift+Enter capture", () =>
          text(
            terminalPanel().querySelector(".xterm-accessibility-tree"),
          ).match(/ADE36-claude-enter:([\da-f\s]*):end/),
        );
        if (bytes[1].trim() !== "1b 0d")
          throw new Error("Claude PTY received " + JSON.stringify(bytes[1]));
      },
    );
    await check(
      "ADE-1210 a Claude address click opens once and only the drag reaches the PTY",
      addressClickAndDrag,
    );
    await check(
      "a failed Codex launch offers the vendor installation link",
      async () => {
        await pressLaunch("Запустить Codex отдельно от агента проекта");
        const link = await until("the Codex installation link", () => {
          const alert = terminalPanel().querySelector(
            '.core-error[role="alert"]',
          );
          return (
            text(alert).includes("Codex не найден в PATH") &&
            alert.querySelector("a")
          );
        });
        link.click();
      },
    );

    await openSettings("folder");
    await projectsRootSettings(1440);
    await openSettings("notifications");
    await notificationSettings(1440);
    await openSettings("general");
    await shot("settings-terminal-1440");
    await openSettings("access");
    await remotePairing();
    // Last: minimize may hide the window where a compositor honours it.
    await windowFrame();
  }

  async function reopenProjects(width) {
    await check(
      "reopened window: the project list shows both projects",
      async () => {
        await until("alpha and beta in the list", () =>
          railNames().join(",") === "alpha,beta" ? true : null,
        );
        await until(
          "«Добавить существующий» or «Новый проект» in the rail",
          () =>
            ["Добавить существующий", "Новый проект"].some((label) =>
              button(label, document.getElementById("projects")),
            ),
        );
      },
    );
    await check(
      "reopened window: the window buttons stay at the header's top right",
      () => windowButtonsPlaced(),
    );
    await headerHeight();
    await shot(`projects-${width}`);
    await openProject("alpha");
    await shot(`project-${width}`);
    await overviewTelemetry(width);
    await openWorktreeTab();
    // scripts/desktop-e2e.sh added this checkout with Git between the two runs.
    await check(
      "reopened window: a checkout added outside ADE shows when the tab opens",
      async () => {
        await until("the outside checkout, ready and external", () => {
          const row = pathRow("/elsewhere/outside");
          return row?.dataset.state === "ready" &&
            row.dataset.location === "external"
            ? row
            : null;
        });
      },
    );
    await check("reopened window: the header counts the outside checkout", () =>
      counted("«1 worktree» in the header", "1 worktree", false),
    );
    await shot(`outside-${width}`);
    await check(
      "reopened window: remove an external worktree after confirming its path",
      async () => {
        await removeWithIgnored(
          () => pathRow("/elsewhere/outside"),
          "outside",
          width,
        );
      },
    );
    await check("reopened window: the header counts the removal", () =>
      counted("«нет worktree» in the header", "нет worktree", false),
    );
    await check(
      "reopened window: create a worktree and see it appear",
      async () => {
        await createWorktree("phone-task");
        await until("the phone-task worktree, ready", () =>
          worktreeRow("phone-task")?.dataset.state === "ready" ? true : null,
        );
      },
    );
    worktreeRow("phone-task")?.scrollIntoView({ block: "center" });
    await shot(`worktree-${width}`);
    await reopenTerminal();
    await terminalLayout(`terminal-reopened-${width}`);
    await shot(`terminal-reopened-${width}`);
    await check(`full-width PTY at ${width}`, () => fullWidthTerminal(width));
    await projectLoad(width);
    await reopenAgent();
    await check(
      "reopened window: agent terminal controls fit the window",
      () => {
        const panel = terminalPanel();
        const bounds = panel.getBoundingClientRect();
        const controls = all(
          ".terminal-head .terminals-bar > button, .terminal-head .more-menu > button, .terminal-head .terminal-tab, .terminal-head .role-tab-lead button",
          panel,
        ).filter((control) => control.getClientRects().length);
        for (const control of controls) {
          const rect = control.getBoundingClientRect();
          if (
            rect.left < Math.max(0, bounds.left) - 1 ||
            rect.right > Math.min(window.innerWidth, bounds.right) + 1
          )
            throw new Error(`clipped terminal control: ${text(control)}`);
        }
      },
    );
    await check("Claude output paints after switching terminals", () =>
      agentShot(`agent-${width}`, "ADE18-CLAUDE-alpha-1"),
    );
    await check("restart the same Claude terminal after it exits", async () => {
      command(await shellInput(), "exit");
      await until(
        "the ended session",
        () =>
          text(terminalPanel().querySelector(".terminal-status")) ===
          "Сессия завершена",
      );
      await press("Ещё действия", terminalPanel());
      await press("Запустить снова", terminalPanel());
      terminalPanel().scrollIntoView({ block: "start" });
      await shellOutput("ADE18-CLAUDE-alpha-2");
    });
    await check("Claude output paints after restart", () =>
      agentShot(`agent-restarted-${width}`, "ADE18-CLAUDE-alpha-2"),
    );
    await check(
      "launch Claude in the selected worktree from Ctrl+K",
      async () => {
        chooseOption(
          terminalPanel().querySelector(".terminal-checkout"),
          (label) => label.endsWith("/phone-task"),
        );
        await press("Обзор");
        window.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "k",
            code: "KeyK",
            ctrlKey: true,
            bubbles: true,
          }),
        );
        await press(
          "Запустить Claude",
          document.querySelector(".command-palette"),
        );
        await shellOutput("ADE18-CLAUDE-phone-task-1");
      },
    );
    await openSettings("folder");
    await projectsRootSettings(width, { createAfterMove: true });
    await openSettings("notifications");
    await notificationSettings(width);
    await openSettings("access");
    await check(
      "reopened window: browser access is off by default",
      async () => {
        await until("the browser access block, off", () =>
          lanSection()?.querySelector('.lan-state[data-lan="off"]') &&
          lanSection().querySelector('input[role="switch"]:not(:checked)')
            ? true
            : null,
        );
      },
    );
    await shot(`settings-${width}`);
    await remotePairing();
  }

  async function projectsRootSettings(width, { createAfterMove = false } = {}) {
    const settings = () => document.querySelector(".projects-root-settings");
    const displayedRoot = () =>
      text(settings()?.querySelector("[data-projects-root]"));
    let original;
    let next;

    async function save(path) {
      const section = await until("the projects folder settings", settings);
      await press("Изменить папку", section);
      const input = await until("the projects folder path input", () =>
        section.querySelector('input[name="projects-root"]'),
      );
      fill(input, path);
      await press("Сохранить папку", section);
      await until(
        "the accepted projects folder",
        () => displayedRoot() === path,
      );
    }

    await check(
      `change the projects folder and scan its Git repositories at ${width}px`,
      async () => {
        original = await until("the default projects folder", () =>
          displayedRoot().endsWith("/project") ? displayedRoot() : null,
        );
        next = `${original}-second`;
        await save(next);
        await until("gamma in the found repositories", () =>
          button("Добавить gamma в adehq", settings()),
        );
        if (
          settings().querySelector(
            '[data-repository="alpha"], [data-repository="beta"]',
          )
        )
          throw new Error(
            "the old folder's repositories still appear in Settings",
          );
        const bounds = settings().getBoundingClientRect();
        if (bounds.left < 0 || bounds.right > window.innerWidth)
          throw new Error("the projects folder setting overflows the window");
      },
    );
    settings().scrollIntoView({ block: "start" });
    await shot(`projects-root-settings-${width}`);

    await check(
      `mark registered projects outside the new folder at ${width}px`,
      async () => {
        await open("projects");
        await projectList();
        await until(
          "the registered alpha and beta projects marked outside",
          () => {
            const marked = all("#projects .project-item[data-outside-root]");
            return (
              railNames().join(",") === "alpha,beta" &&
              marked.length === 2 &&
              marked.every(
                (row) =>
                  text(row.querySelector(".project-item-root-label")) ===
                  "Вне папки проектов",
              )
            );
          },
        );
      },
    );
    if (createAfterMove) {
      await check(
        "new worktrees use the new folder even for an outside project",
        async () => {
          await openProject("alpha");
          await openWorktreeTab();
          await createWorktree("new-root-task");
          await until(
            "the new worktree under the second projects folder",
            () => {
              const row = pathRow(
                "/project-second/.worktrees/alpha/new-root-task",
              );
              return (
                row?.dataset.state === "ready" &&
                row?.dataset.location === "sibling"
              );
            },
          );
        },
      );
    }
    await check(
      `restore the projects folder after the ${width}px scenario`,
      async () => {
        await openSettings("folder");
        await save(original);
      },
    );
  }

  async function notificationSettings(width) {
    await check(
      `Russian agent notification switches at ${width}px`,
      async () => {
        const group = () =>
          all("section.notification-settings").find(
            (section) =>
              text(section.querySelector("h3")) === "Уведомления об агентах" &&
              shown(section),
          );
        for (const label of [
          "Уведомления на рабочем столе",
          "Уведомления в Telegram",
        ]) {
          const toggle = await until(label, () =>
            all("label", group() ?? document)
              .find(
                (entry) =>
                  text(entry.querySelector(".settings-switch-text > span")) ===
                    label && shown(entry),
              )
              ?.querySelector('input[role="switch"]:not(:disabled)'),
          );
          if (toggle.checked) throw new Error(`${label} should start off`);
          toggle.click();
          await until(`${label} on`, () => toggle.checked && !toggle.disabled);
          toggle.click();
          await until(
            `${label} off`,
            () => !toggle.checked && !toggle.disabled,
          );
        }
      },
    );
  }

  // Names the first part of the pairing link that is not as expected. The link
  // holds a pairing secret, so a failure names the part and never its value.
  function linkProblem(link) {
    const [page, fragment, extra] = link.split("#");
    if (page !== "http://127.0.0.1:47398/") return "page";
    if (fragment === undefined || extra !== undefined) return "fragment";
    const fields = fragment.split("&").map((pair) => pair.split("="));
    const expected = [
      ["v", /^1$/],
      ["n", /^[0-9a-f]{64}$/],
      ["r", /^http%3A%2F%2F127\.0\.0\.1%3A47399$/],
      ["c", /^[A-Za-z0-9_-]{22}$/],
    ];
    if (fields.length !== expected.length) return "number of fields";
    for (const [index, [name, pattern]] of expected.entries()) {
      const [key, value, more] = fields[index];
      if (key !== name || more !== undefined || !pattern.test(value ?? ""))
        return `field ${name}`;
    }
    return null;
  }

  // ADE-43a: the QR block for phone access through the relay. The relay in
  // config.toml is a loopback port where nothing listens, so the endpoint stays
  // connecting while the offer is shown; the phone side is ADE-43b's e2e.
  async function remotePairing() {
    const width = window.innerWidth;
    const remote = () => document.querySelector("section.remote");
    await check(`${width}: show a pairing QR code for the phone`, async () => {
      const offer = await until("the QR button", () => {
        const found = remote()?.querySelector("[data-remote-offer]");
        return found && !found.disabled ? found : null;
      });
      const before = remote().querySelector("input[readonly]")?.value ?? null;
      offer.click();
      const link = await until("a fresh pairing link", () => {
        const value = remote()?.querySelector("input[readonly]")?.value;
        return value && value !== before ? value : null;
      });
      const wrong = linkProblem(link);
      if (wrong)
        throw new Error(`the pairing link's ${wrong} is not as expected`);
      const size = remote().querySelector("[data-remote-qr]")?.viewBox.baseVal;
      if (!size || size.width < 29) throw new Error("no QR code drawn");
      await until("the typed code", () =>
        /^\d{6}$/.test(
          text(remote().querySelector("[data-remote-code]")).replace(/\s/g, ""),
        )
          ? true
          : null,
      );
      await until("the endpoint started", () =>
        remote().querySelector(
          '.remote-state[data-remote="connecting"], .remote-state[data-remote="online"]',
        ),
      );
    });
    // The window checks that follow measure the header where it was, so every
    // container the block scrolls into view goes back afterwards.
    const scrolled = [];
    for (let node = remote(); node; node = node.parentElement)
      scrolled.push([node, node.scrollTop]);
    remote().scrollIntoView({ block: "start" });
    await shot(`remote-qr-${width}`);
    for (const [node, top] of scrolled) node.scrollTop = top;
  }

  async function open(section) {
    const link = () =>
      all(".section-link").find(
        (element) =>
          shown(element) &&
          (new URL(element.href).searchParams.get("section") ?? "projects") ===
            section,
      );
    if (!link()) {
      const menu = await until("the closed sections menu", () =>
        document.querySelector('.topbar-menu[aria-expanded="false"]'),
      );
      menu.click();
    }
    (await until(`the ${section} rail link`, link)).click();
  }

  // ADE-73: Настройки has its own sections (Общие, Аккаунты, Уведомления,
  // Доступ, Папка проектов); each block is found in its section.
  async function openSettings(id) {
    if (new URLSearchParams(location.search).get("section") !== "settings")
      await open("settings");
    const link = () =>
      all(".settings-link").find(
        (element) => shown(element) && element.dataset.settingsSection === id,
      );
    // A phone shows one section at a time and the list behind «Назад».
    const back = document.querySelector(".settings-back");
    if (!link() && shown(back)) back.click();
    (await until(`the ${id} settings link`, link)).click();
    await until(`the ${id} settings section`, () =>
      document.querySelector(`.settings-section[data-settings="${id}"]`),
    );
  }

  async function startAtLogin(mode) {
    await openSettings("general");
    const row = document.querySelector(".start-at-login-settings");
    const loginSwitch = () =>
      row?.querySelector('input[role="switch"]:not(:disabled)');
    const enabling = mode === "enable";
    const capturing = mode === "capture";
    await check(
      capturing
        ? `Settings shows enabled start at login at ${window.innerWidth}px`
        : `Settings ${mode}s start at login at ${window.innerWidth}px`,
      async () => {
        const input = await until("start at login state from the core", () => {
          const input = loginSwitch();
          return shown(input) && input.checked === !enabling ? input : null;
        });
        const bounds = row.getBoundingClientRect();
        if (
          !text(row).includes("Запускать при входе в систему") ||
          bounds.left < 0 ||
          bounds.right > window.innerWidth
        )
          throw new Error(
            "the Russian start at login switch must fit in Settings",
          );
        if (capturing) return;
        input.click();
        await until("updated start at login state", () => {
          const input = loginSwitch();
          return input && input.checked === enabling;
        });
      },
    );
    await shot(`settings-start-at-login-${window.innerWidth}`);
  }

  async function captureSettingsSections() {
    const width = window.innerWidth;
    for (const id of [
      "general",
      "accounts",
      "notifications",
      "access",
      "cli",
      "folder",
      "developer",
    ]) {
      if (id === "developer") {
        await openSettings("general");
        const toggle = await until("developer setting", () =>
          document.querySelector(
            ".developer-mode-setting input:not(:disabled)",
          ),
        );
        if (!toggle.checked) toggle.click();
      }
      await openSettings(id);
      await check("Settings " + id + " fits at " + width + "px", () => {
        const section = document.querySelector('[data-settings="' + id + '"]');
        if (!shown(section) || section.scrollWidth > section.clientWidth + 1)
          throw new Error("the Settings section overflows its column");
        if (
          width >= 1200 &&
          !shown(document.querySelector(".workspace > .sections"))
        )
          throw new Error("the left rail is hidden");
        if (
          width === 1024 &&
          shown(document.querySelector(".workspace > .sections"))
        )
          throw new Error("the left rail did not fold");
      });
      document.querySelector(".shell")?.scrollTo(0, 0);
      window.scrollTo(0, 0);
      await shot("ade-208-settings-" + id + "-" + width);
      if (width === 1024) {
        const menu = document.querySelector(".topbar-menu");
        if (!shown(menu)) throw new Error("the sections menu is hidden");
        menu.click();
        const drawer = await until("the open sections drawer", () =>
          document.querySelector("dialog.drawer[open]"),
        );
        await shot("ade-208-settings-" + id + "-1024-drawer");
        drawer.close();
        await until(
          "the closed sections drawer",
          () => menu.getAttribute("aria-expanded") === "false",
        );
      }
    }
  }

  // ADE-114: the wizard's parts, for the runs below.
  const wizardBox = () => document.querySelector("section.wizard");
  const wizardField = (label) => {
    const found = all("label", wizardBox() ?? document).find(
      (item) => text(item) === label,
    );
    return found ? document.getElementById(found.htmlFor) : null;
  };
  const wizardQuestion = (words) =>
    all("h3", wizardBox() ?? document).find(
      (item) => shown(item) && text(item) === words,
    );
  const agentsPanel = () => {
    const tab = all('[role="tab"]').find(
      (item) =>
        text(item) === "Агенты" &&
        item.getAttribute("aria-selected") === "true",
    );
    const panel =
      tab && document.getElementById(tab.getAttribute("aria-controls"));
    return shown(panel) ? panel : null;
  };
  const pmRow = () =>
    all("button.agent-row", agentsPanel() ?? document).find(
      (row) => text(row.querySelector(".agent-row-name")) === "PM",
    );
  const leadWaits = () =>
    text(
      agentsPanel()?.querySelector('.agent-row-waiting[data-role-key="lead"]'),
    ).includes("Ждёт запуска");
  const planWrites = () =>
    all(".wizard-writes li", wizardBox() ?? document).map(text);
  const creationRow = (name) =>
    all("#projects .creation-item").find(
      (row) =>
        shown(row) && text(row.querySelector(".project-item-name")) === name,
    ) ?? null;

  /**
   * The project list: on a phone it is behind «Все проекты». Waits for the
   * section to render, since a section opened a moment ago shows neither yet.
   */
  async function projectList() {
    const rail = () => document.getElementById("projects");
    const way = await until("the project list or «Все проекты»", () =>
      shown(rail()) ? "shown" : button("Все проекты") ? "back" : null,
    );
    if (way === "back") await press("Все проекты");
    return until("the project list", () => (shown(rail()) ? rail() : null));
  }

  /** Opens «Новый проект» and answers the name, code and agents steps. */
  async function wizardSteps(name, key, options = {}) {
    await press("Новый проект", await projectList());
    await until("the wizard", () => shown(wizardBox()));
    fill(await until("the name field", () => wizardField("Название")), name);
    // The folder follows the name once the draft has updated.
    await until(
      `the folder ${key}`,
      () => wizardField("Имя папки латиницей")?.value === key,
    );
    for (const [words, step] of [
      ["Как назовём проект?", "1-name"],
      ["Где лежит код?", "2-code"],
      ["Кто будет в команде?", "3-agents"],
    ]) {
      await until(`the question «${words}»`, () => wizardQuestion(words));
      if (step === "3-agents" && options.account) {
        // The PM's account by name, so the run knows which one signs out.
        const member = await until("the PM's row", () =>
          wizardBox()?.querySelector('li.wizard-member[data-agent="pm"]'),
        );
        await press("Настроить: PM", member);
        const label = await until("the PM's account field", () =>
          all("label", member).find((item) => text(item) === "Аккаунт"),
        );
        chooseOption(label.parentElement, (value) => value === options.account);
        await until("the chosen account in the summary", () =>
          text(member.querySelector(".wizard-member-model")).endsWith(
            options.account,
          ),
        );
      }
      if (step === "3-agents" && options.role) {
        // A standing role that waits (projects.md 1): area, reason, first task.
        await press("Добавить роль", wizardBox());
        const form = await until("the role form", () =>
          wizardBox()?.querySelector(".wizard-add-role"),
        );
        const reason = await until("the reason field", () =>
          all("label", form).find(
            (item) => text(item) === "Почему роль постоянная",
          ),
        );
        chooseOption(reason.parentElement, (value) =>
          value.startsWith("Согласования с вами"),
        );
        const task = await until("the first task field", () =>
          form.querySelector("textarea"),
        );
        Object.getOwnPropertyDescriptor(
          HTMLTextAreaElement.prototype,
          "value",
        ).set.call(task, "Собери макет главной");
        task.dispatchEvent(new Event("input", { bubbles: true }));
        await press("Да, добавить роль", form);
        await until("the design role in the team", () =>
          text(
            wizardBox()?.querySelector(
              'li.wizard-member[data-agent="added-0"]',
            ),
          ).includes("постоянная: согласования с вами"),
        );
      }
      if (options.shots) await shot(`${options.shots}-${step}`);
      await press("Далее", wizardBox());
    }
  }

  /** The plan's writes once it has arrived without problems. */
  async function cleanPlan() {
    const lines = await until("the plan's writes", () => {
      const found = planWrites();
      return found.some((line) => line.startsWith("Запустит «PM»"))
        ? found
        : null;
    });
    const problems = wizardBox()?.querySelector(".wizard-problems");
    if (problems) throw new Error(`the plan has problems: ${text(problems)}`);
    return lines;
  }

  /** «Агенты» of the project made, with ПМ started and Разработка waiting. */
  async function teamStarted(name) {
    await until(
      `«Агенты» of ${name}`,
      () =>
        text(document.getElementById("project-title")) === name &&
        agentsPanel(),
      60_000,
    );
    await until(
      "ПМ started and Разработка waiting",
      () =>
        ["running", "waiting_input"].includes(pmRow()?.dataset.state) &&
        leadWaits(),
      60_000,
    );
  }

  /**
   * ADE-114: «Новый проект» on the real core, after the single-agent run made
   * a Claude Code account. The four steps with a key per width (the second
   * run never meets the first one's folder), the core's plan with ADE's own
   * identity (the scratch home sets none), one «Да», then «Агенты» with ПМ
   * working and Разработка waiting, read from `role.list`. The window notes
   * the target; scripts/desktop-e2e.sh then checks its one commit and trailer.
   */
  async function newProject(width) {
    const name = `E2E new ${width}`;
    const key = `e2e-new-${width}`;
    // At 1440 the team gets a standing role too, which the core plans and
    // writes as a waiting role with its area, reason and first task.
    const role = width === 1440;
    await check(`${width}: the name, code and agents steps`, () =>
      wizardSteps(name, key, { shots: `new-project-${width}`, role }),
    );
    await check(`${width}: the core's plan with ADE's identity`, async () => {
      const lines = await cleanPlan();
      const target =
        lines
          .find((line) => line.startsWith("Создаст папку /"))
          ?.replace("Создаст папку ", "") ?? "";
      if (!target.endsWith(`/${key}`))
        throw new Error(`the target is «${target}»`);
      if (
        !lines.some((line) =>
          line.startsWith("Сделает пустой первый коммит от ADE <"),
        )
      )
        throw new Error(`the first commit's author: ${lines.join(" | ")}`);
      if (
        role &&
        !lines.some(
          (line) =>
            line.startsWith("Design:") &&
            line.includes("постоянная: согласования с вами; с первым заданием"),
        )
      )
        throw new Error(`the standing role: ${lines.join(" | ")}`);
      await shot(`new-project-${width}-4-plan`);
      await call("e2e_note", { name: `new-project-${width}`, text: target });
      await press("Да, создать", wizardBox());
    });
    await check(`${width}: the steps run and «Агенты» opens`, async () => {
      await until(
        "the creation's steps or the new project",
        () =>
          shown(wizardBox()?.querySelector(".wizard-progress")) ||
          agentsPanel(),
      );
      if (shown(wizardBox()?.querySelector(".wizard-progress")))
        await shot(`new-project-${width}-5-progress`);
      await teamStarted(name);
    });
    await check(`${width}: ПМ works, Разработка waits`, async () => {
      if (pmRow()?.dataset.state !== "running") {
        // The fixture waits for a first line after its SessionStart; the
        // PM's terminal is the project's only one.
        const input = await until("the PM's terminal", () => {
          const panel = terminalPanel();
          const box = panel?.querySelector("textarea.xterm-helper-textarea");
          return button("Отключить", panel) && shown(box) ? box : null;
        });
        command(input, "hello");
        (
          await until("the Agents tab", () =>
            all('[role="tab"]').find((tab) => text(tab) === "Агенты"),
          )
        ).click();
      }
      await until(
        "ПМ working",
        () => pmRow()?.dataset.state === "running" && leadWaits(),
        30_000,
      );
      if (role)
        await until("Дизайн waiting", () =>
          text(
            agentsPanel()?.querySelector(
              '.agent-row-waiting[data-role-key="design"]',
            ),
          ).includes("Ждёт запуска"),
        );
      agentsPanel().scrollIntoView({ block: "start" });
      await shot(`new-project-${width}-6-agents`);
    });
    await check(`${width}: the project is in Projects`, async () => {
      await projectList();
      await until(`${name} in the list`, () => railNames().includes(name));
      await shot(`new-project-${width}-7-projects`);
    });
  }

  /** Has the core read an account's sign-in now, from «Аккаунты». */
  async function checkSignIn(label, wanted) {
    await openSettings("accounts");
    const row = () =>
      all("li.account").find((item) => button(`Действия: ${label}`, item));
    await press(`Действия: ${label}`, await until(`the account ${label}`, row));
    await press("Проверить вход", row());
    await until(`the sign-in of ${label}`, () =>
      wanted(row()?.querySelector(".account-chip")?.dataset.state ?? ""),
    );
  }

  /**
   * ADE-114 on the real core: a start refused after the «Да» (projects.md
   * 7.3). scripts/desktop-e2e.sh pauses each creation after its registration
   * (ADE_TEST_CREATE_FAULT) and signs the fixture account out meanwhile; the
   * window has the core read that with «Проверить вход», so the PM's start is
   * refused for its account. The first creation then starts on another
   * account with «Выбрать аккаунт» (`project.create_choose_account`); the
   * second is cancelled, lists its folder and is dismissed. Each part is a
   * window of its own: `part` is "choose" or "cancel".
   */
  async function newProjectFails(part) {
    const account = "Claude рабочий";
    const spare = "Запасной";
    /** One creation from «Да» to its failed start, the creation row open. */
    async function failsAtStart(name, key, round) {
      await check(`${round}: the plan for ${name} on ${account}`, async () => {
        await open("projects");
        await wizardSteps(name, key, { account });
        const lines = await cleanPlan();
        if (!lines.some((line) => line.includes(`, ${account}, `)))
          throw new Error(`the PM's account: ${lines.join(" | ")}`);
        await call("e2e_note", {
          name: `new-project-${key}`,
          text:
            lines
              .find((line) => line.startsWith("Создаст папку /"))
              ?.replace("Создаст папку ", "") ?? "",
        });
        await press("Да, создать", wizardBox());
      });
      await check(`${round}: ${account} signs out while it waits`, async () => {
        await call("e2e_wait", {
          name: `create-paused-${round}`,
          timeoutMs: 60_000,
        });
        await checkSignIn(account, (state) => state === "signed_out");
        await call("e2e_note", { name: `create-checked-${round}`, text: "" });
      });
      await check(`${round}: the start fails for the account`, async () => {
        await open("projects");
        const row = await until(
          `the failed creation row of ${name}`,
          () => {
            const found = creationRow(name);
            return found?.dataset.state === "failed" ? found : null;
          },
          60_000,
        );
        await shot(`new-project-${key}-1-rows`);
        row.click();
        const failure = await until("the failed step", () => {
          const found = wizardBox()?.querySelector(".wizard-failure");
          return shown(found) ? found : null;
        });
        // The reason the core gives is logged; the stand-in spec pins it.
        await log(`${round}: the failed step says «${text(failure)}»`);
        if (
          !text(failure).includes("«PM» не запущен") ||
          !button("Выбрать аккаунт", failure)
        )
          throw new Error(`the failure: ${text(failure)}`);
        await shot(`new-project-${key}-2-failed`);
      });
    }

    if (part === "choose") {
      await failsAtStart("E2E choose", "e2e-choose", 1);
      await check(
        "1: «Выбрать аккаунт» starts the PM on another one",
        async () => {
          await press("Выбрать аккаунт", wizardBox());
          const label = await until("the account picker", () =>
            all("label", wizardBox() ?? document).find(
              (item) => text(item) === "Аккаунт для «PM»",
            ),
          );
          chooseOption(label.parentElement, (value) => value === spare);
          await until("the plan on the other account", () =>
            planWrites().some((line) => line.includes(`, ${spare}, `)),
          );
          if (!planWrites().some((line) => line.endsWith("сделано")))
            throw new Error(`no done step: ${planWrites().join(" | ")}`);
          await shot("new-project-e2e-choose-3-choose");
          await press("Да, запустить", wizardBox());
          await teamStarted("E2E choose");
          await shot("new-project-e2e-choose-4-agents");
        },
      );
      return;
    }

    await check("2: the account is usable again", async () => {
      await call("e2e_note", { name: "create-again", text: "" });
      await call("e2e_wait", { name: "create-armed", timeoutMs: 30_000 });
      await checkSignIn(account, (state) => state && state !== "signed_out");
    });
    await failsAtStart("E2E cancel", "e2e-cancel", 2);
    await check("2: «Отменить создание» lists the folder left", async () => {
      await press("Отменить создание", wizardBox());
      const note = await until("the cancelled creation", () => {
        const found = wizardBox()?.querySelector(".wizard-cancelled");
        return shown(found) ? found : null;
      });
      if (!text(note).includes("/e2e-cancel"))
        throw new Error(`the folder left: ${text(note)}`);
      await shot("new-project-e2e-cancel-3-cancelled");
      await press("Скрыть", wizardBox());
      await until("the wizard to close", () => !shown(wizardBox()));
      await open("projects");
      await projectList();
      // The list is drawn (the first creation is in it) and has neither the
      // dismissed creation's row nor its removed registration.
      await until(
        "no row of the dismissed creation",
        () =>
          railNames().includes("E2E choose") &&
          !creationRow("E2E cancel") &&
          !railNames().includes("E2E cancel"),
      );
      await shot("new-project-e2e-cancel-4-projects");
    });
  }

  const lanSection = () => document.querySelector("section.lan");

  async function enableTerminalScreenReader() {
    // The native scenario reads xterm's accessibility tree with either renderer.
    await openSettings("general");
    const mode = document.querySelector(".terminal-screen-reader input");
    if (mode && !mode.checked) mode.click();
    await open("projects");
  }
  const deviceRow = (name) =>
    all(".lan-device", lanSection() ?? document).find(
      (row) => text(row.querySelector(".lan-device-name")) === name,
    ) ?? null;
  const device = "Телефон e2e";

  // ADE-26: the second browser is ui/e2e-lan/lan.spec.ts in a container that
  // scripts/desktop-e2e.sh starts beside this window; they meet through
  // e2e_note and e2e_wait.
  async function lanAccess() {
    await openSettings("access");
    // ADE-130: scripts/desktop-e2e.sh picks a port that is free when this run
    // starts; a fixed one can be held by another program on a shared runner.
    const lanPort = String(globalThis.ADE_E2E_LAN_PORT ?? "");
    if (!/^\d+$/.test(lanPort) || Number(lanPort) < 1024)
      throw new Error(`ADE_E2E_LAN_PORT is not a usable port: «${lanPort}»`);
    let url;
    await check(`turn on browser access on port ${lanPort}`, async () => {
      const section = await until("the browser access block", () => {
        const found = lanSection();
        return found?.querySelector('input[role="switch"]:not(:disabled)')
          ? found
          : null;
      });
      const port = section.querySelector(".lan-port input");
      fill(port, lanPort);
      await press("Сохранить порт", section);
      if (button("Подтвердить изменение доступа", section))
        throw new Error("saving the port while access is off asked to confirm");
      // Saved once the core answered: the switch is enabled again and the
      // field shows the stored port.
      await until(`port ${lanPort} saved`, () =>
        port.value === lanPort &&
        button("Сохранить порт", section)?.disabled &&
        section.querySelector('input[role="switch"]:not(:disabled)')
          ? true
          : null,
      );
      section.querySelector('input[role="switch"]').click();
      await press("Подтвердить изменение доступа", section);
      const listening = new RegExp(`^http://[0-9.]+:${lanPort}/$`);
      url = await until(
        "the listener's addresses",
        () => {
          const state = section.querySelector(".lan-state");
          if (state?.dataset.lan === "failed")
            throw new Error(`the listener failed: ${text(state)}`);
          const first = text(section.querySelector(".lan-url"));
          return state?.dataset.lan === "listening" && listening.test(first)
            ? first
            : null;
        },
        20_000,
      );
    });
    await check(
      "changing the port while listening asks to confirm",
      async () => {
        const section = lanSection();
        const port = section.querySelector(".lan-port input");
        const otherPort =
          Number(lanPort) === 65535 ? 65534 : Number(lanPort) + 1;
        fill(port, String(otherPort));
        await press("Сохранить порт", section);
        await until("a confirmation for the new listener port", () =>
          button("Подтвердить изменение доступа", section),
        );
        await press("Отмена", section);
        fill(port, lanPort);
      },
    );
    await check("show a one-time pairing code", async () => {
      await press("Показать код", lanSection());
      const code = await until("the pairing code", () => {
        const value = text(
          lanSection()?.querySelector("[data-lan-code]"),
        ).replace(/\s/g, "");
        return /^\d{6}$/.test(value) ? value : null;
      });
      await call("e2e_note", {
        name: "pairing",
        text: JSON.stringify({ url, code }),
      });
    });
    await shot("lan-code-1440");
    await check(
      "a second browser pairs and its device shows online",
      async () => {
        const paired = await call("e2e_wait", {
          name: "paired",
          timeoutMs: 75_000,
        });
        if (paired.trim() !== "ok") throw new Error(`the browser: ${paired}`);
        await until("the paired device, online", () =>
          text(deviceRow(device)).includes("сейчас в сети") ? true : null,
        );
      },
    );
    deviceRow(device)?.scrollIntoView({ block: "center" });
    await shot("lan-device-1440");
    await check("disconnect the device", async () => {
      await press(`Отключить «${device}»`, lanSection());
      await until("the device to leave the list", () => !deviceRow(device));
      await call("e2e_note", { name: "revoked", text: "" });
    });
    await check(
      "the second browser is refused after the disconnect",
      async () => {
        const outcome = await call("e2e_wait", {
          name: "refused",
          timeoutMs: 25_000,
        });
        if (outcome.trim() !== "ok") throw new Error(`the browser: ${outcome}`);
      },
    );
    await check("turn off browser access without confirmation", async () => {
      const section = lanSection();
      section.querySelector('input[role="switch"]').click();
      if (button("Подтвердить изменение доступа", section))
        throw new Error("turning off browser access asked to confirm");
      await until("the listener to be off", () => {
        const state = section.querySelector(".lan-state");
        return state?.dataset.lan === "off";
      });
    });
  }

  if (await usageResumed()) {
    await call("e2e_finish", { failures });
    return;
  }
  if (await tasksResumed()) {
    await call("e2e_finish", { failures });
    return;
  }

  try {
    await log(
      `window ${window.innerWidth}x${window.innerHeight} navigator.language=${navigator.language}`,
    );
    if (globalThis.ADE_E2E_NOTICES === "start") await liveOnRow();
    else await live();
    if (messagesRun)
      await check("WebKit's own language is English (LC_CTYPE)", () => {
        if (!navigator.language.startsWith("en"))
          throw new Error(`navigator.language is ${navigator.language}`);
      });
    await check(
      `the interface follows the system locale (${expectedLanguage}) with no saved choice`,
      systemLanguage,
    );
    if (
      expectedLanguage === "ru" &&
      !messagesRun &&
      (globalThis.ADE_E2E_REOPEN_PROJECTS ||
        globalThis.ADE_E2E_REOPEN_ONLY ||
        globalThis.ADE_E2E_LAN)
    ) {
      await enableTerminalScreenReader();
    }
    if (globalThis.ADE_E2E_DISPLAY_PASS) {
      await globalThis.ADE_E2E_DISPLAY_PASS({
        all,
        call,
        open,
        openProject,
        openSettings,
        openTaskRow,
        projectPanel,
        shown,
        taskPart,
        text,
        until,
      });
    } else if (globalThis.ADE_E2E_AUTOSTART) {
      await startAtLogin(globalThis.ADE_E2E_AUTOSTART);
      await captureSettingsSections();
    } else if (globalThis.ADE_E2E_NEW_PROJECT_FAILS)
      await newProjectFails(globalThis.ADE_E2E_NEW_PROJECT_FAILS);
    else if (globalThis.ADE_E2E_NEW_PROJECT)
      await newProject(window.innerWidth);
    else if (globalThis.ADE_E2E_KEYS) await terminalKeys();
    else if (globalThis.ADE_E2E_SINGLE) {
      await singleAgent(window.innerWidth);
      await usageViews();
    } else if (globalThis.ADE_E2E_SANDBOX)
      await sandboxProject(window.innerWidth);
    else if (globalThis.ADE_E2E_OVERVIEW) await overviewTeam(window.innerWidth);
    else if (globalThis.ADE_E2E_TASKS) await tasksFlow(window.innerWidth);
    else if (globalThis.ADE_E2E_NOTICES)
      await noticePresses(globalThis.ADE_E2E_NOTICES);
    else if (messagesRun) await messages();
    else if (expectedLanguage === "en") await english();
    else if (globalThis.ADE_E2E_REOPEN_ONLY) {
      await openProject("alpha");
      await openWorktreeTab();
      await reopenTerminal();
      await reopenAgent();
    } else if (globalThis.ADE_E2E_LAN) await lanAccess();
    else if (globalThis.ADE_E2E_REOPEN_PROJECTS)
      await reopenProjects(window.innerWidth);
    else await wide();
  } catch (error) {
    if (!(error instanceof Stop)) {
      failures += 1;
      await log(`fail scenario: ${error?.message ?? error}`);
    }
    const prefix = globalThis.ADE_E2E_DISPLAY_PASS
      ? `${expectedLanguage}-`
      : globalThis.ADE_E2E_LAN
        ? "lan-"
        : "";
    await shot(`failed-${prefix}${window.innerWidth}`);
  }
  await call("e2e_finish", { failures });
})();
