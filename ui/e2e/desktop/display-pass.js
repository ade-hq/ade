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
          modelRanking: "Рейтинг моделей",
          settings: "Настройки",
          pm: "ПМ",
          holder: "Сейчас у",
          boardAssignees: "Исполнители на доске",
          unassigned: "Не назначены",
        }
      : {
          overview: "Overview",
          tasks: "Tasks",
          team: "Agents",
          terminals: "Terminals",
          modelRanking: "Model ranking",
          settings: "Settings",
          pm: "PM",
          holder: "Currently with",
          boardAssignees: "Board assignees",
          unassigned: "None on the board",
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

  async function checkRoster(roster, liveTeam = false) {
    const account = await requireView(
      `${roster} .agent-row-account[title="${longAccount}"]`,
    );
    const row = account.closest(".agent-row");
    const label = row?.querySelector(".agent-row-name");
    const name = label?.querySelector(".agent-row-name-text");
    const number = row?.querySelector(".agent-row-number");
    if (
      !name ||
      label.getAttribute("title") !== text(label) ||
      (width === 390 && name.scrollWidth <= name.clientWidth) ||
      !number ||
      text(number) !== "2" ||
      Math.abs(
        number.getBoundingClientRect().bottom -
          name.getBoundingClientRect().bottom,
      ) > 1
    )
      throw new Error("the role number must stay on the last line of the name");
    const style = getComputedStyle(account);
    const range = document.createRange();
    range.selectNodeContents(account);
    if (
      text(account) !== longAccount ||
      style.overflowWrap !== "normal" ||
      style.textOverflow !== "ellipsis" ||
      range.getClientRects().length !== 1
    )
      throw new Error("the long roster account must stay on one line");
    if (liveTeam) {
      const reserve = await requireView(
        `${roster} .agent-row-account[title="Replay reserve"]`,
      );
      if (reserve.scrollWidth > reserve.clientWidth + 1)
        throw new Error("the live roster clips an account label that can wrap");
      const state = row.querySelector(".agent-row-state");
      range.selectNodeContents(state);
      const bounds = state.getBoundingClientRect();
      if (
        [...range.getClientRects()].some((box) => box.right > bounds.right + 1)
      )
        throw new Error("the live roster clips the role state");
    }
    return label.getBoundingClientRect().width;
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

  const settleLayout = () =>
    new Promise((resolve) =>
      requestAnimationFrame(() => requestAnimationFrame(resolve)),
    );

  async function capture(
    name,
    selector,
    { scroll = false, keep = false } = {},
  ) {
    try {
      const target = await requireView(selector);
      if (scroll) target.scrollIntoView({ block: "start" });
      else if (!keep) paneTop();
      await document.fonts.ready;
      await settleLayout();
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

  async function captureScrolled(name, selector) {
    const target = await requireView(selector);
    const header = await requireView("#project-title");
    paneTop();
    await settleLayout();
    const scroller =
      width < 704
        ? document.scrollingElement
        : visible(width < 1024 ? ".pane" : ".project-body");
    const top = target.getBoundingClientRect().top;
    const headerTop = header.getBoundingClientRect().top;
    scroller.scrollTop = 280;
    await settleLayout();
    const scroll = scroller.scrollTop;
    if (
      scroll <= 0 ||
      Math.abs(top - target.getBoundingClientRect().top - scroll) > 1
    )
      throw new Error("project content must move by exactly the scroll offset");
    if (width < 1024) {
      const main = visible(".project-head-main");
      const extra = visible(".project-head-extra");
      const bar = visible(".app-header.topbar");
      const bounds = main.getBoundingClientRect();
      const stickyTop =
        width < 704
          ? bar.getBoundingClientRect().bottom
          : scroller.getBoundingClientRect().top;
      if (
        Math.abs(bounds.top - stickyTop) > 1 ||
        extra.getBoundingClientRect().bottom > bounds.bottom + 1 ||
        !main.contains(
          document.elementFromPoint(bounds.left + 4, bounds.bottom - 4),
        )
      )
        throw new Error(
          "the compact project row must cover the scrolled content",
        );
    } else if (Math.abs(headerTop - header.getBoundingClientRect().top) > 1) {
      throw new Error(
        "the desktop project header must stay above the tab body",
      );
    }
    await capture(name, selector, { keep: true });
    paneTop();
    await settleLayout();
    if (Math.abs(headerTop - header.getBoundingClientRect().top) > 1)
      throw new Error(
        "the project header must return to its original position",
      );
    if (width < 1024) {
      const row = visible(".project-head-main").getBoundingClientRect();
      if (
        visible(".project-head-extra").getBoundingClientRect().bottom <=
        row.bottom
      )
        throw new Error("the project details must be visible again at the top");
    }
  }

  await openProject(fixture.sandbox);
  if (width === 390) {
    for (const selector of [".app-header.topbar", ".project-head-main"]) {
      const style = getComputedStyle(await requireView(selector));
      if (
        style.position !== "sticky" ||
        !style.backgroundColor.startsWith("rgb(")
      )
        throw new Error(`${selector} must be sticky with an opaque background`);
    }
    await requireView(".project-head-extra > .state-badge");
    const status = await requireView(".project-head-kind");
    await document.fonts.ready;
    const branch = status.lastElementChild;
    if (
      !text(branch).endsWith("main") ||
      status.scrollWidth > status.clientWidth + 1 ||
      status.scrollHeight > status.clientHeight + 1 ||
      branch.getBoundingClientRect().bottom >
        status.getBoundingClientRect().bottom + 1
    )
      throw new Error(
        "the phone project status and main branch must fit without an ellipsis",
      );
  }
  if (width >= 1024 && !visible("#projects"))
    throw new Error("the project list is closed at desktop width");
  if (width >= 1200 && !visible(".workspace > .sections"))
    throw new Error("the sections rail is closed at wide desktop width");
  if (width === 1024 || width === 1200) {
    const head = await requireView(".project-head");
    const avatar = head.querySelector(".project-icon");
    const title = head.querySelector("#project-title");
    const gap =
      title.getBoundingClientRect().left - avatar.getBoundingClientRect().right;
    const columnGap = parseFloat(getComputedStyle(head).columnGap);
    if (Math.abs(gap - columnGap) > 1)
      throw new Error(
        "the project title must start one grid gap after the avatar",
      );
  }

  await projectPanel(labels.team);
  if (width === 1440) {
    const tabs = await requireView(".project-tabs");
    if (tabs.scrollWidth > tabs.clientWidth + 1) {
      await until(
        "the overflow fade on the project tabs",
        () =>
          tabs.hasAttribute("data-more-end") &&
          getComputedStyle(tabs).maskImage !== "none",
      );
    }
  }
  const fullTeamSelector = ".roster-table[data-live]";
  const fullTeam = await requireView(fullTeamSelector);
  const rows = await until("the full Team roster and its held tasks", () => {
    const items = all(".roster-item", fullTeam).filter(shown);
    if (items.length !== fixture.fullTeam.length) return null;
    return fixture.fullTeam.every(({ terminal, heldKeys }) => {
      const row = items.find((item) =>
        item.querySelector(`[data-opener="roster:${terminal}"]`),
      );
      if (!row) return false;
      const key = row.querySelector(".roster-task .roster-task-key");
      return heldKeys.length
        ? shown(key) && heldKeys.includes(text(key))
        : !key;
    })
      ? items
      : null;
  });
  await until("the PM title and role chip agree", () => {
    const chip = fullTeam.querySelector(
      '.role-control[data-set="pm"] .role-set',
    );
    if (!chip) return false;
    const visibleLabel = [...chip.childNodes]
      .filter((node) => node.nodeType === Node.TEXT_NODE)
      .map((node) => node.textContent)
      .join("")
      .trim();
    const title = chip.closest(".agent-row").querySelector(".agent-row-name");
    return visibleLabel === labels.pm && text(title) === labels.pm;
  });
  const tableLayout = shown(fullTeam.querySelector(".roster-columns"));
  for (const row of rows) {
    const identity = row.querySelector(".agent-row-name");
    const task = row.querySelector(".roster-task");
    if (!task) continue;
    const taskKey = task.querySelector(".roster-task-key");
    if (
      Math.abs(
        taskKey.getBoundingClientRect().left -
          identity.getBoundingClientRect().left,
      ) > 1
    )
      throw new Error("the held task must align with its role name");
    if (!tableLayout) {
      const style = getComputedStyle(row);
      if (
        parseFloat(style.borderBlockEndWidth) <= 0 ||
        !style.backgroundColor.startsWith("rgb(") ||
        task.getBoundingClientRect().bottom >=
          row.getBoundingClientRect().bottom
      )
        throw new Error("the held task must appear inside its role card");
    }
  }
  // The table header appears at the same container width as the ⋯ column.
  if (tableLayout) {
    await document.fonts.ready;
    for (const row of rows) {
      const state = row.querySelector(".agent-row-state .agent-state");
      const folder = row.querySelector(".agent-row-task");
      if (
        state &&
        folder &&
        folder.getBoundingClientRect().left -
          state.getBoundingClientRect().right <
          8
      )
        throw new Error("the roster state and folder must have a visible gap");
      const taskLine = row.querySelector(".roster-task");
      if (taskLine) {
        const style = getComputedStyle(taskLine);
        const lineHeight =
          parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.5;
        if (
          taskLine.clientHeight >
          4 * lineHeight + parseFloat(style.paddingBottom)
        )
          throw new Error(
            `full-team task exceeds four lines: ${text(taskLine)}`,
          );
      }
      if (row.getBoundingClientRect().height > 192)
        throw new Error(`full-team role row is too tall: ${text(row)}`);
    }
  }
  await capture("full-team", fullTeamSelector);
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
  const title = await requireView(".task-detail h3[data-view-title]");
  await document.fonts.ready;
  await settleLayout();
  const style = getComputedStyle(title);
  if (
    text(title) !== fixture.worst.title ||
    title.getBoundingClientRect().right > width + 1 ||
    style.overflowWrap !== "anywhere" ||
    style.overflowX !== "visible" ||
    title.scrollWidth > title.clientWidth + 1 ||
    title.scrollHeight > title.clientHeight + 1
  )
    throw new Error(
      "the task detail must show the full title within its heading",
    );
  const holder = await requireText(
    ".task-detail .team-facts dt",
    labels.holder,
  );
  await requireText(
    ".task-detail .board-detail-facts dt",
    labels.boardAssignees,
  );
  await requireText(".task-detail .board-detail-facts dd", labels.unassigned);
  if (text(holder.nextElementSibling) !== "Разработчик 1")
    throw new Error(
      "the task must show its actual holder alongside the empty board assignment",
    );
  await capture("worst-task", ".task-detail");
  for (const part of ["messages", "review", "checks", "merge"]) {
    await until(part, () => taskPart(`task-${part}`));
    if (part === "messages") {
      await requireText(
        '.thread .message[data-kind="notice"] .message-from',
        "adehq",
      );
    }
    await capture(`worst-${part}`, `[data-part="task-${part}"]`, {
      scroll: true,
    });
  }
  await captureScrolled("worst-task-scrolled", ".task-detail");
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
  const globalNameWidth = await checkRoster(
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
  const teamNameWidth = await checkRoster(".roster-table[data-live]", true);
  if (width === 1440 && teamNameWidth < globalNameWidth - 1)
    throw new Error("the desktop Team role name has less room than in Agents");
  await capture("worst-team", ".roster-table[data-live]");
  await projectPanel(labels.terminals);
  await selectCompanionTerminal(fixture.limitTerminal);
  const roleAccount = await requireText(".role-tab-account dd", longAccount);
  if (
    roleAccount.getAttribute("title") !== longAccount ||
    getComputedStyle(roleAccount).overflowWrap !== "normal"
  )
    throw new Error(
      "the role account must retain its full label without breaking words",
    );
  await capture("full-role-limit", ".role-tab-limit", { scroll: true });
  await selectCompanionTerminal(fixture.dialogueTerminal);
  // ADE-266: the selected tab names the role on its header's line.
  const roleTitle = await requireView(
    '.terminal-head .terminal-tab[aria-selected="true"] .terminal-tab-name',
  );
  if (
    roleTitle.getAttribute("title") !== text(roleTitle) ||
    roleTitle.scrollWidth > roleTitle.clientWidth + 1
  )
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

  await projectPanel(labels.settings);
  await requireView(".project-settings-remove .core-removal > button");
  await capture("project-settings-top", ".project-settings");
  await captureScrolled("project-settings-scrolled", ".project-settings");

  await switchProject(fixture.empty);
  await projectPanel(labels.tasks);
  await capture("empty-board", ".built-in-board");
  await projectPanel(labels.team);
  await capture("empty-team", ".project-page .empty-title");
  await projectPanel(labels.overview);
  await capture("empty-overview", ".project-page .ov");

  await open("limits");
  const limits = '.usage[data-usage="limits"]';
  await requireText(`${limits} [data-account]`, "Replay main");
  await capture("full-limits", `${limits}:has([data-account])`);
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
  if (width === 390) {
    const filters = await requireView(
      '.usage[data-usage="spend"] > .usage-choice',
    );
    const buttons = all("button", filters);
    const first = buttons[0].getBoundingClientRect();
    const nextRow = buttons.find(
      (button) => button.getBoundingClientRect().top > first.top + 1,
    );
    if (
      nextRow &&
      Math.abs(nextRow.getBoundingClientRect().left - first.left) > 1
    )
      throw new Error("the Spend filter rows must align at the start");
    const order = await requireView(
      '.usage-matrix-controls button[aria-pressed="true"]',
    );
    const activeFilter = filters.querySelector('[aria-pressed="true"]');
    if (
      getComputedStyle(order).backgroundColor ===
      getComputedStyle(activeFilter).backgroundColor
    )
      throw new Error("the matrix order must use a quieter selected style");
  }
  await capture("worst-spend", '.usage[data-usage="spend"]');
  usageScope(fixture.emptyId);
  await requireText(".usage-scope", fixture.empty);
  await capture("empty-spend", '.usage[data-usage="spend"] .section-empty', {
    scroll: true,
  });
  (
    await requireText(".usage-resource-choice button", labels.modelRanking)
  ).click();
  await capture("empty-models", '.usage[data-usage="models"] .section-empty', {
    scroll: true,
  });
  usageScope(null);
  await requireView(".usage [data-model]");
  await capture("full-models", '.usage[data-usage="models"]');
  await open("overview");
  await capture("full-restore", ".restore-summary", { scroll: true });
  await capture(
    "full-approvals",
    '.waiting-page .waiting-kind[data-kind="approvals"]',
    { scroll: true },
  );
  await openSettings("accounts");
  await capture("full-accounts", '.settings-section[data-settings="accounts"]');
  await capture(
    "worst-accounts",
    '.accounts-client[data-client="claude_code"]',
    { scroll: true },
  );
  if (width === 1024 || width === 1200) {
    const names = [
      "worst-team",
      "worst-task",
      "full-mail",
      "worst-role-terminal",
    ];
    const filenames = names.map((name) => `${lang}-${width}-${name}.png`);
    if (filenames.some((file) => !marks.some((mark) => mark.file === file)))
      throw new Error("a tablet review screenshot is missing");
    await call("e2e_note", {
      name: `display-pass-${lang}-${width}-review`,
      text: JSON.stringify(filenames, null, 2),
    });
  }
};
