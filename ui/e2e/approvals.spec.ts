// ADE-167, card CT-7: the window of control.md section 10 on a fake core.
// The owner answers the approvals agents need in «Ждёт вас» and «Обзор»,
// consents to a subscription's overage for a project with the second button
// (consent first, then the approval: 5.4, 6.2), sees a launch nothing
// confirmed, ends command line sessions, revokes consents, changes a role's
// set and the project's mode; where role control is not offered none of it
// shows and Settings says why in one sentence (3.3). Everything is reachable
// by keyboard with a visible ring.
import { readFileSync, writeFileSync } from "node:fs";
import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Session_setting_definition } from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  agentTerminal,
  consents,
  controlOnline,
  controlRequests,
  eachReason,
  mainAccount,
  nightAccount,
  roles,
  sessions,
  singleId,
  spareAccount,
  teamId,
  teamProject,
  terminals,
  tenPending,
  withLongBrief,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import { offCentre } from "./support/labels";

test.describe.configure({ mode: "parallel" });

const widths = [390, 1440] as const;

test("@webkit the role permissions menu identifies the Agent set by name", async ({
  page,
}) => {
  await open(
    page,
    390,
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    {
      waiting: {
        projects: [{ ...teamProject, agent_mode: "single" }],
        terminals: terminals.filter(({ project_id }) => project_id === teamId),
        proposals: [],
        questions: [],
        tasks: [],
        checks: {},
        permissions: {},
        failing: [],
      },
    },
  );
  const header = page.locator(".project-terminals .role-tab-header");
  await header.getByRole("button", { name: "Ещё действия" }).click();
  await header.getByRole("button", { name: "Права в adehq" }).click();
  const form = header.getByRole("form", { name: "Права в adehq" });
  const agent = form.getByRole("radio", { name: /^Agent\b/ });
  await expect(agent).toBeVisible();
  await expect(agent).toHaveAttribute("value", "agent");
});

for (const width of [390, 1024, 1200, 1440]) {
  test(`compaction reread settings open in a popover at ${width}px`, async ({
    page,
  }, info) => {
    await open(
      page,
      width,
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    await expectColumns(page);
    if (width > 390) {
      await expect(page.locator(".shell > .rail")).toBeVisible();
    }
    const header = page.locator(".project-terminals .role-tab-header");
    const more = header.getByRole("button", { name: "Ещё действия" });
    const name = "Память после длинного разговора";
    const compaction = header.getByRole("button", { name, exact: true });
    await more.click();
    await expect(compaction).toHaveCount(0);
    await header.getByRole("button", { name: "Права в adehq" }).click();
    const permissions = header.getByRole("form", {
      name: "Права в adehq",
    });
    await permissions.getByRole("radio", { name: /^Lead/ }).check();
    await permissions.getByRole("button", { name: "Сохранить" }).click();
    await expect(compaction).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    const headerHeight = await header.evaluate(
      (element) => element.getBoundingClientRect().height,
    );
    await compaction.click();

    const dialog = header.getByRole("dialog", { name });
    const form = dialog.getByRole("form", { name });
    const reread = form.getByRole("checkbox", {
      name: "Возвращать файлы после пересказа",
    });
    await expect(reread).toBeFocused();
    await reread.check();
    await form
      .getByRole("textbox", { name: "Где остановился: текущие дела" })
      .fill("ops/lead/SESSION-STATE.md");
    await form
      .getByRole("textbox", { name: "Ваши замечания" })
      .fill("ops/lead/CORRECTIONS.md");
    const checkboxBox = await reread.boundingBox();
    const labelBox = await form
      .getByText("Возвращать файлы после пересказа", { exact: true })
      .boundingBox();
    if (!checkboxBox || !labelBox)
      throw new Error("The checkbox or its label is missing");
    expect(labelBox.x).toBeGreaterThan(checkboxBox.x + checkboxBox.width);
    expect(labelBox.y + labelBox.height / 2).toBeCloseTo(
      checkboxBox.y + checkboxBox.height / 2,
      0,
    );
    expect(
      await header.evaluate(
        (element) => element.getBoundingClientRect().height,
      ),
    ).toBe(headerHeight);
    await noSideScroll(page, width);
    await expectColumns(page);
    await shot(page, {
      path: info.outputPath(`ade-289-compaction-${width}.png`),
      animations: "disabled",
    });
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(more).toBeFocused();
  });
}

const compactionCopy = {
  ru: {
    summary: "Память после длинного разговора",
    mode: "Режим проекта",
    intro:
      "Когда разговор с агентом становится слишком длинным, программа сжимает его в краткий пересказ, и часть договорённостей может потеряться. Если память включена, после пересказа adehq передаёт Claude Code выдержки из выбранных файлов, чтобы агент вспомнил правила и то, на чём остановился.",
    optional:
      "Эти поля можно оставить пустыми. Claude Code сам перечитывает CLAUDE.md из корня рабочей папки.",
    rules: "Файлы дополнительных правил",
    decisions: "Файл последних решений",
    records: "Папка с записями команды, если она лежит вне проекта",
    choose: "Выбрать…",
    save: "Сохранить",
    saved: "Настройки памяти сохранены.",
  },
  en: {
    summary: "Memory after a long conversation",
    mode: "Project mode",
    intro:
      "When a conversation gets too long, the program shortens it to a summary, and some of what was agreed can be lost. If memory is on, adehq gives Claude Code excerpts from the selected files after the summary to help the agent remember the rules and where it left off.",
    optional:
      "You can leave these fields blank. Claude Code reloads CLAUDE.md from the working folder’s root on its own.",
    rules: "Additional rule files",
    decisions: "Latest decisions file",
    records: "Team records folder if it’s outside the project",
    choose: "Choose…",
    save: "Save",
    saved: "Memory settings saved.",
  },
};

for (const locale of ["ru", "en"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test(`ADE-295 project compaction settings at ${width}px in ${locale}`, async ({
      page,
    }, info) => {
      const desktop = width > 390;
      const text = compactionCopy[locale];
      await addCompactionSettingsReplies(page, locale, desktop);
      await open(page, width, `/?project=${teamId}&tab=settings`);
      await expectColumns(page);
      if (desktop) {
        await expect(page.locator("#projects .project-list")).toBeVisible();
      }

      const summary = page.getByText(text.summary, { exact: true });
      const section = page.locator("details").filter({ has: summary });
      const rules = section.getByRole("textbox", { name: text.rules });
      const decisions = section.getByRole("textbox", { name: text.decisions });
      const records = section.getByRole("textbox", { name: text.records });
      const choose = section.getByRole("button", { name: text.choose });
      const save = section.getByRole("button", {
        name: text.save,
        exact: true,
      });
      const modeTitle = page.getByRole("heading", {
        level: 4,
        name: text.mode,
        exact: true,
      });
      const compactionTitle = section.locator("summary > h4");
      const titleStyle = (element: Element) => {
        const { fontFamily, fontSize, fontWeight, lineHeight } =
          getComputedStyle(element);
        return { fontFamily, fontSize, fontWeight, lineHeight };
      };
      const modeStyle = await modeTitle.evaluate(titleStyle);
      await expect(section).toHaveJSProperty("open", false);
      expect(await compactionTitle.evaluate(titleStyle)).toEqual(modeStyle);
      await page.evaluate(() => document.fonts.ready);
      await section.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(
          `ade-299-compaction-${locale}-${width}-collapsed.png`,
        ),
        animations: "disabled",
      });

      await summary.click();
      await expect(section).toHaveJSProperty("open", true);
      expect(await compactionTitle.evaluate(titleStyle)).toEqual(modeStyle);
      await expect(
        section.getByText(text.intro, { exact: true }),
      ).toBeVisible();
      await expect(
        section.getByText(text.optional, { exact: true }),
      ).toBeVisible();
      await expect(rules).toHaveValue("docs/ROLE-RULES.md");
      await expect(decisions).toHaveValue("docs/DECISIONS.md");
      await expect(records).toHaveValue("/projects/records");
      await expect(save).toHaveCount(1);
      await expect(save).toBeDisabled();
      await noSideScroll(page, width);
      await page.evaluate(() => document.fonts.ready);
      if (!desktop) {
        const box = await section.boundingBox();
        expect(box?.height).toBeLessThanOrEqual(844);
      }
      await section.scrollIntoViewIfNeeded();
      await expectColumns(page);
      await shot(page, {
        path: info.outputPath(
          `ade-299-compaction-${locale}-${width}-expanded.png`,
        ),
        animations: "disabled",
      });

      const newRules = ["docs/TEAM.md", "docs/GUIDE.md"];
      const newDecisions = "docs/LATEST.md";
      const newRecords = "/projects/team-records";
      if (desktop) {
        await choose.click();
        await expect(records).toHaveValue(newRecords);
      } else {
        await expect(choose).toHaveCount(0);
        await records.fill(newRecords);
      }
      await rules.fill(newRules.join("\n"));
      await decisions.fill(newDecisions);
      await save.click();
      await expect(
        page.getByRole("status").getByText(text.saved),
      ).toBeVisible();
      const requests = await controlRequests(page);
      expect(
        requests.filter(
          ({ op, args }) => op === "settings.set" && args.project_id === teamId,
        ),
      ).toEqual(
        [
          ["compaction_records_directory", newRecords],
          ["compaction_rule_paths", newRules],
          ["compaction_decisions_path", newDecisions],
        ].map(([id, value]) => ({
          op: "settings.set",
          args: { id, value, project_id: teamId },
        })),
      );

      await page.reload();
      await summary.click();
      await expect(records).toHaveValue(newRecords);
      await expect(rules).toHaveValue(newRules.join("\n"));
      await expect(decisions).toHaveValue(newDecisions);
      await expect(save).toBeDisabled();
    });
  }
}

test("@chromium settings search focuses the open team records folder field", async ({
  page,
}) => {
  const { summary, records } = compactionCopy.ru;
  await addCompactionSettingsReplies(page, "ru", false);
  await open(page, 390, `/?project=${teamId}&tab=settings`);
  await page.getByText(summary, { exact: true }).click();
  const folder = page.getByRole("textbox", { name: records, exact: true });
  await expect(folder).toBeVisible();

  await page.keyboard.press("Control+K");
  const palette = page.getByRole("dialog", { name: "Палитра команд" });
  await palette.getByRole("combobox").fill("записями команды");
  await palette.getByRole("option", { name: records, exact: true }).click();
  await expect(folder).toBeFocused();
});

