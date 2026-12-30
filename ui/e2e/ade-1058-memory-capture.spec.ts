import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Session_setting_definition } from "../src/ipc/wire.generated";
import {
  addControlCore,
  agentTerminal,
  controlRequests,
  roles,
  singleId,
  teamId,
  teamProject,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import {
  captureMemory,
  memoryCaptureLocales,
  memoryCaptureWidths,
  type MemoryCaptureLocale,
} from "./support/memory-capture";

type Memory = NonNullable<ControlSetup["memory"]>;
type Preview = Memory["before"];

const copy = { ru, en };
const more = { ru: "Ещё действия", en: "More actions" };
const empty: Preview = { files: [], required: [], configured: false };
const rules = {
  kind: "rules",
  path: "team/TEAM.md",
  state: "suggested",
} as const;
const suggested: Preview = {
  ...empty,
  files: [rules],
};
const connected: Preview = {
  ...empty,
  configured: true,
  files: [{ ...rules, state: "connected" }],
};

const settings = (
  JSON.parse(
    readFileSync(
      new URL(
        "../../crates/ade-core/src/settings/registry.json",
        import.meta.url,
      ),
      "utf8",
    ),
  ) as Session_setting_definition[]
).filter(({ id }) =>
  [
    "compaction_rule_paths",
    "compaction_decisions_path",
    "compaction_records_directory",
  ].includes(id),
);

async function open(
  page: Page,
  locale: MemoryCaptureLocale,
  width: number,
  url: string,
  memory: Memory,
  setup: Partial<ControlSetup> = {},
) {
  await page.setViewportSize({
    width,
    height: width === 390 ? 844 : width === 800 ? 600 : 900,
  });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    locale,
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...setup,
    memory,
  });
  await page.goto(url);
}

async function releaseConfirmation(page: Page) {
  const released = await page.evaluate(() =>
    (
      window as Window & { ADE_RELEASE_MEMORY?: () => boolean }
    ).ADE_RELEASE_MEMORY?.(),
  );
  expect(released).toBe(true);
}

