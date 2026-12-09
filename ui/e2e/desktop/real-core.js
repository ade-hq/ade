// The desktop e2e scenario (scripts/desktop-e2e.sh). The e2e build of the
// window evaluates this file after the interface reports ready; it drives the
// real window against a test core with two scratch repositories, alpha and
// beta, and reports each check through the e2e commands. Wide windows run the
// whole scenario; a phone-width window, on the same core afterwards, checks
// and photographs the list, the page and the Worktree tab. The first failed
// check ends the run at once: every wait is bounded, and later checks depend
// on earlier ones, so going on would only add time.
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
      return found && !found.disabled ? found : null;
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

  async function createWorktree(task) {
    const form = await until("the new worktree form", () => createForm());
    fill(form.querySelector('input[name="task"]'), task);
    await press("Создать", form);
  }

  const terminalPanel = () =>
    worktreePanel()?.querySelector(".project-terminals");

  async function shellInput() {
    const panel = await until("the project terminal controls", terminalPanel);
    return until("the attached project shell", () => {
      const input = panel.querySelector("textarea.xterm-helper-textarea");
      return button("Отключить", panel) && shown(input) ? input : null;
    });
  }

  function command(input, line) {
    input.focus();
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", line);
    input.dispatchEvent(
      new ClipboardEvent("paste", { clipboardData, bubbles: true }),
    );
    const enter = new KeyboardEvent("keydown", {
      key: "Enter",
      code: "Enter",
      bubbles: true,
    });
    Object.defineProperty(enter, "keyCode", { value: 13 });
    input.dispatchEvent(enter);
  }

  function shellOutput(marker) {
    return until(`terminal output ${marker}`, () =>
      text(
        terminalPanel()?.querySelector(".xterm-accessibility-tree"),
      ).includes(marker),
    );
  }

  async function reopenTerminal() {
    await check("reopen the window and read the same terminal", async () => {
      const input = await shellInput();
      await shellOutput("pty-ade10p");
      // This variable is set only in the first window's shell.
      command(input, `printf 'same-%s\\n' "$V"`);
      await shellOutput("same-ade10p");
    });
    terminalPanel()
      ?.querySelector(".terminal-screen")
      ?.scrollIntoView({ block: "center" });
  }

  async function overviewTelemetry(width) {
    let load;
    await check(
      "machine load shows real Linux CPU, RAM, disk and load average",
      async () => {
        load = await until("populated machine load card", () => {
          const card = document.querySelector(".ov-load");
          if (!shown(card) || !text(card).includes("Нагрузка")) return null;
          const meters = all(".ov-meter-value", card).map(text);
          const capacity = (value) => {
            const match = value
              ?.replace(/[\u00a0\u202f]/g, "")
              .match(/^(\d+(?:,\d+)?) \/ (\d+(?:,\d+)?) ГиБ$/);
            if (!match) return false;
            const [, amount, total] = match;
            const size = Number(total.replace(",", "."));
            return size > 0 && Number(amount.replace(",", ".")) <= size;
          };
          const percent = Number.parseInt(meters[0] ?? "", 10);
          return meters.length === 4 &&
            meters[0].endsWith("%") &&
            percent >= 0 &&
            percent <= 100 &&
            capacity(meters[1]) &&
            capacity(meters[2]) &&
            /^\d+,\d{2}$/.test(meters[3].replace(/[\u00a0\u202f]/g, ""))
            ? card
            : null;
        });
      },
    );
    if (width === 1440) {
      await check("disk and load average values fit at 1440px", async () => {
        const [, , disk, average] = all(".ov-meter-value", load);
        for (const value of [disk, average]) {
          if (
            !shown(value) ||
            value.scrollWidth > value.clientWidth ||
            value.scrollHeight > value.clientHeight
          ) {
            throw new Error(`clipped machine load value: ${text(value)}`);
          }
        }
      });
    }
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
    load.scrollIntoView({ block: "center" });
    await shot(`overview-load-${width}`);
  }

  async function wide() {
    await check("first-run hint lists the scratch repositories", async () => {
      await until("alpha and beta in the hint", () =>
        candidates().join(",") === "alpha,beta" ? true : null,
      );
    });
    await shot("first-run-1440");

    await check("add a project from the first-run list", async () => {
      await press("Добавить alpha в ADE");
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
        await press("Новый проект", palette);
        const dialog = await until("the new project dialog", () =>
          document.querySelector("dialog.core-dialog[open]"),
        );
        await press("Отмена", dialog);
        await until("the dialog to close", () => !dialog.open);
      },
    );

    await check("add a project by path with «Новый проект»", async () => {
      await press("Новый проект");
      const dialog = await until("the new project dialog", () =>
        document.querySelector("dialog.core-dialog[open]"),
      );
      const input = dialog.querySelector('input[name="path"]');
      fill(input, `${input.value.replace(/\/+$/, "")}/beta`);
      await press("Добавить", dialog);
      await until("the dialog to close", () => !dialog.open);
    });

    await check(
      "the project list shows both projects from the core",
      async () => {
        await until("alpha and beta in the list", () =>
          railNames().join(",") === "alpha,beta" ? true : null,
        );
        const paths = all("#projects .project-item .path").map(text);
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

    await check("remove the worktree and see it go", async () => {
      await press("Удалить worktree e2e-task", worktreePanel());
      await press("Да, удалить", worktreePanel());
      await until(
        "the e2e-task worktree to go",
        () => !worktreeRow("e2e-task"),
      );
    });
    await check("the rail and the header count the removal", () =>
      counted("«нет worktree» in the rail and the header", "нет worktree"),
    );

    await check("the core's error shows in Russian", async () => {
      // The removal kept the branch e2e-task, so a new one by that name fails.
      await createWorktree("e2e-task");
      await until("the branch_exists message", () => {
        const alert = createForm()?.querySelector('.core-error[role="alert"]');
        return text(alert).includes("Такая ветка уже есть") ? alert : null;
      });
    });
    await shot("error-1440");

    await check("open a project shell and read its output", async () => {
      await press("Новый терминал", terminalPanel());
      const input = await shellInput();
      command(input, `V=ade10p; printf 'pty-%s\\n' "$V"`);
      await shellOutput("pty-ade10p");
    });
    terminalPanel()
      ?.querySelector(".terminal-screen")
      ?.scrollIntoView({ block: "center" });
    await shot("terminal-1440");
  }

  async function phone() {
    await check("phone: the project list shows both projects", async () => {
      await until("alpha and beta in the list", () =>
        railNames().join(",") === "alpha,beta" ? true : null,
      );
    });
    await shot("projects-390");
    await openProject("alpha");
    await shot("project-390");
    await overviewTelemetry(390);
    await openWorktreeTab();
    // scripts/desktop-e2e.sh added this checkout with Git between the two runs.
    await check(
      "phone: a checkout added outside ADE shows when the tab opens",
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
    await check("phone: the header counts the outside checkout", () =>
      counted("«1 worktree» in the header", "1 worktree", false),
    );
    await shot("outside-390");
    await check(
      "phone: remove an external worktree after confirming its path",
      async () => {
        await press("Удалить worktree outside", worktreePanel());
        await press("Да, удалить", worktreePanel());
        await until(
          "the outside checkout to go",
          () => !pathRow("/elsewhere/outside"),
        );
      },
    );
    await check("phone: the header counts the removal", () =>
      counted("«нет worktree» in the header", "нет worktree", false),
    );
    await check("phone: create a worktree and see it appear", async () => {
      await createWorktree("phone-task");
      await until("the phone-task worktree, ready", () =>
        worktreeRow("phone-task")?.dataset.state === "ready" ? true : null,
      );
    });
    worktreeRow("phone-task")?.scrollIntoView({ block: "center" });
    await shot("worktree-390");
    await reopenTerminal();
    await shot("terminal-reopened-390");
  }

  // The scenario asserts Russian labels independently of the runner locale.
  async function useRussian() {
    if (document.documentElement.lang === "ru") return;
    const open = async (section) => {
      const link = () =>
        all(".section-link").find(
          (element) =>
            shown(element) &&
            (new URL(element.href).searchParams.get("section") ??
              "projects") === section,
        );
      if (!link()) {
        const menu = await until("the closed sections menu", () =>
          document.querySelector('.topbar-menu[aria-expanded="false"]'),
        );
        menu.click();
      }
      (await until(`the ${section} rail link`, link)).click();
    };
    await open("settings");
    const select = await until("the language control", () =>
      document.querySelector(".language-setting select"),
    );
    select.value = "ru";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    await until(
      "Russian interface",
      () => document.documentElement.lang === "ru",
    );
    await open("projects");
  }

  try {
    await log(`window ${window.innerWidth}x${window.innerHeight}`);
    await live();
    await check("Russian interface for the real-core scenario", useRussian);
    await live();
    if (globalThis.ADE_E2E_REOPEN_ONLY) {
      await openProject("alpha");
      await openWorktreeTab();
      await reopenTerminal();
    } else if (window.innerWidth < 600) await phone();
    else await wide();
  } catch (error) {
    if (!(error instanceof Stop)) {
      failures += 1;
      await log(`fail scenario: ${error?.message ?? error}`);
    }
    await shot(`failed-${window.innerWidth < 600 ? 390 : 1440}`);
  }
  await call("e2e_finish", { failures });
})();