test(
  "memory proposals save only the confirmed files",
  { tag: "@nightly-webkit" },
  async ({ page }, info) => {
    await addCompactionSettingsReplies(page, "en", false);
    const teamRules = {
      path: "team/TEAM.md",
      kind: "rules",
      state: "suggested",
    } as const;
    const extra = {
      path: "TEAM.md",
      kind: "rules",
      state: "suggested",
    } as const;
    await open(page, 390, `/?project=${teamId}&tab=settings`, {
      memory: {
        before: {
          files: [teamRules, extra],
          required: [],
          configured: false,
        },
        after: {
          files: [{ ...teamRules, state: "unavailable" }],
          required: [],
          configured: true,
        },
        rejectFirst: true,
      },
    });
    await page
      .getByText("Memory after a long conversation", { exact: true })
      .click();
    const panel = page.locator(".compaction-project");
    const confirm = panel.getByRole("button", { name: "Use selected files" });
    const applies = async () =>
      (await controlRequests(page)).filter(
        ({ op }) => op === "project.memory_confirm",
      );
    await expect(
      panel.getByRole("checkbox", { name: /team\/TEAM\.md/ }),
    ).toBeChecked();
    await expect(
      panel.getByRole("checkbox", { name: "Team rules TEAM.md", exact: true }),
    ).toBeChecked();
    await expect(
      panel.getByRole("textbox", { name: "Additional rule files" }),
    ).toHaveCount(0);
    expect(await applies()).toEqual([]);

    await panel
      .getByRole("checkbox", { name: "Team rules TEAM.md", exact: true })
      .uncheck();
    await confirm.click();
    await expect(panel.getByRole("alert")).toHaveText(
      "Could not save these files. Check for them again.",
    );
    await shot(page, {
      path: info.outputPath("ade-1058-confirm-failed-en-390.png"),
      animations: "disabled",
    });
    await panel.getByRole("button", { name: "Retry" }).click();
    await expect(
      panel.getByRole("checkbox", { name: "Team rules TEAM.md", exact: true }),
    ).not.toBeChecked();
    await confirm.click();
    await expect(
      page
        .getByRole("status")
        .getByText("Memory settings saved.", { exact: true }),
    ).toBeVisible();
    await expect(
      panel.getByText("Memory settings saved.", { exact: true }),
    ).toHaveCount(0);
    await expect(
      panel.getByText("File unavailable. The agent continues without it."),
    ).toBeVisible();
    expect(await applies()).toEqual(
      Array.from({ length: 2 }, () => ({
        op: "project.memory_confirm",
        args: { scope: { project_id: teamId }, paths: ["team/TEAM.md"] },
      })),
    );
    await noSideScroll(page, 390);
    await shot(page, {
      path: info.outputPath("ade-1058-confirm-done-en-390.png"),
      animations: "disabled",
    });
    await panel.getByText("Advanced", { exact: true }).click();
    await expect(
      panel.getByRole("textbox", { name: "Additional rule files" }),
    ).toBeVisible();
  },
);

test(
  "adding a project offers its memory before writing any settings",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addCompactionSettingsReplies(page, "en", false);
    const project = {
      ...teamProject,
      id: "01a254bc-f780-7001-8001-5eed00000019",
      key: "new-team",
      name: "New team",
      path: "/projects/new-team",
      canonical_path: "/projects/new-team",
    };
    await open(page, 390, "/", {
      memory: {
        before: {
          files: [{ kind: "rules", path: "team/TEAM.md", state: "suggested" }],
          required: [],
          configured: false,
        },
        after: { files: [], required: [], configured: true },
        registered: project,
      },
    });
    await page.locator("[data-new-project]").click();
    const add = page.getByRole("dialog", { name: "Add existing" });
    await add
      .getByRole("textbox", { name: "Project folder path" })
      .fill(project.path);
    await add.getByRole("button", { name: "Add", exact: true }).click();
    const offer = page.getByRole("dialog", {
      name: "Memory after a long conversation",
    });
    await expect(
      offer.getByRole("checkbox", { name: /team.*TEAM\.md/ }),
    ).toBeChecked();
    await offer.getByRole("button", { name: "Continue to project" }).click();
    await expect(offer).toHaveCount(0);
    const requests = await controlRequests(page);
    expect(
      requests.filter(({ op }) => op === "project.memory_preview"),
    ).toEqual([
      { op: "project.memory_preview", args: { project_id: project.id } },
    ]);
    expect(
      requests.filter(({ op }) => op === "project.memory_confirm"),
    ).toEqual([]);
  },
);

/** Extend the control bridge with project settings and the desktop picker. */

const noMemory = { files: [], required: [], configured: false };
const teamMemory = {
  kind: "rules",
  path: "team/TEAM.md",
  state: "suggested",
} as const;
const memoryTitle = "Memory after a long conversation";

async function memoryRolePanel(page: Page, width: number, connected = false) {
  const corrections = "notes/corrections.md";
  const restart = "notes/restart.md";
  const preview: NonNullable<ControlSetup["memory"]>["before"] = connected
    ? {
        ...noMemory,
        configured: true,
        files: [
          { kind: "corrections", path: corrections, state: "connected" },
          { kind: "restart", path: restart, state: "connected" },
        ],
      }
    : { ...noMemory, required: ["corrections", "restart"] };
  await addCompactionSettingsReplies(page, "en", false);
  await open(
    page,
    width,
    "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
    {
      roles: roles.map((role) =>
        role.id === workerRole && role.control
          ? {
              ...role,
              client: "claude_code",
              control: {
                ...role.control,
                set: "lead",
                idle_compaction: connected,
                ...(connected && {
                  corrections_path: corrections,
                  restart_path: restart,
                }),
              },
            }
          : role,
      ),
      memory: { before: preview, after: preview },
    },
  );
  const header = page.locator(".project-terminals .role-tab-header");
  await header.getByRole("button", { name: "More actions" }).click();
  await header.getByRole("button", { name: memoryTitle, exact: true }).click();
  return header.getByRole("dialog", { name: memoryTitle });
}

test(
  "a role saves manual memory paths under Advanced with memory on",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const panel = await memoryRolePanel(page, 1440);
    await expect(
      panel.getByText(
        "No memory files found. They are optional: the agent works without them.",
      ),
    ).toBeVisible();
    const feature = panel.getByRole("checkbox", {
      name: "Bring files back after a summary",
    });
    await feature.check();
    await expect(
      panel.getByRole("textbox", {
        name: "Where the agent left off: current work",
      }),
    ).toBeVisible();
    await expect(
      panel.getByRole("textbox", { name: "Your feedback" }),
    ).toBeVisible();
    const restart = "notes/restart.md";
    const corrections = "notes/corrections.md";
    await panel
      .getByRole("textbox", { name: "Where the agent left off: current work" })
      .fill(restart);
    await panel
      .getByRole("textbox", { name: "Your feedback" })
      .fill(corrections);
    await panel.getByRole("button", { name: "Save", exact: true }).click();
    await expect(panel).toHaveCount(0);
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "role.set_control",
      ),
    ).toEqual([
      {
        op: "role.set_control",
        args: {
          role_id: workerRole,
          idle_compaction: true,
          restart_path: restart,
          corrections_path: corrections,
        },
      },
    ]);
  },
);

test("ADE-1058 requires both manual role files before saving @webkit", async ({
  page,
}) => {
  const panel = await memoryRolePanel(page, 390);
  await expect(
    panel.getByText(
      "No memory files found. They are optional: the agent works without them.",
    ),
  ).toBeVisible();
  const toggle = panel.getByRole("checkbox", {
    name: "Bring files back after a summary",
  });
  const first = panel.getByRole("textbox", {
    name: "Where the agent left off: current work",
  });
  const second = panel.getByRole("textbox", { name: "Your feedback" });
  const save = panel.getByRole("button", { name: "Save", exact: true });
  const calls = async () =>
    (await controlRequests(page)).filter(({ op }) => op === "role.set_control");
  await toggle.check();
  await expect(first).toBeVisible();
  await expect(second).toBeVisible();
  await panel.getByText("Advanced", { exact: true }).click();
  await expect(first).toBeHidden();
  for (const field of [first, second]) {
    await save.click();
    await expect(field).toBeFocused();
    const reason = panel.getByRole("alert");
    await expect(reason).toBeVisible();
    await expect(reason).toHaveText(
      "Set both files: where the agent left off and your corrections.",
    );
    expect(await calls()).toEqual([]);
    await field.fill(
      field === first ? "notes/restart.md" : "notes/corrections.md",
    );
  }
  await save.click();
  await expect(panel).toHaveCount(0);
  expect(await calls()).toEqual([
    {
      op: "role.set_control",
      args: {
        role_id: workerRole,
        idle_compaction: true,
        restart_path: "notes/restart.md",
        corrections_path: "notes/corrections.md",
      },
    },
  ]);
});

test(
  "confirmed memory stays visible as connected after reloading",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addCompactionSettingsReplies(page, "en", false);
    await open(page, 1440, "/?project=" + teamId + "&tab=settings", {
      memory: {
        before: { ...noMemory, files: [teamMemory] },
        after: {
          ...noMemory,
          files: [{ ...teamMemory, state: "connected" }],
          configured: true,
        },
        persistConfirmation: true,
      },
    });
    const panel = page.locator(".compaction-project");
    await page.getByText(memoryTitle, { exact: true }).click();
    await panel.getByRole("button", { name: "Use selected files" }).click();
    await expect(panel.getByText("Connected", { exact: false })).toBeVisible();
    await page.reload();
    if (!(await panel.evaluate((element) => element.matches("[open]")))) {
      await page.getByText(memoryTitle, { exact: true }).click();
    }
    await expect(
      panel.getByText("team/TEAM.md", { exact: true }),
    ).toBeVisible();
    await expect(panel.getByText("Connected", { exact: false })).toBeVisible();
    await expect(
      panel.getByRole("button", { name: "Use selected files" }),
    ).toHaveCount(0);
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "project.memory_confirm",
      ),
    ).toEqual([]);
  },
);

