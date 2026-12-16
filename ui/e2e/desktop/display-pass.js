// Loaded before real-core.js by the hosted desktop runner.
globalThis.ADE_E2E_DISPLAY_PASS = async ({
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
}) => {
  const lang = globalThis.ADE_E2E_LANGUAGE;
  const width = window.innerWidth;
  const fixture = JSON.parse(
    await call("e2e_wait", {
      name: "display-pass-ready",
      timeoutMs: 5_000,
    }),
  );
  const labels =
    lang === "ru"
      ? {
          overview: "Обзор",
          tasks: "Задачи",
          team: "Агенты",
          terminals: "Терминалы",
          models: "Модели",
        }
      : {
          overview: "Overview",
          tasks: "Tasks",
          team: "Agents",
          terminals: "Terminals",
          models: "Models",
        };
  const marks = [];

  const visible = (selector) => all(selector).find(shown);
  const requireView = (selector) => until(selector, () => visible(selector));
  const requireText = (selector, label) =>
    until(label, () =>
      all(selector).find((item) => shown(item) && text(item).includes(label)),
    );
  const switchProject = async (name) => {
    await open("projects");
    const navigation = await until(
      "the project list or back button",
      () => visible("#projects") ?? visible(".project-page .back"),
    );
    if (navigation.matches(".back")) navigation.click();
    await openProject(name);
  };
  const selectCompanionTerminal = async (id) => {
    const tab = `button[data-terminal="${id}"]`;
    (await requireView(tab)).click();
    await requireView(`${tab}[aria-selected="true"]`);
  };
  const attachedScreen =
    '.role-view-terminal .terminal-screen[data-attachment="attached"]';
  const longAccount = "InternationalAccessibilityVerificationAccount";

  async function checkPhoneRoster(roster) {
    if (width !== 390) return;
    const account = await requireView(
      `${roster} .agent-row-account[title="${longAccount}"]`,
    );
    const row = account.closest(".agent-row");
    const name = row?.querySelector(".agent-row-name-text");
    const number = row?.querySelector(".agent-row-number");
    if (
      !name ||
      name.scrollWidth <= name.clientWidth ||
      !number ||
      text(number) !== "2" ||
      Math.abs(
        number.getBoundingClientRect().top - name.getBoundingClientRect().top,
      ) > 1
    )
      throw new Error(
        "the numbered role must ellipsize only its name on one line",
      );
    const style = getComputedStyle(account);
    if (
      text(account) !== longAccount ||
      style.whiteSpace !== "nowrap" ||
      style.textOverflow !== "ellipsis"
    )
      throw new Error("the long roster account must stay on one line");
  }
  const usageScope = (scope, by = null) => {
    const url = new URL(location.href);
    for (const [key, value] of Object.entries({ scope, by })) {
      if (value) url.searchParams.set(key, value);
      else url.searchParams.delete(key);
    }
    history.pushState(null, "", url);
    window.dispatchEvent(new PopStateEvent("popstate"));
  };
  const paneTop = () => {
    for (const scroller of all(".pane, .project-body, .shell"))
      scroller.scrollTop = 0;
    window.scrollTo(0, 0);
  };

  async function capture(name, selector, { scroll = false } = {}) {
    try {
      const target = await requireView(selector);
      if (scroll) target.scrollIntoView({ block: "start" });
      else paneTop();
      await document.fonts.ready;
      await new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
      const filename = `${lang}-${width}-${name}`;
      if (!(await call("e2e_shot", { name: filename })))
        throw new Error("no display capture");
      const clipped = all(
        "h2, h3, h4, .board-card-title, .agent-row-name-text, .agent-row-account, .usage-name, .settings-link-title",
        target,
      ).filter(
        (el) =>
          shown(el) &&
          el.scrollWidth > el.clientWidth + 1 &&
          el.clientWidth > 0 &&
          getComputedStyle(el).display !== "inline",
      );
      marks.push({
        file: filename + ".png",
        target: selector,
        clipped: clipped.map(text).filter(Boolean).slice(0, 10),
      });
    } finally {
      // Retain the inventory even if a later screen fails to render.
      await call("e2e_note", {
        name: `display-pass-${lang}-${width}-inventory`,
        text: JSON.stringify(marks, null, 2),
      });
    }
  }

  await openProject(fixture.sandbox);
  if (width === 390) {
    for (const selector of [".app-header.topbar", ".project-head"]) {
      const style = getComputedStyle(await requireView(selector));
      if (
        style.position !== "sticky" ||
        !style.backgroundColor.startsWith("rgb(")
      )
        throw new Error(`${selector} must be sticky with an opaque background`);
    }
  }
  if (width >= 1024 && !visible("#projects"))
    throw new Error("the project list is closed at desktop width");
  if (width >= 1200 && !visible(".workspace > .sections"))
    throw new Error("the sections rail is closed at wide desktop width");

  await projectPanel(labels.team);
  await capture("full-team", ".roster-table[data-live]");
  await projectPanel(labels.overview);
  await until("the PM's question", () =>
    all(".ov-question").find(
      (row) => shown(row) && text(row).includes(fixture.question),
    ),
  );
  await capture("full-overview", ".project-page .ov-question", {
    scroll: true,
  });

  await projectPanel(labels.tasks);
  (await requireView(".sprint-picker button")).click();
  (
    await requireText('[role="option"]', "Counter and keyboard release")
  ).click();
  await capture("full-board", ".built-in-board");
  await capture("full-sprint", ".sprint-header", { scroll: true });
  await openTaskRow(fixture.key, fixture.title);
  await capture("full-task", ".task-detail");
  for (const [name, part, ready] of [
    ["mail", "messages", ".thread"],
    ["review", "review", ".review-entries"],
    ["checks", "checks", ".check-attempts"],
    ["merge", "merge", ".merge-commits"],
  ]) {
    await until(part, () => taskPart(`task-${part}`)?.querySelector(ready));
    await capture(`full-${name}`, `[data-part="task-${part}"]`, {
      scroll: true,
    });
  }

  const boardBack = await requireView(".task-detail .team-back");
  boardBack.click();
  (await requireView(".sprint-picker button")).click();
  const allTasks = lang === "ru" ? "Все задачи" : "All tasks";
  (await requireText('[role="option"]', allTasks)).click();
  await openTaskRow(fixture.worst.key, fixture.worst.title);
  if (width === 390) {
    const title = await requireView(".task-detail h3[data-view-title]");
    const style = getComputedStyle(title);
    if (
      style.overflowWrap !== "normal" ||
      style.wordBreak !== "normal" ||
      style.textOverflow !== "ellipsis" ||
      title.scrollWidth <= title.clientWidth
    )
      throw new Error("the long task title must wrap at words and ellipsize");
  }
  await capture("worst-task", ".task-detail");
  for (const part of ["messages", "review", "checks", "merge"]) {
    await until(part, () => taskPart(`task-${part}`));
    await capture(`worst-${part}`, `[data-part="task-${part}"]`, {
      scroll: true,
    });
  }
  (await requireView(".task-detail .team-back")).click();
  await capture("worst-board", ".built-in-board");

  await projectPanel(labels.terminals);
  const limit = await until("the sandbox worker with a limit", () =>
    all(".project-terminal-actions button").find(
      (button) => shown(button) && text(button).startsWith("Разработчик 2"),
    ),
  );
  limit.click();
  await capture("full-role-terminal", attachedScreen, {
    scroll: width === 390,
  });
  await capture("full-role-sandbox-limit-state", ".project-terminals");

  await open("agents");
  await requireView(".global-roster a.agent-row");
  await capture(
    "full-agents",
    '.global-roster-group[data-project="ade-sandbox"]',
    { scroll: true },
  );
  await capture("worst-agents", ".global-roster");
  await checkPhoneRoster(
    '.global-roster-group[data-project="keyboard-verification"]',
  );
  await capture(
    "worst-agents-long-roles",
    '.global-roster-group[data-project="keyboard-verification"]',
    { scroll: true },
  );
  await capture(
    "empty-agents",
    '.global-roster [data-project="empty-project"]',
    { scroll: true },
  );

  await switchProject(fixture.companion);
  await projectPanel(labels.team);
  await checkPhoneRoster(".roster-table[data-live]");
  await capture("worst-team", ".roster-table[data-live]");
  await projectPanel(labels.terminals);
  await selectCompanionTerminal(fixture.limitTerminal);
  await capture("full-role-limit", ".role-tab-limit", { scroll: true });
  await selectCompanionTerminal(fixture.dialogueTerminal);
  const roleTitle = await requireView(".role-tab-title h5");
  if (roleTitle.getAttribute("title") !== text(roleTitle))
    throw new Error("the full role tab title is unavailable");
  await capture("worst-role-terminal", attachedScreen, {
    scroll: width === 390,
  });
  const dialogue = await until(
    "the dialogue panel or its toggle",
    () =>
      visible(".role-view-dialogue:not([hidden])") ??
      visible(".role-views button:nth-of-type(2)"),
  );
  if (dialogue instanceof HTMLButtonElement) dialogue.click();
  const dialogueMessage =
    '.role-view-dialogue:not([hidden]) .dialogue-message[data-role="assistant"]';
  await requireText(dialogueMessage, "Focus stays on Reset.");
  await capture("worst-role-dialogue", dialogueMessage, {
    scroll: width === 390,
  });

  await switchProject(fixture.empty);
  await projectPanel(labels.tasks);
  await capture("empty-board", ".built-in-board");
  await projectPanel(labels.team);
  await capture("empty-team", ".project-page .empty-title");
  await projectPanel(labels.overview);
  await capture("empty-overview", ".project-page .ov");

  await open("limits");
  await requireText(".usage", "Replay main");
  await capture("full-limits", '.usage[data-usage="limits"]');
  await capture(
    "worst-limits",
    `[data-account]:has([title="${longAccount}"])`,
    { scroll: true },
  );
  await open("resources");
  await requireView(".usage [data-usage-row]");
  await capture("full-spend", '.usage[data-usage="spend"]');
  usageScope(null, "matrix");
  await requireView(".usage-matrix tbody tr");
  await capture("worst-spend", '.usage[data-usage="spend"]');
  usageScope(fixture.emptyId);
  await requireText(".usage-scope", fixture.empty);
  await capture("empty-spend", '.usage[data-usage="spend"] .section-empty', {
    scroll: true,
  });
  (await requireText(".usage-resource-choice button", labels.models)).click();
  await capture("empty-models", '.usage[data-usage="models"] .section-empty', {
    scroll: true,
  });
  usageScope(null);
  await requireView(".usage [data-model]");
  await capture("full-models", '.usage[data-usage="models"]');
  await open("overview");
  await capture("full-restore", ".restore-summary", { scroll: true });
  await capture("full-approvals", ".approvals-page .approvals-project", {
    scroll: true,
  });
  await openSettings("accounts");
  await capture("full-accounts", '.settings-section[data-settings="accounts"]');
  await capture(
    "worst-accounts",
    '.accounts-client[data-client="claude_code"]',
    { scroll: true },
  );
};