for (const locale of memoryCaptureLocales) {
  const text = copy[locale].control;
  const memory = text.memoryDiscovery;
  const title = text.role.compactionSettings;

  for (const width of memoryCaptureWidths) {
    test(`@webkit ADE-1058 capture project settings ${locale} ${width}`, async ({
      page,
    }, info) => {
      const url = `/?project=${teamId}&tab=settings`;
      await open(page, locale, width, url, {
        before: suggested,
        after: connected,
        settings,
        holdFirstConfirm: true,
        rejectFirst: true,
        persistConfirmation: true,
      });
      const panel = page.locator(".compaction-project");
      const sectionTitle = panel.getByText(title, { exact: true });
      const view = panel.locator(".memory-discovery");
      const confirm = view.getByRole("button", { name: memory.confirm });
      await sectionTitle.click();
      await expect(
        view.getByRole("checkbox", { name: /TEAM\.md/ }),
      ).toBeChecked();
      await expect(confirm).toBeEnabled();
      await captureMemory(
        page,
        info,
        "project-memory-suggested",
        locale,
        panel,
        confirm,
      );

      const advanced = panel.getByText(memory.advanced, { exact: true });
      await advanced.click();
      const fields = panel.locator("[data-memory-advanced] fieldset");
      await expect(fields.getByRole("textbox")).toHaveCount(3);
      await captureMemory(
        page,
        info,
        "project-memory-advanced",
        locale,
        panel,
        fields,
      );
      await advanced.click();

      await confirm.click();
      const pending = view
        .getByRole("status")
        .getByText(memory.saving, { exact: true });
      await expect(pending).toBeVisible();
      await expect(confirm).toBeDisabled();
      await captureMemory(
        page,
        info,
        "project-memory-confirm-pending",
        locale,
        panel,
        pending,
      );
      await releaseConfirmation(page);
      const failure = view.getByRole("alert");
      await expect(failure).toHaveText(memory.saveFailed);
      const retry = view.getByRole("button", {
        name: text.consents.retry,
        exact: true,
      });
      await expect(retry).toBeVisible();
      await captureMemory(
        page,
        info,
        "project-memory-confirm-failed",
        locale,
        panel,
        retry,
      );

      await retry.click();
      await confirm.click();
      await expect(
        view.getByText(memory.states.connected, { exact: false }),
      ).toBeVisible();
      await page.reload();
      await sectionTitle.click();
      const connectedLine = view
        .locator("p")
        .filter({ hasText: memory.states.connected });
      await expect(connectedLine).toContainText(rules.path);
      await expect(confirm).toHaveCount(0);
      await captureMemory(
        page,
        info,
        "project-memory-connected-reload",
        locale,
        panel,
        connectedLine,
      );

      for (const state of ["empty", "sensitive", "unavailable"] as const) {
        const sample = await page.context().newPage();
        try {
          // Each sample starts with a fresh preview and the same supported Settings route.
          const preview: Preview =
            state === "empty"
              ? empty
              : {
                  ...connected,
                  files: [
                    { ...rules, state },
                    ...(state === "sensitive"
                      ? [
                          {
                            kind: "decisions" as const,
                            path: "team/decisions.md",
                            state: "too_large" as const,
                          },
                        ]
                      : []),
                  ],
                };
          await open(sample, locale, width, url, {
            before: preview,
            after: preview,
            settings,
          });
          const section = sample.locator(".compaction-project");
          await section.getByText(title, { exact: true }).click();
          const result = section.locator(".memory-discovery p").filter({
            hasText: state === "empty" ? memory.empty : memory.states[state],
          });
          await expect(result).toBeVisible();
          if (state === "sensitive") {
            const oversized = section
              .locator(".memory-discovery p")
              .filter({ hasText: memory.states.too_large });
            await expect(oversized).toBeVisible();
            await expect(oversized).toContainText("team/decisions.md");
          }
          if (state !== "empty") await expect(result).toContainText(rules.path);
          await expect(
            section.getByRole("checkbox", { name: /TEAM\.md/ }),
          ).toHaveCount(0);
          await captureMemory(
            sample,
            info,
            "project-memory-" + state,
            locale,
            section,
            result,
          );
        } finally {
          await sample.close();
        }
      }
    });

    test(`@webkit ADE-1058 capture role menu ${locale} ${width}`, async ({
      page,
    }, info) => {
      const codexTerminal = terminals.find(({ id }) => id === agentTerminal)!;
      const codexAgent = codexTerminal.agent!;
      const correctionPath = "notes/corrections.md";
      const restartPath = "notes/restart.md";
      const rolePreview: Preview = {
        ...empty,
        required: ["corrections", "restart"],
      };
      await open(
        page,
        locale,
        width,
        `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
        {
          before: rolePreview,
          after: {
            ...empty,
            configured: true,
            files: [
              { kind: "corrections", path: correctionPath, state: "connected" },
              { kind: "restart", path: restartPath, state: "connected" },
            ],
          },
          afterRoleSave: true,
        },
        {
          roles: roles.map((role) => {
            if (role.id === workerRole && role.control) {
              return {
                ...role,
                client: "claude_code",
                control: {
                  ...role.control,
                  set: "lead",
                  idle_compaction: false,
                },
              };
            }
            return role.id === codexAgent.role_id
              ? { ...role, client: "codex", model: null }
              : role;
          }),
          terminals: terminals.map((terminal) =>
            terminal.id === agentTerminal
              ? {
                  ...terminal,
                  accounts: [],
                  agent: {
                    ...codexAgent,
                    client: "codex",
                    model: null,
                    session: { ...codexAgent.session, client: "codex" },
                  },
                }
              : terminal,
          ),
        },
      );
      const header = page.locator(".project-terminals .role-tab-header");
      const menuButton = header.getByRole("button", {
        name: more[locale],
        exact: true,
      });
      const action = header.getByRole("button", { name: title, exact: true });
      const panel = header.getByRole("dialog", { name: title });
      const toggle = panel.getByRole("checkbox", {
        name: text.role.rereadAfterCompaction,
      });
      const feedback = panel.getByRole("textbox", {
        name: text.role.correctionsPath,
      });
      const restart = panel.getByRole("textbox", {
        name: text.role.restartPath,
      });
      const advanced = panel.getByText(memory.advanced, { exact: true });
      await menuButton.press("Enter");
      await action.press("Enter");
      await expect(
        panel.getByText(memory.empty, { exact: true }),
      ).toBeVisible();
      await expect(toggle).toBeFocused();
      await expect(toggle).not.toBeChecked();
      expect(
        await toggle.evaluate(
          (element) => element.closest("[data-memory-advanced]") === null,
        ),
      ).toBe(true);
      await expect(feedback).toHaveCount(0);
      await captureMemory(
        page,
        info,
        "role-memory-switch",
        locale,
        panel,
        toggle,
      );

      await toggle.check();
      await expect(restart).toBeVisible();
      await expect(feedback).toBeVisible();
      const save = panel.getByRole("button", {
        name: text.role.save,
        exact: true,
      });
      await save.click();
      await expect(restart).toBeFocused();
      const reason = panel.getByRole("alert");
      await expect(reason).toHaveText(text.role.bothMemoryFiles);
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "role.set_control",
        ),
      ).toEqual([]);
      await captureMemory(
        page,
        info,
        "role-memory-refused",
        locale,
        panel,
        reason,
      );
      await feedback.fill(correctionPath);
      await restart.fill(restartPath);
      await captureMemory(
        page,
        info,
        "role-memory-manual-advanced",
        locale,
        panel,
        save,
      );
      await save.click();
      await expect(panel).toBeHidden();
      const saved = page
        .locator(".notice-region")
        .getByText(text.role.rereadSaved, { exact: true });
      await expect(saved).toBeVisible();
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
            corrections_path: correctionPath,
            restart_path: restartPath,
          },
        },
      ]);
      await captureMemory(
        page,
        info,
        "role-memory-manual-saved",
        locale,
        saved,
        saved,
      );
      if (!(await action.isVisible())) await menuButton.click();
      await action.click();
      await expect(toggle).toBeChecked();
      await advanced.click();
      await expect(feedback).toHaveValue(correctionPath);
      await expect(restart).toHaveValue(restartPath);
      await captureMemory(
        page,
        info,
        "role-memory-manual-reopened",
        locale,
        panel,
        feedback,
      );
      await feedback.press("Escape");
      await expect(panel).toBeHidden();
      await expect(menuButton).toBeFocused();

      await page.goto(`/?project=${singleId}`);
      const codex = page.locator(".project-panel-overview .role-tab-header");
      await expect(codex.locator(".role-control")).toHaveAttribute(
        "data-set",
        "agent",
      );
      await codex
        .getByRole("button", { name: more[locale], exact: true })
        .click();
      const menu = codex.getByRole("group", { name: more[locale] });
      const recovery = menu.getByRole("button", {
        name: text.recovery.menu,
        exact: true,
      });
      await expect(recovery).toBeVisible();
      await expect(
        menu.getByRole("button", { name: title, exact: true }),
      ).toHaveCount(0);
      await captureMemory(
        page,
        info,
        "role-memory-codex-menu",
        locale,
        menu,
        recovery,
      );
    });

    test(`@webkit ADE-1058 capture Add existing ${locale} ${width}`, async ({
      page,
    }, info) => {
      const addText = copy[locale].core.newProject;
      const registration = async (target: Page, hasFiles: boolean) => {
        const key = hasFiles ? "team-with-memory" : "empty-checkout";
        const path = "/projects/" + key;
        const registered = {
          ...teamProject,
          id: hasFiles
            ? "01a254bc-f780-7001-8001-5eed00000019"
            : "01a254bc-f780-7001-8001-5eed00000020",
          key,
          name: hasFiles ? "Memory example" : "Empty checkout",
          path,
          canonical_path: path,
          common_dir: path + "/.git",
        };
        await open(target, locale, width, "/", {
          before: hasFiles ? suggested : empty,
          after: hasFiles ? connected : empty,
          registered,
          publishRegistration: true,
          ...(hasFiles && { rejectFirst: true, holdFirstConfirm: true }),
        });
        await target.locator("[data-new-project]").click();
        const add = target.getByRole("dialog", { name: addText.title });
        await add.getByRole("textbox", { name: addText.path }).fill(path);
        await add
          .getByRole("button", { name: addText.submit, exact: true })
          .click();
        await expect(add).toBeHidden();
        await expect
          .poll(
            async () =>
              (await controlRequests(target)).filter(
                ({ op, args }) =>
                  op === "project.memory_preview" &&
                  args.project_id === registered.id,
              ).length,
          )
          .toBe(1);
        const row = target.locator(`[data-project-id="${registered.id}"]`);
        await expect(row).toBeVisible();
        return { row, projectId: registered.id };
      };

      await registration(page, true);
      const offer = page.getByRole("dialog", { name: title });
      const confirm = offer.getByRole("button", { name: memory.confirm });
      const checkbox = offer.getByRole("checkbox", { name: /TEAM\.md/ });
      const continueToProject = offer.getByRole("button", {
        name: memory.continue,
        exact: true,
      });
      await expect(checkbox).toBeChecked();
      await expect(continueToProject).toBeFocused();
      const label = await checkbox.evaluate((element) => {
        const rect = (element as HTMLInputElement).labels
          ?.item(0)
          ?.getBoundingClientRect();
        return rect && { width: rect.width, height: rect.height };
      });
      console.log(
        `ADE-1058 offer checkbox label ${locale} ${width}: ${JSON.stringify(label)} CSS px`,
      );
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "project.memory_confirm",
        ),
      ).toHaveLength(0);
      await expect(
        offer.getByText(text.projectCompaction.afterSummary, { exact: true }),
      ).toBeVisible();
      expect(label!.height).toBeGreaterThanOrEqual(44);
      await captureMemory(page, info, "added-memory-offer", locale, offer);
      await confirm.click();
      const pending = offer
        .getByRole("status")
        .getByText(memory.saving, { exact: true });
      await expect(pending).toBeVisible();
      await expect(confirm).toBeDisabled();
      await captureMemory(
        page,
        info,
        "added-memory-confirm-pending",
        locale,
        offer,
        pending,
      );
      await releaseConfirmation(page);
      await expect(offer.getByRole("alert")).toHaveText(memory.saveFailed);
      const retry = offer.getByRole("button", {
        name: text.consents.retry,
        exact: true,
      });
      await captureMemory(
        page,
        info,
        "added-memory-confirm-failed",
        locale,
        offer,
        retry,
      );
      await retry.click();
      await confirm.click();
      const saved = offer
        .locator(".memory-discovery p")
        .filter({ hasText: memory.states.connected });
      await expect(saved).toContainText(rules.path);
      await captureMemory(
        page,
        info,
        "added-memory-connected",
        locale,
        offer,
        saved,
      );
      await continueToProject.press("Enter");
      await expect(offer).toHaveCount(0);

      const sample = await page.context().newPage();
      try {
        const { row, projectId } = await registration(sample, false);
        await expect(sample.getByRole("dialog", { name: title })).toHaveCount(
          0,
        );
        expect(
          (await controlRequests(sample)).filter(
            ({ op }) => op === "project.memory_confirm",
          ),
        ).toHaveLength(0);
        await row.click();
        const project = sample.locator(`[data-project-page="${projectId}"]`);
        await expect(sample.getByRole("dialog", { name: title })).toHaveCount(
          0,
        );
        await captureMemory(
          sample,
          info,
          "added-memory-empty-project",
          locale,
          project,
          project.locator("#project-title"),
        );
      } finally {
        await sample.close();
      }
    });
  }
}