test(
  "a saved key-like memory file keeps its path and reason",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addCompactionSettingsReplies(page, "en", false);
    const sensitive = {
      ...noMemory,
      files: [{ ...teamMemory, state: "sensitive" as const }],
      configured: true,
    };
    await open(page, 1440, "/?project=" + teamId + "&tab=settings", {
      memory: { before: sensitive, after: sensitive },
    });
    await page.getByText(memoryTitle, { exact: true }).click();
    const panel = page.locator(".compaction-project");
    const reason = panel.locator("p").filter({
      hasText:
        "This file seems to contain a key or a password. adehq does not pass it to the agent.",
    });
    await expect(reason).toContainText("team/TEAM.md");
    await expect(panel.getByRole("checkbox", { name: /TEAM.md/ })).toHaveCount(
      0,
    );
    await expect(
      panel.getByRole("button", { name: "Use selected files" }),
    ).toHaveCount(0);
  },
);

test("@webkit the 390 px role memory panel keeps the switch outside Advanced", async ({
  page,
}, info) => {
  const panel = await memoryRolePanel(page, 390, true);
  const toggle = panel.getByRole("checkbox", {
    name: "Bring files back after a summary",
  });
  await expect(toggle).toBeVisible();
  await expect(toggle).toBeFocused();
  await expect(toggle).toBeChecked();
  await expect(panel.getByText("Connected", { exact: false })).toHaveCount(2);
  expect(
    await toggle.evaluate(
      (element) => element.closest("[data-memory-advanced]") === null,
    ),
  ).toBe(true);
  await expect(
    panel.getByRole("textbox", { name: "Your feedback" }),
  ).toHaveCount(0);
  await noSideScroll(page, 390);
  await shot(page, {
    path: info.outputPath("ade-1058-role-connected-en-390.png"),
    animations: "disabled",
  });
  await toggle.uncheck();
  await panel.getByRole("button", { name: "Save", exact: true }).click();
  await expect(panel).toHaveCount(0);
  expect(
    (await controlRequests(page)).filter(({ op }) => op === "role.set_control"),
  ).toEqual([
    {
      op: "role.set_control",
      args: { role_id: workerRole, idle_compaction: false },
    },
  ]);
});

test(
  "adding a project with no choices opens no memory dialog",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addCompactionSettingsReplies(page, "en", false);
    const project = {
      ...teamProject,
      id: "01a254bc-f780-7001-8001-5eed00000020",
      key: "empty-memory",
      name: "Empty memory",
      path: "/projects/empty-memory",
      canonical_path: "/projects/empty-memory",
    };
    await open(page, 1440, "/", {
      memory: { before: noMemory, after: noMemory, registered: project },
    });
    await page.locator("[data-new-project]").click();
    const add = page.getByRole("dialog", { name: "Add existing" });
    await add
      .getByRole("textbox", { name: "Project folder path" })
      .fill(project.path);
    await add.getByRole("button", { name: "Add", exact: true }).click();
    await expect(add).toHaveCount(0);
    await expect
      .poll(
        async () =>
          (await controlRequests(page)).filter(
            ({ op }) => op === "project.memory_preview",
          ).length,
      )
      .toBe(1);
    await expect(page.getByRole("dialog", { name: memoryTitle })).toHaveCount(
      0,
    );
  },
);

async function addCompactionSettingsReplies(
  page: Page,
  locale: "ru" | "en",
  desktop: boolean,
) {
  const settingsRegistry = JSON.parse(
    readFileSync(
      new URL(
        "../../crates/ade-core/src/settings/registry.json",
        import.meta.url,
      ),
      "utf8",
    ),
  ) as Session_setting_definition[];
  const values = {
    compaction_rule_paths: ["docs/ROLE-RULES.md"],
    compaction_decisions_path: "docs/DECISIONS.md",
    compaction_records_directory: "/projects/records",
  };
  const replies = settingsRegistry.flatMap((setting) => {
    const value = values[setting.id as keyof typeof values];
    return value === undefined
      ? []
      : [[setting.id, { setting, value, configured: true }] as const];
  });
  await page.addInitScript(
    ({ replies, locale, desktop, projectId }) => {
      type Packet = { index: number; message: Uint8Array };
      type Bridge = {
        invoke(command: string, args: unknown): Promise<unknown>;
        transformCallback(callback: (packet: Packet) => void): number;
      };
      const target = window as Window & {
        __TAURI_INTERNALS__?: Bridge;
        ADE_CONTROL_REQUESTS?: { op: string; args: Record<string, unknown> }[];
      };
      const results = new Map(replies);
      const encoder = new TextEncoder();
      const decoder = new TextDecoder();
      const inFlight = new Map<number, (typeof replies)[number][1]>();
      localStorage.setItem("ade.ui.language.v1", locale);
      if (desktop)
        Reflect.set(window, "__ADE_DESKTOP__", { locale, ownFrame: false });

      function extend(bridge: Bridge) {
        const send = bridge.invoke.bind(bridge);
        bridge.invoke = async (command, args) => {
          if (desktop && command === "plugin:dialog|open") {
            const { options } = args as {
              options: { directory: boolean; multiple: boolean };
            };
            return options.directory && !options.multiple
              ? "/projects/team-records"
              : null;
          }
          if (
            command === "core_send" &&
            args instanceof Uint8Array &&
            args[0] === 0
          ) {
            const frame = JSON.parse(decoder.decode(args.subarray(1))) as {
              id: number;
              op: string;
              args?: { id: string; project_id?: string; value?: unknown };
            };
            const request = frame.args;
            const result = request && results.get(request.id);
            if (request?.project_id === projectId && result) {
              const key = "ade295." + request.id;
              if (frame.op === "settings.set") {
                target.ADE_CONTROL_REQUESTS?.push({
                  op: frame.op,
                  args: request,
                });
                sessionStorage.setItem(key, JSON.stringify(request.value));
              }
              if (frame.op === "settings.get" || frame.op === "settings.set") {
                const saved = sessionStorage.getItem(key);
                inFlight.set(frame.id, {
                  ...result,
                  value:
                    saved === null
                      ? result.value
                      : (JSON.parse(saved) as typeof result.value),
                });
              }
            }
          }
          return send(command, args);
        };
        const register = bridge.transformCallback.bind(bridge);
        bridge.transformCallback = (callback) =>
          register((packet) => {
            if (packet.message?.[0] === 0 && inFlight.size > 0) {
              const frame = JSON.parse(
                decoder.decode(packet.message.subarray(1)),
              ) as {
                id: number;
                t: string;
                ev: number;
              };
              const result = inFlight.get(frame.id);
              if (frame.t === "res" && result !== undefined) {
                inFlight.delete(frame.id);
                const body = encoder.encode(
                  JSON.stringify({
                    t: "res",
                    id: frame.id,
                    ev: frame.ev,
                    ok: true,
                    result,
                  }),
                );
                const message = new Uint8Array(body.length + 1);
                message.set(body, 1);
                callback({ ...packet, message });
                return;
              }
            }
            callback(packet);
          });
      }

      if (target.__TAURI_INTERNALS__) {
        extend(target.__TAURI_INTERNALS__);
      } else {
        Object.defineProperty(target, "__TAURI_INTERNALS__", {
          configurable: true,
          set(bridge: Bridge) {
            extend(bridge);
            Object.defineProperty(target, "__TAURI_INTERNALS__", {
              configurable: true,
              writable: true,
              value: bridge,
            });
          },
        });
      }
    },
    { replies, locale, desktop, projectId: teamId },
  );
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`ADE-208 project settings at ${width}px`, async ({
    page,
    browserName,
  }, info) => {
    test.skip(browserName !== "chromium", "one browser draws the comparison");
    await open(page, width, `/?project=${teamId}&tab=settings`);
    const settings = page.locator(".project-settings");
    const overview = settings.getByRole("switch").first();
    const mode = settings.getByRole("combobox", { name: "Режим проекта" });
    const projects = page.locator("#projects .project-list");
    const rail = page.locator(".workspace > .sections");
    await expect(overview).toBeVisible();
    await expect(mode).toContainText("Команда");
    if (width >= 1024) await expect(projects).toBeVisible();
    if (width >= 1200) await expect(rail).toBeVisible();
    if (width === 1024) await expect(rail).toBeHidden();
    await noSideScroll(page, width);
    await page.evaluate(() => document.fonts.ready);
    await overview.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-208-settings-project-${width}.png`),
      animations: "disabled",
    });
    await mode.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-208-settings-project-mode-${width}.png`),
      animations: "disabled",
    });
    if (width === 1024) {
      await page.locator(".topbar-menu").click();
      await expect(page.locator("dialog.drawer[open]")).toBeVisible();
      await shot(page, {
        path: info.outputPath("ade-208-settings-project-1024-drawer.png"),
        animations: "disabled",
      });
    }
  });
}

async function open(
  page: Page,
  width: number,
  url: string,
  setup: Partial<ControlSetup> = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto(url);
}

/** Focus reached by the keyboard draws the app's 2 px ring. */
async function expectRing(control: Locator) {
  await expect(control).toBeFocused();
  expect(
    await control.evaluate((element) => {
      const style = getComputedStyle(element);
      return (
        element.matches(":focus-visible") &&
        style.outlineStyle !== "none" &&
        Number.parseFloat(style.outlineWidth) >= 2
      );
    }),
    "a control the keyboard reached shows its ring",
  ).toBe(true);
}

/** Puts keyboard focus on a control: script focus, then one step back and forth. */
async function tabTo(page: Page, control: Locator) {
  await control.focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  await expectRing(control);
}

async function noSideScroll(page: Page, width: number) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
}

/** The requests that change something, in the order the page sent them. */
async function writes(page: Page) {
  return (await controlRequests(page)).filter(
    ({ op }) => !op.endsWith(".list"),
  );
}

const waitingCard = (page: Page) =>
  page.getByRole("region", { name: "Ждёт вас" });
const approvalItem = (scope: Locator, id: string) =>
  scope.locator(`[data-approval="${id}"]`);
const approvalRow = (scope: Locator, id: string) =>
  approvalItem(scope, id).locator(".approval-row");

const why: Record<string, string> = {
  overage_account: "Платная работа после лимита",
  api_account: "Аккаунт с оплатой за использование",
  standing_role: "Новая постоянная роль",
  external_worktree: "Папка вне раскладки adehq",
  ignored_files: "В папке есть игнорируемые файлы",
  cli_write: "Запрос из командной строки без сессии",
  cli_session: "Доступ из командной строки на неделю",
  unmeasured_limit: "Расход подписки не измерить, а у проекта стоит предел",
};

/** The same reasons, short, as the closed row names them. */
const tags: Record<string, string> = {
  overage_account: "Платная работа после лимита",
  api_account: "оплата за использование",
  standing_role: "постоянная роль",
  external_worktree: "папка вне adehq",
  ignored_files: "игнорируемые файлы",
  cli_write: "без сессии",
  cli_session: "сессия на неделю",
  unmeasured_limit: "расход не измерить",
};

type ApprovalReason = keyof ReturnType<typeof eachReason>;

// A single pass over all eight rows can exhaust the test budget on slow runners.
const reasonGroups = {
  "account and role approvals": [
    "overage_account",
    "api_account",
    "standing_role",
    "unmeasured_limit",
  ],
  "worktree and command-line approvals": [
    "external_worktree",
    "ignored_files",
    "cli_write",
    "cli_session",
  ],
} satisfies Record<string, ApprovalReason[]>;

const details: Partial<Record<ApprovalReason, readonly string[]>> = {
  overage_account: [
    "Claude, основной",
    "payments/f-412-card-form",
    "Задача F-412",
  ],
  api_account: ["по умолчанию в Codex"],
  ignored_files: ["target/"],
  cli_session: ["night-lead"],
};

/** Nothing of an element is cut off on its line. */
const whole = (element: Element) => element.scrollWidth <= element.clientWidth;

async function captureApproval(item: Locator, width: number, path: string) {
  const page = item.page();
  await page.evaluate(() => document.fonts.ready);
  if (width === 390) {
    // Keep the sticky header above the crop even for a row taller than the viewport.
    await page.evaluate(() => window.scrollTo({ top: 0, behavior: "instant" }));
  } else {
    await item.evaluate((element) =>
      element.scrollIntoView({ block: "center", behavior: "instant" }),
    );
  }

  // Choose the page crop using consecutive measurements of the rendered row.
  let previous:
    { x: number; y: number; width: number; height: number } | undefined;
  await expect
    .poll(
      async () => {
        const box = await item.evaluate((element) => {
          const { x, y, width, height } = element.getBoundingClientRect();
          return {
            x: x + window.scrollX,
            y: y + window.scrollY,
            width,
            height,
          };
        });
        const stable =
          box.width > 0 &&
          box.height > 0 &&
          previous !== undefined &&
          box.x === previous.x &&
          box.y === previous.y &&
          box.width === previous.width &&
          box.height === previous.height;
        previous = box;
        return stable;
      },
      { message: "the expanded approval has stable bounds for its screenshot" },
    )
    .toBe(true);

  const clip = previous!;
  const documentSize = await page.evaluate(() => ({
    width: document.documentElement.scrollWidth,
    height: document.documentElement.scrollHeight,
  }));
  expect(clip.x).toBeGreaterThanOrEqual(0);
  expect(clip.y).toBeGreaterThanOrEqual(0);
  expect(clip.x + clip.width).toBeLessThanOrEqual(documentSize.width);
  expect(clip.y + clip.height).toBeLessThanOrEqual(documentSize.height);
  await shot(page, { path, clip, fullPage: true, animations: "disabled" });
}

for (const width of widths) {
  for (const [group, reasons] of Object.entries(reasonGroups)) {
    test(`${group} explain each reason at ${width}px`, async ({
      page,
    }, info) => {
      const approvals = eachReason();
      // The account's present terms: a request with others offers no approval.
      approvals.standing_role.subject.terms.overage = "possible";
      await open(page, width, `/?project=${teamId}`, {
        approvals: Object.values(approvals),
      });
      const card = waitingCard(page);
      await expect(card.locator(".count").first()).toHaveText("8");
      await card.getByRole("button", { name: "Показать все (8)" }).click();
      await expect(card.locator(".approval-row")).toHaveCount(8);
      for (const reason of reasons) {
        const { id } = approvals[reason];
        const item = approvalItem(card, id);
        const row = approvalRow(card, id);
        await expect(row).toHaveAttribute("aria-expanded", "false");
        // Closed, the row names the reason short and the action whole.
        await expect(item.locator(".approval-tags")).toHaveText(tags[reason]!);
        expect(await row.locator(".approval-what").evaluate(whole)).toBe(true);
        await row.click();
        await expect(row).toHaveAttribute("aria-expanded", "true");
        await expect(item.locator(".approval-facts")).toContainText(
          why[reason]!,
        );
        await expect(
          item.getByRole("button", { name: "Разрешить", exact: true }),
        ).toBeVisible();
        await expect(
          item.getByRole("button", { name: "Отклонить" }),
        ).toBeVisible();
        // 5.4: a consent exists only for a subscription's overage.
        const consent = item.getByRole("button", {
          name: "Разрешить платную работу после лимита",
        });
        await expect(consent).toHaveCount(reason === "overage_account" ? 1 : 0);
        if (reason === "overage_account") {
          await expect(consent).toHaveAccessibleDescription(
            /«Claude, основной» в этом проекте/,
          );
        }
        for (const detail of details[reason] ?? []) {
          await expect(item).toContainText(detail);
        }
        await captureApproval(
          item,
          width,
          info.outputPath(`approval-${reason}-${String(width)}.png`),
        );
      }
      await noSideScroll(page, width);
    });
  }

  test(`approve one, deny another and allow in the project at ${width}px`, async ({
    page,
  }) => {
    const reasons = eachReason();
    const overage = reasons.overage_account;
    const outside = reasons.external_worktree;
    const typed = reasons.cli_write;
    await open(page, width, `/?project=${teamId}`, {
      approvals: [overage, outside, typed],
    });
    const card = waitingCard(page);
    await expect(card.locator(".approval-row")).toHaveCount(3);

    // By keyboard: open the second row and approve it.
    await tabTo(page, approvalRow(card, outside.id));
    await page.keyboard.press("Enter");
    await expect(approvalRow(card, outside.id)).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    await page.keyboard.press("Tab");
    const approve = approvalItem(card, outside.id).getByRole("button", {
      name: "Разрешить",
    });
    await expectRing(approve);
    await page.keyboard.press("Enter");
    await expect(approvalItem(card, outside.id)).toHaveCount(0);
    // The row now in its place takes focus.
    await expect(approvalRow(card, typed.id)).toBeFocused();

    // Then deny the next one, still by keyboard.
    await page.keyboard.press("Enter");
    await page.keyboard.press("Tab");
    await page.keyboard.press("Tab");
    await expectRing(
      approvalItem(card, typed.id).getByRole("button", { name: "Отклонить" }),
    );
    await page.keyboard.press("Enter");
    await expect(approvalItem(card, typed.id)).toHaveCount(0);
    await expect(approvalRow(card, overage.id)).toBeFocused();

    // The second button: the consent, then the approval.
    await approvalRow(card, overage.id).click();
    await approvalItem(card, overage.id)
      .getByRole("button", { name: "Разрешить платную работу после лимита" })
      .click();
    await expect(card.locator(".approval")).toHaveCount(0);
    await expect(card.getByRole("heading", { name: /Ждёт вас/ })).toBeFocused();

    expect(await writes(page)).toEqual([
      {
        op: "control.approval.decide",
        args: { approval_id: outside.id, decision: "approve" },
      },
      {
        op: "control.approval.decide",
        args: { approval_id: typed.id, decision: "deny" },
      },
      {
        op: "control.overage.set",
        args: { project_id: teamId, account_id: mainAccount, allowed: true },
      },
      {
        op: "control.approval.decide",
        args: { approval_id: overage.id, decision: "approve" },
      },
    ]);
  });
}

test(
  "a consent that fails approves nothing",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { overage_account: overage } = eachReason();
    await open(page, 1440, `/?project=${teamId}`, {
      approvals: [overage],
      refuseConsent: true,
    });
    const item = approvalItem(waitingCard(page), overage.id);
    await approvalRow(waitingCard(page), overage.id).click();
    await item
      .getByRole("button", { name: "Разрешить платную работу после лимита" })
      .click();
    await expect(item.getByRole("alert")).toHaveText(
      "Разрешение не сохранено, запрос не разрешён. Попробуйте ещё раз.",
    );
    expect((await writes(page)).map(({ op }) => op)).toEqual([
      "control.overage.set",
    ]);
  },
);

test("a consent saved before its approval failed stays said", async ({
  page,
}) => {
  const { overage_account: overage } = eachReason();
  await open(page, 1440, `/?project=${teamId}`, {
    approvals: [overage],
    expireOnDecide: true,
  });
  const card = waitingCard(page);
  await approvalRow(card, overage.id).click();
  await approvalItem(card, overage.id)
    .getByRole("button", { name: "Разрешить платную работу после лимита" })
    .click();
  // The approval expired and its row left; the consent stays in force.
  await expect(approvalItem(card, overage.id)).toHaveCount(0);
  const kept = card.locator(".approval-kept");
  await expect(kept).toContainText(
    "Разрешение на платную работу после лимита для «Claude, основной» сохранено, а сам запрос не разрешён.",
  );
  await expect(kept).toContainText(
    "Запретить её можно в настройках проекта, «Платная работа после лимита».",
  );
  expect((await writes(page)).map(({ op }) => op)).toEqual([
    "control.overage.set",
    "control.approval.decide",
  ]);
  await tabTo(page, kept.getByRole("button", { name: "Понятно" }));
  await page.keyboard.press("Enter");
  await expect(kept).toHaveCount(0);
  await expect(card.getByRole("heading", { name: /Ждёт вас/ })).toBeFocused();
});

test(
  "a consent whose approval reply was lost waits for the core's word",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { overage_account: overage } = eachReason();
    // The core saves the consent and approves; the line drops before the
    // approval's event and reply reach the window.
    await open(page, 1440, `/?project=${teamId}`, {
      approvals: [overage],
      loseDecideReply: true,
    });
    const card = waitingCard(page);
    await approvalRow(card, overage.id).click();
    await approvalItem(card, overage.id)
      .getByRole("button", { name: "Разрешить платную работу после лимита" })
      .click();
    const kept = card.locator(".approval-kept");
    await expect(kept).toContainText(
      "Разрешение на платную работу после лимита для «Claude, основной» сохранено. Ответ на сам запрос пропал вместе со связью: разрешён ли он, станет видно, когда связь с ядром вернётся.",
    );
    await expect(kept).not.toContainText("не разрешён");
    await expect(kept).toContainText(
      "Запретить её можно в настройках проекта, «Платная работа после лимита».",
    );
    // Back in reach, the window reads the approval from the core and says
    // what became of it.
    await controlOnline(page);
    await expect(kept).toContainText(
      "Разрешение на платную работу после лимита для «Claude, основной» сохранено, и сам запрос разрешён.",
      // The window retries the core after 1, 2, 4 and 8 s while it is away.
      { timeout: 15_000 },
    );
    await expect(approvalItem(card, overage.id)).toHaveCount(0);
    const requests = await controlRequests(page);
    expect(
      requests.filter(({ op }) => !op.endsWith(".list")).map(({ op }) => op),
    ).toEqual(["control.overage.set", "control.approval.decide"]);
    expect(requests).toContainEqual({
      op: "control.approval.list",
      args: { project_id: teamId },
    });
  },
);

test(
  "a card gives no consent once its account's terms changed",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { overage_account: overage } = eachReason();
    // The card shows «adehq не знает, включена ли оплата»; the account now can spend.
    await open(page, 1440, `/?project=${teamId}`, {
      approvals: [overage],
      overage: { [mainAccount]: "possible" },
    });
    const item = approvalItem(waitingCard(page), overage.id);
    await approvalRow(waitingCard(page), overage.id).click();
    await expect(
      item.getByRole("button", {
        name: "Разрешить платную работу после лимита",
      }),
    ).toHaveCount(0);
    await expect(item.locator(".approval-facts")).toContainText(
      "adehq не знает, включена ли оплата · сейчас: Возможна доплата после лимита",
    );
    await expect(item.locator(".approval-changed")).toContainText(
      "Условия изменились после запроса: у «Claude, основной» теперь «Возможна доплата после лимита».",
    );
    expect(await writes(page)).toEqual([]);
  },
);

test(
  "a subscription that became an API key says that work can cost money",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description:
        "The visible consent wording runs in Chromium in quick and in WebKit at night.",
    },
  },
  async ({ page }) => {
    const { overage_account, api_account } = eachReason();
    const request = {
      ...overage_account,
      subject: {
        ...overage_account.subject,
        account_label: api_account.subject.account_label,
        terms: {
          ...overage_account.subject.terms,
          client: api_account.subject.terms.client,
          account_id: api_account.subject.terms.account_id,
        },
      },
    };
    await open(page, 1440, `/?project=${teamId}`, { approvals: [request] });
    const card = waitingCard(page);
    await approvalRow(card, request.id).click();
    const item = approvalItem(card, request.id);
    await expect(item.locator(".approval-changed")).toContainText(
      "теперь «работа на этом аккаунте может стоить денег».",
    );
    await expect(
      item.locator(".approval-actions").getByRole("button"),
    ).toHaveText(["Отклонить"]);
  },
);

for (const width of widths) {
  test(`a long brief folds to four lines at ${width}px`, async ({
    page,
  }, info) => {
    const approval = withLongBrief();
    await open(page, width, `/?project=${teamId}`, { approvals: [approval] });
    const item = approvalItem(waitingCard(page), approval.id);
    await approvalRow(waitingCard(page), approval.id).click();
    const body = item.locator(".approval-text-body");
    await expect(body).toHaveAttribute("data-clamped", "");
    const folded = await body.evaluate((element) => element.clientHeight);
    await shot(item, {
      path: info.outputPath(`approval-long-brief-${String(width)}.png`),
      animations: "disabled",
    });
    const toggle = item.getByRole("button", { name: "Показать весь текст" });
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await toggle.click();
    await expect(body).not.toHaveAttribute("data-clamped", "");
    expect(
      await body.evaluate((element) => element.clientHeight),
    ).toBeGreaterThan(folded);
    await expect(
      item.getByText("Агент прислал больше: здесь первые 2 000 знаков."),
    ).toBeVisible();
    await expect(
      item.getByRole("button", { name: "Свернуть текст" }),
    ).toHaveAttribute("aria-expanded", "true");
    await noSideScroll(page, width);
    await shot(item, {
      path: info.outputPath(`approval-long-brief-open-${String(width)}.png`),
      animations: "disabled",
    });
  });

  test(`a decided approval hands focus to the next project's at ${width}px`, async ({
    page,
  }) => {
    const { cli_write: typed, cli_session: session } = eachReason();
    await open(page, width, "/?section=overview", {
      approvals: [
        { ...typed, project_id: teamId },
        { ...session, project_id: singleId },
      ],
    });
    const rows = page.locator(".waiting-page .approval");
    await expect(rows).toHaveCount(2);
    // Each row names its own project.
    const project = (id: string) =>
      approvalItem(page.locator(".waiting-page"), id).locator(
        ".approval-project",
      );
    await expect(project(typed.id)).toHaveText("Платёжный шлюз");
    await expect(project(session.id)).toHaveText("Сайт");
    const [firstId, nextId] = await rows.evaluateAll((items) =>
      items.map((item) => (item as HTMLElement).dataset.approval ?? ""),
    );
    const first = approvalItem(page.locator(".waiting-page"), firstId!);
    const next = approvalItem(page.locator(".waiting-page"), nextId!);
    // By keyboard: open the first project's only row and approve it.
    await tabTo(page, first.locator(".approval-row"));
    await page.keyboard.press("Enter");
    await page.keyboard.press("Tab");
    await expectRing(first.getByRole("button", { name: "Разрешить" }));
    await page.keyboard.press("Enter");
    await expect(first).toHaveCount(0);
    // The next row takes focus, though it is another project's.
    await expect(next.locator(".approval-row")).toBeFocused();
    await next.locator(".approval-row").click();
    await next.getByRole("button", { name: "Отклонить" }).click();
    await expect(rows).toHaveCount(0);
    // None is left: the page's heading.
    await expect(page.locator("#section-title")).toBeFocused();
  });

  test(`ten pending approvals in «Обзор» at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, "/?section=overview", { approvals: tenPending() });
    const group = page.locator('.waiting-kind[data-kind="approvals"]');
    await expect(group.getByRole("heading")).toContainText("10");
    await expect(group.locator(".approval-row")).toHaveCount(5);
    // Every row names the project.
    const projects = group.locator(".approval-row .approval-project");
    await expect(projects).toHaveText(Array(5).fill("Платёжный шлюз"));
    await shot(page, {
      path: info.outputPath(`approvals-ten-${String(width)}.png`),
      animations: "disabled",
    });
    await group.getByRole("button", { name: "Показать все (10)" }).click();
    await expect(group.locator(".approval-row")).toHaveCount(10);
    await expect(projects).toHaveText(Array(10).fill("Платёжный шлюз"));
    await noSideScroll(page, width);
    await shot(page, {
      path: info.outputPath(`approvals-ten-all-${String(width)}.png`),
      animations: "disabled",
      fullPage: true,
    });
  });

  test(`the roster shows the set, the starter and an unverified launch at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, `/?project=${teamId}&tab=agents`);
    await page.locator(".row-fold-toggle").click();
    const worker = page
      .locator(".roster-item")
      .filter({ hasText: "Разработчик 2" });
    const line = worker.locator(".roster-launch");
    await expect(line).toHaveAttribute("data-launch", "unverified");
    const identity = worker.locator(".agent-row-line");
    await expect(identity.locator(".role-control")).toHaveAttribute(
      "data-set",
      "worker",
    );
    await expect(identity).toContainText("Worker");
    await expect(identity).toContainText("Не убирать");
    await expect(line).toContainText("Запуск не подтверждён");
    // The lead never started: its row still names its set and starter.
    await expect(
      page.locator(".roster-item").filter({
        has: page.locator('.role-control[data-set="lead"]'),
      }),
    ).toContainText("Запустили вы");
    await noSideScroll(page, width);
    await shot(page, {
      path: info.outputPath(`roster-unverified-${String(width)}.png`),
      animations: "disabled",
    });
    await tabTo(page, worker.locator(".agent-row"));
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/tab=terminals/);
  });

  test(`the role header shows an unverified launch and changes the set at ${width}px`, async ({
    page,
  }, info) => {
    await open(
      page,
      width,
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const header = page.locator(".project-terminals .role-tab-header");
    if (width === 390) {
      const summary = header.locator(
        '.role-summary > .role-tab-state[data-launch="unverified"]',
      );
      const detail = header.locator(
        '.role-details .role-launch[data-launch="unverified"]',
      );
      const details = header.getByRole("button", {
        name: "Об агенте",
        exact: true,
      });
      await expect(summary).toBeVisible();
      await expect(summary).toContainText("Запуск не подтверждён");
      await expect(detail).toBeHidden();
      await details.click();
      await expect(detail).toBeVisible();
      await expect(detail).toContainText("Запуск не подтверждён");
      await expect(detail).toContainText(
        "За 30 секунд от Claude Code не пришло подтверждение",
      );
      await expect(header.locator(".role-control")).toBeVisible();
      await expect(header.locator(".role-control")).toHaveAttribute(
        "data-set",
        "worker",
      );
      await noSideScroll(page, width);
      await shot(header, {
        path: info.outputPath(`role-unverified-${String(width)}.png`),
        animations: "disabled",
      });
      await details.click();
    } else {
      const notice = header.locator('[data-launch="unverified"]');
      await expect(notice).toContainText("Запуск не подтверждён");
      await expect(notice).toContainText(
        "За 30 секунд от Claude Code не пришло подтверждение",
      );
      await expect(header.locator(".role-control")).toHaveAttribute(
        "data-set",
        "worker",
      );
      await noSideScroll(page, width);
      await shot(header, {
        path: info.outputPath(`role-unverified-${String(width)}.png`),
        animations: "disabled",
      });
    }

    const more = header.getByRole("button", { name: "Ещё действия" });
    await more.click();
    await header.getByRole("button", { name: "Права в adehq" }).click();
    const form = page.getByRole("form", { name: "Права в adehq" });
    const change = header.getByRole("button", { name: "Права в adehq" });
    await expect(form.getByRole("radio", { checked: true })).toBeFocused();
    // Escape returns to the action and keeps the menu open.
    await page.keyboard.press("Escape");
    await expect(form).toHaveCount(0);
    await expect(change).toBeFocused();

    await change.click();
    // A team project offers no `agent` set (6.2).
    await expect(form.getByRole("radio", { name: /^Agent\b/ })).toHaveCount(0);
    await form.getByRole("radio", { name: /^Reviewer/ }).check();
    await shot(form, {
      path: info.outputPath(`role-set-form-${String(width)}.png`),
      animations: "disabled",
    });
    await form.getByRole("button", { name: "Сохранить" }).click();
    await expect(form).toHaveCount(0);
    if (width === 390) {
      const details = header.getByRole("button", {
        name: "Об агенте",
        exact: true,
      });
      await details.click();
      await expect(header.locator(".role-control")).toBeVisible();
      await expect(header.locator(".role-control")).toHaveAttribute(
        "data-set",
        "reviewer",
      );
      await details.click();
    } else {
      await expect(header.locator(".role-control")).toHaveAttribute(
        "data-set",
        "reviewer",
      );
    }
    expect(await writes(page)).toEqual([
      {
        op: "role.set_control",
        args: { role_id: workerRole, set: "reviewer" },
      },
    ]);

    if (width === 390) await more.click();
    await change.click();
    await form.getByRole("button", { name: "Отмена" }).click();
    await expect(form).toHaveCount(0);
    await expect(change).toBeFocused();
    await expect(header.locator(".role-control")).toHaveAttribute(
      "data-set",
      "reviewer",
    );
  });

  test(`a single agent's «Ждёт вас» answers its approvals at ${width}px`, async ({
    page,
  }, info) => {
    const { cli_write: typed } = eachReason();
    const approval = { ...typed, project_id: singleId };
    await open(page, width, `/?project=${singleId}`, {
      approvals: [approval],
    });
    const card = page.getByRole("region", { name: "Ждёт вас" });
    await expect(card.locator(".count").first()).toHaveText("1");
    const header = page.locator(
      // The terminals panel, hidden here, has the same header.
      ".project-panel-overview .role-tab-header",
    );
    await expect(header.locator('[data-launch="unverified"]')).toBeVisible();
    await approvalRow(card, approval.id).click();
    await noSideScroll(page, width);
    await shot(page, {
      path: info.outputPath(`single-waiting-${String(width)}.png`),
      animations: "disabled",
    });
    await approvalItem(card, approval.id)
      .getByRole("button", { name: "Разрешить" })
      .click();
    await expect(approvalItem(card, approval.id)).toHaveCount(0);
    // «Ждёт вас» left with its last approval; its quiet line takes focus.
    await expect(
      page.locator(".project-panel-overview .single-agent-waiting-none"),
    ).toBeFocused();
    expect(await writes(page)).toEqual([
      {
        op: "control.approval.decide",
        args: { approval_id: approval.id, decision: "approve" },
      },
    ]);
    await header
      .getByRole("button", { name: "Открыть вкладку «Агент»" })
      .click();
    await expect(page).toHaveURL(/tab=terminals/);
  });

  test(`command line sessions, full and empty, at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, "/?section=settings&settings=cli", { sessions });
    const list = page.locator(".control-list");
    await expect(list.locator(".control-item")).toHaveCount(2);
    await expect(list).toContainText("night-lead");
    await expect(list).toContainText("Платёжный шлюз");
    await noSideScroll(page, width);
    await shot(page, {
      path: info.outputPath(`sessions-full-${String(width)}.png`),
      animations: "disabled",
    });
    const end = page.getByRole("button", {
      name: "Завершить сессию «night-lead»",
    });
    await tabTo(page, end);
    await page.keyboard.press("Enter");
    await expect(list.locator(".control-item")).toHaveCount(1);
    await expect(
      page.getByRole("button", { name: "Завершить сессию «site-pm»" }),
    ).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page.getByText("Открытых сессий нет.")).toBeVisible();
    expect(await writes(page)).toEqual([
      { op: "control.session.end", args: { name: "night-lead" } },
      { op: "control.session.end", args: { name: "site-pm" } },
    ]);
    await shot(page, {
      path: info.outputPath(`sessions-empty-${String(width)}.png`),
      animations: "disabled",
    });
  });

  test(`overage consents and the project mode, full and empty, at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, `/?project=${teamId}&tab=settings`, { consents });
    const group = page.getByRole("group", {
      name: /Платная работа после лимита/,
    });
    await expect(group.locator(".control-item")).toHaveCount(2);
    await expect(group).toContainText("Claude, ночной");
    await expect(group).toContainText("Не действует");
    const why = group.getByText(
      "Условия аккаунта изменились после разрешения.",
      { exact: true },
    );
    await expect(why).toBeVisible();
    const mode = page.getByRole("combobox", { name: "Режим проекта" });
    await expect(mode).toContainText("Команда");
    await noSideScroll(page, width);
    // ADE-183: the card's title lies inside the card, at the inset of the
    // project mode card's title; on build 221 it sat on the top border.
    const titleInset = (card: Locator) =>
      card.evaluate((element) => {
        const box = element.getBoundingClientRect();
        const title = element.firstElementChild!.getBoundingClientRect();
        return {
          inside:
            title.left >= box.left &&
            title.right <= box.right &&
            title.top >= box.top &&
            title.bottom <= box.bottom,
          top: Math.round(title.top - box.top),
          left: Math.round(title.left - box.left),
        };
      });
    const consentsTitle = await titleInset(group);
    expect(consentsTitle.inside).toBe(true);
    expect(consentsTitle).toEqual(
      await titleInset(page.locator(".control-project-mode")),
    );
    await group.scrollIntoViewIfNeeded();
    await page.evaluate(() => document.fonts.ready);
    await shot(page, {
      path: info.outputPath(`settings-overspend-${String(width)}.png`),
      animations: "disabled",
    });
    await shot(group, {
      path: info.outputPath(`consents-full-${String(width)}.png`),
      animations: "disabled",
    });
    const revoke = group.getByRole("button", {
      name: "Запретить платную работу после лимита для «Claude, ночной»",
    });
    await tabTo(page, revoke);
    await page.keyboard.press("Enter");
    await expect(group.locator(".control-item")).toHaveCount(1);
    await group
      .getByRole("button", {
        name: "Запретить платную работу после лимита для «Claude, резервный»",
      })
      .click();
    await expect(group).toContainText("Разрешений нет.");
    await shot(group, {
      path: info.outputPath(`consents-empty-${String(width)}.png`),
      animations: "disabled",
    });

    await mode.click();
    await page.getByRole("option", { name: /^Один агент/ }).click();
    // Nothing on the page waits for the reply, so wait for the request.
    await expect
      .poll(() => writes(page))
      .toEqual([
        {
          op: "control.overage.set",
          args: {
            project_id: teamId,
            account_id: nightAccount,
            allowed: false,
          },
        },
        {
          op: "control.overage.set",
          args: {
            project_id: teamId,
            account_id: spareAccount,
            allowed: false,
          },
        },
        {
          op: "project.set_agent_mode",
          args: { project_id: teamId, mode: "single" },
        },
      ]);
  });

  test(`without role control none of it shows at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, "/?section=settings&settings=cli", {
      available: false,
      approvals: Object.values(eachReason()),
      sessions,
      consents,
    });
    const cause = page.locator(".control-unavailable");
    await expect(cause).toHaveAttribute("data-control-cause", "no_containment");
    await expect(cause).toHaveText(
      "Управление ролями из командной строки и подтверждённые сессии здесь недоступны. Запускайте роли и управляйте ими в окне adehq.",
    );
    await expect(page.locator(".control-list")).toHaveCount(0);
    await noSideScroll(page, width);
    await shot(page, {
      path: info.outputPath(`settings-no-control-${String(width)}.png`),
      animations: "disabled",
    });

    expect(await controlRequests(page)).toEqual([]);

    await page.goto(`/?project=${teamId}`);
    await expect(page.locator("#project-title")).toContainText(
      "Платёжный шлюз",
    );
    await expect(page.locator(".approval-row")).toHaveCount(0);
    expect(await controlRequests(page)).toEqual([]);

    await page.goto(`/?project=${teamId}&tab=settings`);
    await expect(page.locator("#project-title")).toContainText(
      "Платёжный шлюз",
    );
    await expect(
      page.getByRole("combobox", { name: "Режим проекта" }),
    ).toHaveCount(0);
    await expect(
      page.getByRole("group", { name: /Платная работа после лимита/ }),
    ).toHaveCount(0);
    expect(await controlRequests(page)).toEqual([]);

    await page.goto(`/?project=${teamId}&tab=agents`);
    await expect(
      page.locator(".roster-item").filter({ hasText: "Разработчик 2" }),
    ).toBeVisible();
    await expect(page.locator(".roster-launch")).toHaveCount(0);

    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const header = page.locator(".project-terminals .role-tab-header");
    await header.getByRole("button", { name: "Ещё действия" }).click();
    await expect(
      header.getByRole("group", { name: "Ещё действия" }),
    ).toBeVisible();
    await expect(
      header.getByRole("button", { name: "Права в adehq" }),
    ).toHaveCount(0);
    await expect(header.locator(".role-control")).toHaveCount(0);
    await expect(header.locator("[data-launch]")).toHaveCount(0);
    expect(await controlRequests(page)).toEqual([]);
  });
}

test(
  "a single agent has no alternative role permissions",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, 390, `/?project=${singleId}`);
    const header = page.locator(".project-panel-overview .role-tab-header");
    await expect(header.locator(".role-control")).toHaveAttribute(
      "data-set",
      "agent",
    );
    await header.getByRole("button", { name: "Ещё действия" }).click();
    const menu = header.getByRole("group", { name: "Ещё действия" });
    await expect(
      menu.getByRole("button", { name: "Восстановление" }),
    ).toBeVisible();
    await expect(
      menu.getByRole("button", { name: "Память после длинного разговора" }),
    ).toBeVisible();
    await expect(
      menu.getByRole("button", { name: "Права в adehq" }),
    ).toHaveCount(0);
  },
);

test("@chromium a standing Codex agent has no memory item in its menu or search", async ({
  page,
}) => {
  const terminal = terminals.find(({ id }) => id === agentTerminal)!;
  const agent = terminal.agent!;
  const role = roles.find(({ id }) => id === agent.role_id)!;
  await open(page, 390, `/?project=${singleId}`, {
    terminals: [
      {
        ...terminal,
        accounts: [],
        agent: {
          ...agent,
          client: "codex",
          model: null,
          session: { ...agent.session, client: "codex" },
        },
      },
    ],
    roles: [{ ...role, client: "codex", model: null }],
  });
  const header = page.locator(".project-panel-overview .role-tab-header");
  await expect(header.locator(".role-control")).toHaveAttribute(
    "data-set",
    "agent",
  );
  const more = header.getByRole("button", { name: "Ещё действия" });
  await more.click();
  const menu = header.getByRole("group", { name: "Ещё действия" });
  const memory = "Память после длинного разговора";
  const recovery = "Восстановление";
  await expect(
    menu.getByRole("button", { name: recovery, exact: true }),
  ).toBeVisible();
  await expect(
    menu.getByRole("button", { name: memory, exact: true }),
  ).toHaveCount(0);
  await more.click();

  await page.keyboard.press("Control+K");
  const palette = page.getByRole("dialog", { name: "Палитра команд" });
  const search = palette.getByRole("combobox");
  await search.fill(recovery);
  await expect(
    palette.getByRole("option", { name: recovery, exact: true }),
  ).toBeVisible();
  await search.fill(memory);
  await expect(
    palette.getByRole("option", { name: memory, exact: true }),
  ).toHaveCount(0);
});

type PermissionState = {
  frame: number | null;
  screen: number | null;
  toolbar: number | null;
  attachment: string | null;
  toolbarState: string | null;
  terminalShown: boolean;
  attachControl: boolean;
  outputControl: boolean;
  menuExpanded: boolean;
  formExpanded: boolean;
};

type PermissionFence = "start" | "more-click" | "radio-focus" | "end";
type PermissionEvent =
  | { kind: PermissionFence; state: PermissionState }
  | {
      kind: "mutation";
      count: number;
      drained: boolean;
      state: PermissionState;
    }
  | { kind: "resize"; toolbar: number | null; blockSize: number | null };
type PermissionRecording = {
  records: (PermissionEvent & { seq: number; pageMs: number })[];
  dropped: number;
};

type PermissionRecorderWindow = Window & {
  ade328?: {
    mark: (kind: "start" | "end") => void;
    read: () => PermissionRecording;
  };
};

function installPermissionRecorder() {
  if (window !== window.top) return;
  const records: PermissionRecording["records"] = [];
  let sequence = 0;
  let dropped = 0;
  let finished = false;
  let seenMore = false;
  let seenFocus = false;
  const identities = new WeakMap<Element, number>();
  let nextIdentity = 0;
  let watchedToolbar: Element | null = null;
  const frameSelector = ".project-terminals .role-view";
  const headerSelector = ".project-terminals .role-tab-header";
  const watchedNodes = [
    ".project-terminals",
    ".role-view",
    ".role-view-terminal",
    ".terminal-screen",
    ".terminal-toolbar",
    ".terminal-attach",
    ".terminal-output-toggle",
    ".role-tab-header",
    ".role-tab-more",
    ".role-tab-menu",
    ".role-set-form",
  ].join(", ");

  function identity(node: Element | null) {
    if (!node) return null;
    const existing = identities.get(node);
    if (existing !== undefined) return existing;
    identities.set(node, ++nextIdentity);
    return nextIdentity;
  }

  function append(event: PermissionEvent) {
    if (records.length === 64) {
      records.shift();
      dropped++;
    }
    records.push({ ...event, seq: ++sequence, pageMs: performance.now() });
  }

  function status(value: string | null | undefined) {
    switch (value) {
      case "detached":
      case "attaching":
      case "attached":
      case "ended":
      case "error":
        return value;
      default:
        return null;
    }
  }

  const sizes = new ResizeObserver((entries) => {
    for (const entry of entries) {
      append({
        kind: "resize",
        toolbar: identity(entry.target),
        blockSize: entry.borderBoxSize?.[0]?.blockSize ?? null,
      });
    }
  });

  function sample(): PermissionState {
    const frame = document.querySelector(frameSelector);
    const header = document.querySelector(headerSelector);
    const screen = frame?.querySelector(".terminal-screen") ?? null;
    const toolbar = frame?.querySelector(".terminal-toolbar") ?? null;
    if (toolbar !== watchedToolbar) {
      sizes.disconnect();
      watchedToolbar = toolbar;
      if (toolbar) sizes.observe(toolbar, { box: "border-box" });
    }
    return {
      frame: identity(frame),
      screen: identity(screen),
      toolbar: identity(toolbar),
      attachment: status(screen?.getAttribute("data-attachment")),
      toolbarState: status(toolbar?.getAttribute("data-state")),
      terminalShown:
        frame?.querySelector(".role-view-terminal")?.hasAttribute("hidden") ===
        false,
      attachControl: Boolean(toolbar?.querySelector(".terminal-attach")),
      outputControl: Boolean(toolbar?.querySelector(".terminal-output-toggle")),
      menuExpanded:
        header
          ?.querySelector(".role-tab-more")
          ?.getAttribute("aria-expanded") === "true",
      formExpanded: Boolean(
        header?.querySelector(".role-tab-menu .role-set-form"),
      ),
    };
  }

  function recordMutations(batch: MutationRecord[], drained: boolean) {
    let count = 0;
    for (const mutation of batch) {
      if (mutation.type === "attributes") {
        if (
          mutation.target instanceof Element &&
          mutation.target.matches(watchedNodes)
        )
          count++;
      } else if (
        [...mutation.addedNodes, ...mutation.removedNodes].some(
          (node) =>
            node instanceof Element &&
            (node.matches(watchedNodes) || node.querySelector(watchedNodes)),
        )
      ) {
        count++;
      }
    }
    if (count > 0)
      append({ kind: "mutation", count, drained, state: sample() });
  }

  const mutations = new MutationObserver((batch) =>
    recordMutations(batch, false),
  );
  mutations.observe(document, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: [
      "data-attachment",
      "data-state",
      "aria-expanded",
      "hidden",
    ],
  });

  function mark(kind: PermissionFence) {
    if (finished) return;
    recordMutations(mutations.takeRecords(), true);
    append({ kind, state: sample() });
    if (kind === "end") {
      finished = true;
      mutations.disconnect();
      sizes.disconnect();
      document.removeEventListener("click", onClick, true);
      document.removeEventListener("focusin", onFocus, true);
    }
  }

  function onClick(event: Event) {
    if (
      !seenMore &&
      event.isTrusted &&
      event.target instanceof Element &&
      event.target.closest(`${headerSelector} .role-tab-more`)
    ) {
      seenMore = true;
      mark("more-click");
    }
  }

  function onFocus(event: Event) {
    if (
      seenMore &&
      !seenFocus &&
      event.isTrusted &&
      event.target instanceof Element &&
      event.target.matches(
        `${headerSelector} .role-set-form input[type=radio]:checked`,
      )
    ) {
      seenFocus = true;
      mark("radio-focus");
    }
  }

  document.addEventListener("click", onClick, { capture: true, passive: true });
  document.addEventListener("focusin", onFocus, {
    capture: true,
    passive: true,
  });
  (window as PermissionRecorderWindow).ade328 = {
    mark,
    read: () => ({ records, dropped }),
  };
}

function permissionStateAtRead(
  recording: PermissionRecording | undefined,
  start: PermissionFence,
  end: PermissionFence,
) {
  // A batch may collapse transitions. Even matching fence states are
  // inconclusive if any relevant mutation was observed between the fences.
  if (!recording || recording.dropped > 0) return "unknown";
  const first = recording.records.find((record) => record.kind === start);
  const last = recording.records.find((record) => record.kind === end);
  if (
    !first ||
    !last ||
    !("state" in first) ||
    !("state" in last) ||
    first.seq >= last.seq ||
    JSON.stringify(first.state) !== JSON.stringify(last.state) ||
    recording.records.some(
      (record) =>
        record.kind === "mutation" &&
        first.seq < record.seq &&
        record.seq < last.seq,
    )
  )
    return "unknown";
  return first.state;
}

type PermissionBoundsRead = {
  startedMs?: number;
  finishedMs?: number;
  box?: Awaited<ReturnType<Locator["boundingBox"]>>;
};

function permissionFontsReady(
  page: Page,
  width: number,
  boundary: "start" | "end",
) {
  if (width !== 390) return page.evaluate(() => document.fonts.ready);
  return page.evaluate(async (kind) => {
    await document.fonts.ready;
    (window as PermissionRecorderWindow).ade328?.mark(kind);
  }, boundary);
}

for (const language of ["ru", "en"] as const) {
  test(`role permissions stay in the menu in ${language}`, async ({
    page,
  }, info) => {
    const beforeRead: PermissionBoundsRead = {};
    const afterRead: PermissionBoundsRead = {};
    let failedIterationWidth: number | null = null;
    try {
      const ru = language === "ru";
      await page.addInitScript((locale) => {
        localStorage.setItem("ade.ui.language.v1", locale);
      }, language);
      await page.addInitScript(installPermissionRecorder);
      await open(
        page,
        390,
        `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
      );
      const header = page.locator(".project-terminals .role-tab-header");
      const menuName = ru ? "Ещё действия" : "More actions";
      const more = header.getByRole("button", { name: menuName });
      const menu = header.getByRole("group", { name: menuName });
      const change = menu.getByRole("button", {
        name: ru ? "Права в adehq" : "Permissions in adehq",
      });
      for (const width of [390, 1024, 1200, 1440]) {
        failedIterationWidth = width;
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await expectColumns(page);
        if (width > 390) {
          await expect(page.locator(".shell > .rail")).toBeVisible();
        }
        if (width === 390) {
          const terminal = page.locator(
            ".project-terminals .role-view-terminal:not([hidden])",
          );
          const toolbar = terminal.locator(
            '.terminal-toolbar[data-state="error"]',
          );
          await expect(
            terminal.locator('.terminal-screen[data-attachment="error"]'),
          ).toBeVisible();
          await expect(toolbar).toBeVisible();
          await expect(toolbar.locator(".terminal-attach")).toBeVisible();
          await expect(
            toolbar.locator(".terminal-output-toggle"),
          ).toBeVisible();
        }
        await permissionFontsReady(page, width, "start");
        const frame = page.locator(".role-view");
        if (width === 390) beforeRead.startedMs = performance.now();
        const before = await frame.boundingBox();
        if (width === 390) {
          beforeRead.finishedMs = performance.now();
          beforeRead.box = before;
        }
        await more.click();
        const icon = await change.locator("svg").boundingBox();
        const label = await change.locator(".role-action-label").boundingBox();
        if (!icon || !label)
          throw new Error("The permissions row is missing its icon or label");
        expect(label.x - (icon.x + icon.width)).toBeGreaterThan(0);
        expect(label.y + label.height / 2).toBeCloseTo(
          icon.y + icon.height / 2,
          0,
        );
        await change.click();
        await expect(menu.getByRole("radio", { checked: true })).toBeFocused();
        if (width === 390) afterRead.startedMs = performance.now();
        const after = await frame.boundingBox();
        if (width === 390) {
          afterRead.finishedMs = performance.now();
          afterRead.box = after;
        }
        expect(after).toEqual(before);
        await noSideScroll(page, width);
        await permissionFontsReady(page, width, "end");
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(`ade-289-${language}-${width}-permissions.png`),
          animations: "disabled",
        });
        await page.keyboard.press("Escape");
        await expect(change).toBeFocused();
        await page.keyboard.press("Escape");
        await expect(more).toBeFocused();
      }
    } catch (error) {
      try {
        const recording = await page
          .evaluate(() => {
            const recorder = (window as PermissionRecorderWindow).ade328;
            recorder?.mark("end");
            return recorder?.read();
          })
          .catch(() => undefined);
        // Browser fences bracket completed reads through the existing action
        // order. Browser callback times and runner times have separate origins.
        const evidence = {
          width: 390,
          failedIterationWidth,
          language,
          runnerMonotonicMs: { before: beforeRead, after: afterRead },
          pageMonotonic: recording ?? "unknown",
          stateAtRead: {
            before: !beforeRead.box
              ? "unknown"
              : permissionStateAtRead(recording, "start", "more-click"),
            after: !afterRead.box
              ? "unknown"
              : permissionStateAtRead(recording, "radio-focus", "end"),
            // Resize entries describe delivered observations. The bounds
            // calls do not sample toolbar size.
            toolbarBlockSize: "unknown",
          },
        };
        writeFileSync(
          info.outputPath(`ade-328-${language}-390-permissions.json`),
          JSON.stringify(evidence),
        );
      } catch {
        // The diagnostic must never replace the original failure.
      }
      throw error;
    }
  });
}

// ADE-193 fix round 2 (B3): the Settings section at the four screen widths,
// with the project list beside it from 1024 px.
for (const width of [390, 1024, 1200, 1440]) {
  // ADE-193: the terminal history length on the project's «Настройки».
  test(`the terminal history length in the project settings at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, `/?project=${teamId}&tab=settings`);
    await expectColumns(page);
    if (width > 390) {
      await expect(page.locator("#projects .project-list")).toBeVisible();
    }
    const section = page.getByRole("region", { name: "Терминалы" });
    const field = section.getByRole("spinbutton", {
      name: "Длина истории терминала, строк",
    });
    await expect(field).toHaveValue("1000");
    await expect(section).toContainText(
      /По умолчанию 1\s000, не больше 10\s000/,
    );
    await expect(section).toContainText(
      "Новое значение действует для терминалов, открытых после изменения.",
    );
    await noSideScroll(page, width);
    await section.scrollIntoViewIfNeeded();
    await page.evaluate(() => document.fonts.ready);
    await expectColumns(page);
    await shot(page, {
      path: info.outputPath(`settings-terminal-history-${String(width)}.png`),
      animations: "disabled",
    });

    // Past the bound the form does not send the value.
    const save = section.getByRole("button", { name: "Сохранить" });
    await field.fill("10001");
    await save.click();
    expect(
      await field.evaluate(
        (input) =>
          input instanceof HTMLInputElement && input.validity.rangeOverflow,
      ),
    ).toBe(true);
    await field.fill("2500");
    await save.click();
    await expect
      .poll(() => writes(page))
      .toEqual([
        {
          op: "settings.set",
          args: {
            id: "terminal_history_lines",
            project_id: teamId,
            value: 2500,
          },
        },
      ]);
    await expect(field).toHaveValue("2500");
  });
}

// ADE-193 fix round 3 (B4): the guard of the setting is `owner_only` and a
// paired phone's grants have no `settings.*` (core-ipc 24.1), so the phone
// reads the value without the field and «Сохранить».
test("a paired phone reads the terminal history without the field", async ({
  page,
}, info) => {
  await open(page, 390, `/?project=${teamId}&tab=settings`, { phone: true });
  const section = page.getByRole("region", { name: "Терминалы" });
  await expect(
    section.getByRole("status", { name: "Длина истории терминала, строк" }),
  ).toHaveText(/^1\s000$/);
  await expect(section).toContainText(
    "Изменить её можно только на компьютере с adehq.",
  );
  await expect(section.getByRole("spinbutton")).toHaveCount(0);
  await expect(section.getByRole("button")).toHaveCount(0);
  await noSideScroll(page, 390);
  await section.scrollIntoViewIfNeeded();
  await page.evaluate(() => document.fonts.ready);
  await shot(page, {
    path: info.outputPath("settings-terminal-history-phone-390.png"),
    animations: "disabled",
  });
  expect(await writes(page)).toEqual([]);
});

for (const language of ["ru", "en"] as const) {
  test(`the worktree sandbox mode appears on the approval in ${language}`, async ({
    page,
  }, info) => {
    const ru = language === "ru";
    const approval = eachReason().overage_account;
    approval.subject.terms.sandbox = "worktree";
    await page.addInitScript((locale) => {
      localStorage.setItem("ade.ui.language.v1", locale);
    }, language);
    await open(page, 390, `/?project=${teamId}`, { approvals: [approval] });
    const card = page.getByRole("region", {
      name: ru ? "Ждёт вас" : "Waiting for you",
    });
    await approvalRow(card, approval.id).click();
    const item = approvalItem(card, approval.id);
    const fact = item.locator(".approval-facts > div").filter({
      hasText: ru ? "Песочница рабочей копии" : "Worktree sandbox",
    });
    await expect(fact.locator("dd")).toHaveText(ru ? "Включено" : "On");
    for (const width of [390, 1024, 1200, 1440]) {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await expectColumns(page);
      if (width > 390) {
        await expect(page.locator(".shell > .rail")).toBeVisible();
      }
      await item.scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready);
      await noSideScroll(page, width);
      await expectColumns(page);
      await shot(page, {
        path: info.outputPath(`ade-324-approval-${language}-${width}.png`),
        animations: "disabled",
      });
    }
  });
}

// ADE-453: the core refuses a start whose terms changed after the request, so
// the row offers no approval of it, only the denial and what to do next.
const answers = {
  ru: {
    card: "Ждёт вас",
    approve: "Разрешить",
    deny: "Отклонить",
    allow: "Разрешить платную работу после лимита",
    next: "По этому запросу запуск уже не пройдёт. Отклоните его. Если запуск ещё нужен, попросите отправить новый запрос: в нём будут текущие условия.",
  },
  en: {
    card: "Waiting for you",
    approve: "Approve",
    deny: "Deny",
    allow: "Allow paid work after the limit",
    next: "A start on this request will no longer go through. Deny it. If the start is still needed, ask for a new request: it will show the current terms.",
  },
};

for (const language of ["ru", "en"] as const) {
  const words = answers[language];
  for (const width of widths) {
    const openRequest = async (page: Page, changed: boolean) => {
      const { overage_account: request } = eachReason();
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await open(page, width, `/?project=${teamId}`, {
        approvals: [request],
        ...(changed ? { overage: { [mainAccount]: "possible" } } : {}),
      });
      const card = page.getByRole("region", { name: words.card });
      await approvalRow(card, request.id).click();
      const item = approvalItem(card, request.id);
      const buttons = item.locator(".approval-actions").getByRole("button");
      return { request, item, buttons };
    };

    test(`a request whose terms changed can only be denied, ${language} at ${width}px`, async ({
      page,
    }, info) => {
      const { request, item, buttons } = await openRequest(page, true);
      await expect(item.locator(".approval-changed")).toContainText(words.next);
      await expect(buttons).toHaveText([words.deny]);
      await noSideScroll(page, width);
      await captureApproval(
        item,
        width,
        info.outputPath(`ade-453-3-changed-${language}-${width}.png`),
      );
      await buttons.click();
      await expect(item).toHaveCount(0);
      expect(await writes(page)).toEqual([
        {
          op: "control.approval.decide",
          args: { approval_id: request.id, decision: "deny" },
        },
      ]);
    });

    test(`a request with its terms keeps every answer, ${language} at ${width}px`, async ({
      page,
    }, info) => {
      const { item, buttons } = await openRequest(page, false);
      await expect(item.locator(".approval-changed")).toHaveCount(0);
      await expect(buttons).toHaveText([
        words.approve,
        words.deny,
        words.allow,
      ]);
      // A stretched button keeps its words in its middle.
      for (const off of await offCentre(buttons)) expect(off).toBeLessThan(2);
      await noSideScroll(page, width);
      await captureApproval(
        item,
        width,
        info.outputPath(`ade-453-3-unchanged-${language}-${width}.png`),
      );
      const actions = item.locator(".approval-actions");
      await actions.scrollIntoViewIfNeeded();
      await shot(actions, {
        path: info.outputPath(`ade-453-8-approval-${language}-${width}.png`),
        animations: "disabled",
      });
    });
  }
}

test(
  "ADE-938 paid work terms also appear on another subscription approval",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const approval = eachReason().standing_role;
    approval.subject.terms.overage = "possible";
    await open(page, 390, `/?project=${teamId}`, { approvals: [approval] });
    const card = waitingCard(page);
    await approvalRow(card, approval.id).click();
    const item = approvalItem(card, approval.id);
    const fact = item.locator("dt").filter({
      hasText: /^Платная работа после лимита$/,
    });
    await expect(
      fact,
      "subscription uses the same paid-work label",
    ).toBeVisible();
    await expect(fact.locator("..").locator("dd")).toContainText(
      "Возможна доплата после лимита",
    );
  },
);
