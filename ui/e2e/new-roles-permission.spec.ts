// ADE-419 (control.md 4.1 and section 10): the app-wide permission of new roles,
// the separate action that puts it on the roles that exist, and the chip and the
// start forms, which compare with it.
import { writeFileSync } from "node:fs";
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_AccountClient,
  Common_AdapterRole,
  Common_RolePermission,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  controlRequests,
  publishTerminal,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";

const labels = {
  ru: {
    locale: "ru-RU",
    row: "Права новых ролей",
    client: "Как у клиента",
    full: "Полный доступ",
    apply: "Применить к существующим ролям",
    toFull: "Права изменятся на «Полный доступ» у 2 ролей.",
    toClient: "Права изменятся на «Как у клиента» у 2 ролей.",
    next: "Вступит в силу при следующем запуске каждой роли.",
    means:
      "Клиент будет выполнять команды и менять файлы без вопросов. Без песочницы рабочей копии ему доступны все файлы, доступные вам на этом компьютере.",
    confirm: "Применить",
    notNow: "Не сейчас",
    done: "Права изменены у 2 ролей. Роли на OpenCode остались как были: 1.",
    none: "Ролей, которым нужно изменить права, нет.",
    stale: "Состояние изменилось",
    chip: "Права как у клиента",
    permission: "Права",
    agents: "Агенты",
    add: "Добавить роль",
    name: "Название роли",
    role: "Ревьюер",
    start: "Запустить",
    openStart: "Запустить агента",
    clientField: "Клиент",
  },
  en: {
    locale: "en-US",
    row: "Permissions of new roles",
    client: "As the client",
    full: "Full access",
    apply: "Apply to existing roles",
    toFull: "Permissions will change to “Full access” for 2 roles.",
    toClient: "Permissions will change to “As the client” for 2 roles.",
    next: "Takes effect from each role's next start.",
    means:
      "The client will run commands and edit files without asking. With the worktree sandbox off, that reaches everything this user can reach.",
    confirm: "Apply",
    notNow: "Not now",
    done: "Permissions changed for 2 roles. Roles on OpenCode left as they were: 1.",
    none: "There are no roles to change.",
    stale: "The state changed",
    chip: "Permissions as the client",
    permission: "Permissions",
    agents: "Agents",
    add: "Add role",
    name: "Role name",
    role: "Reviewer",
    start: "Start",
    openStart: "Start the agent",
    clientField: "Client",
  },
} as const;

const profile = (permission: Common_RolePermission) =>
  permission === "full"
    ? { profile: { answer_language: null, permission } }
    : {};

/** Two roles with `permission`, and one on OpenCode that carries full access. */
const three = (permission: Common_RolePermission): Common_AdapterRole[] =>
  roles.map((item) =>
    item.project_id === teamId
      ? { ...item, ...profile(permission) }
      : { ...item, client: "open_code2", ...profile("full") },
  );

/** The worker's running tab, launched with `permission`, and its role. */
function worker(
  client: Common_AccountClient,
  permission: Common_RolePermission,
): { roles: Common_AdapterRole[]; terminals: Common_Terminal[] } {
  const source = terminals.find((item) => item.id === workerTerminal);
  if (!source?.agent) throw new Error("Missing the worker's tab");
  return {
    terminals: [
      {
        ...source,
        agent: { ...source.agent, client, ...profile(permission) },
      },
    ],
    roles: roles
      .filter((item) => item.project_id === teamId)
      .map((item) =>
        item.id === workerRole
          ? { ...item, client, ...profile(permission) }
          : item,
      ),
  };
}

async function open(page: Page, path: string, setup: Partial<ControlSetup>) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto(path);
}

async function sent(page: Page, op: string) {
  return (await controlRequests(page))
    .filter((item) => item.op === op)
    .map((item) => item.args);
}

async function choose(field: Locator, name: string) {
  await field.getByRole("combobox").click();
  await field.getByRole("option", { name, exact: true }).click();
}

const general = "/?section=settings&settings=general";
const workerTab = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
const set = (value: Common_RolePermission) => ({
  id: "new_roles_permission",
  value,
});

interface Seen {
  at: number;
  what: string;
  [key: string]: unknown;
}

/** Notes what the page itself sees around the press; it changes nothing. */
function record() {
  const log: Seen[] = [];
  Object.assign(window, { pressLog: log });
  const name = (node: unknown) => {
    if (!(node instanceof Element)) return String(node);
    const own = node.closest("button, form, [role=option]") ?? node;
    return `${node.tagName}.${node.getAttribute("class") ?? ""} in ${own.tagName}.${own.getAttribute("class") ?? ""} "${(own.textContent ?? "").slice(0, 30)}"`;
  };
  let held: Element | null = null;
  const button = () =>
    document.querySelector<HTMLButtonElement>(
      ".core-role-form .role-form-actions > button[type=submit]",
    );
  const state = () => {
    const node = button();
    const box = node?.getBoundingClientRect();
    return {
      box: box && [box.x, box.y, box.width, box.height].map(Math.round),
      disabled: node?.disabled,
      scroll: [window.scrollY, document.scrollingElement?.scrollHeight],
      warning: Boolean(
        document.querySelector(".core-role-form .role-permission-warning"),
      ),
    };
  };
  const note = (what: string, more: Record<string, unknown> = {}) =>
    log.push({ at: Math.round(performance.now() * 10) / 10, what, ...more });
  for (const type of [
    "pointerdown",
    "mousedown",
    "pointerup",
    "mouseup",
    "pointercancel",
    "click",
    "submit",
    "focusin",
    "focusout",
    "scroll",
  ])
    window.addEventListener(
      type,
      (event) => {
        const mouse = event instanceof MouseEvent ? event : undefined;
        if (type === "mousedown") held = button();
        note(type, {
          target: name(event.target),
          at_point: mouse && [mouse.clientX, mouse.clientY],
          under:
            mouse &&
            name(document.elementFromPoint(mouse.clientX, mouse.clientY)),
          focus: name(document.activeElement),
          same_button: held === button(),
          ...state(),
        });
      },
      true,
    );
  const parts = () => {
    const form = document.querySelector(".core-role-form");
    if (!form) return [];
    const row = form.querySelector(".worktree-sandbox-row");
    return [
      form,
      ...form.querySelectorAll(".role-form-live > *"),
      ...form.querySelectorAll(".single-agent-fields > *"),
      ...(row?.children ?? []),
    ].map((node) => {
      const box = node.getBoundingClientRect();
      return `${node.className || node.tagName} ${[box.x, box.y, box.width, box.height].map(Math.round).join(",")}${node === row ? ` cols ${getComputedStyle(node).gridTemplateColumns} rows ${getComputedStyle(node).gridTemplateRows}` : ""}`;
    });
  };
  let last = "";
  const watch = () => {
    const now = { ...state(), parts: parts() };
    const key = JSON.stringify(now);
    if (key !== last) note("frame", now);
    last = key;
    requestAnimationFrame(watch);
  };
  requestAnimationFrame(watch);
  document.addEventListener("DOMContentLoaded", () =>
    new MutationObserver((changes) => {
      for (const change of changes) {
        const node = change.target;
        if (!(node instanceof Element) || !node.closest(".core-role-form"))
          continue;
        if (change.type === "attributes")
          note("disabled", {
            of: name(node),
            now: node.hasAttribute("disabled"),
          });
        else
          note("nodes", {
            in: name(node),
            added: [...change.addedNodes].map(name),
            removed: [...change.removedNodes].map(name),
          });
      }
    }).observe(document.body, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["disabled"],
    }),
  );
}

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  const parts = (page: Page) => {
    const row = page.locator(".new-roles-setting");
    return {
      row,
      value: row.getByRole("combobox", { name: text.row }),
      button: row.getByRole("button", { name: text.apply, exact: true }),
      status: row.getByRole("status"),
      consequence: row.locator(".new-roles-consequence"),
      dialog: page.getByRole("dialog", { name: text.apply }),
    };
  };

  for (const width of [390, 1024, 1200, 1440]) {
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-419-${name}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
      });
    };

    test.describe(`new roles, ${language} at ${String(width)}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 950 },
      });

      test("full access for new roles is offered to the roles that exist", async ({
        page,
      }, info) => {
        await open(page, general, {
          newRolesPermission: "default",
          roles: three("default"),
        });
        const { row, value, button, status, consequence, dialog } = parts(page);
        await expect(value).toHaveText(text.client);
        await expect(consequence).toHaveCount(0);
        await row.scrollIntoViewIfNeeded();
        await expect(row).toBeInViewport({ ratio: 1 });
        await frame(page, info, "row");

        await choose(row, text.full);
        await expect(dialog).toBeVisible();
        await expect(dialog).toContainText(text.toFull);
        for (const line of [text.means, text.next])
          await expect(dialog.getByText(line, { exact: true })).toBeVisible();
        await expect(
          dialog.getByRole("button", { name: text.notNow, exact: true }),
        ).toBeFocused();
        await frame(page, info, "dialog");
        expect(await sent(page, "settings.set")).toEqual([set("full")]);
        expect(await sent(page, "role.apply_permission_default")).toEqual([]);

        await dialog
          .getByRole("button", { name: text.confirm, exact: true })
          .click();
        await expect(dialog).toBeHidden();
        await expect(status).toHaveText(text.done);
        await expect(value).toHaveText(text.full);
        await expect(consequence).toHaveText(text.means);
        await expect(value).toHaveAccessibleDescription(text.means);
        await expect(button).toBeFocused();
        await row.scrollIntoViewIfNeeded();
        await frame(page, info, "applied");
        expect(await sent(page, "role.apply_permission_default")).toEqual([
          { permission: "full" },
        ]);

        // Now every role that can has it, and there is nothing to ask.
        await button.click();
        await expect(status).toHaveText(text.none);
        await expect(dialog).toBeHidden();
      });

      test("a role that differs from the setting is marked", async ({
        page,
      }, info) => {
        await open(page, workerTab, {
          newRolesPermission: "full",
          ...worker("codex", "default"),
        });
        const header = page.locator(".project-terminals .role-tab-header");
        const mark = header.locator(".worktree-sandbox-mark");
        await expect(mark).toHaveText(text.chip);
        await expect(mark).toBeInViewport({ ratio: 1 });
        await frame(page, info, "chip");
      });

      test("a new role's form opens on the setting", async ({ page }, info) => {
        await open(page, `/?project=${teamId}&tab=agents`, {
          newRolesPermission: "full",
          launches: ["started"],
        });
        const panel = page.getByRole("tabpanel", { name: text.agents });
        await panel
          .getByRole("button", { name: text.add, exact: true })
          .click();
        const form = panel.getByRole("form", { name: text.add });
        await form.getByRole("textbox", { name: text.name }).fill(text.role);
        const field = form.locator(".role-permission-field");
        await expect(field.getByRole("combobox")).toHaveText(text.full);
        await expect(form.locator(".role-permission-warning")).toBeVisible();
        await field.scrollIntoViewIfNeeded();
        await frame(page, info, "form");
        await form
          .getByRole("button", { name: text.start, exact: true })
          .click();
        await expect(form).toBeHidden();
        // The core copies the value itself: the form sends only what was changed.
        const [start, ...others] = await sent(page, "agent.start");
        expect(others).toEqual([]);
        expect(start).not.toHaveProperty("profile");
      });
    });
  }

  test.describe(`new roles on a desktop, ${language}`, () => {
    test.use({ locale: text.locale, viewport: { width: 1440, height: 950 } });

    test("declined, no role changes and the action stays", async ({ page }) => {
      await open(page, general, {
        newRolesPermission: "default",
        roles: three("default"),
      });
      const { row, value, button, dialog } = parts(page);
      await choose(row, text.full);
      await dialog
        .getByRole("button", { name: text.notNow, exact: true })
        .click();
      await expect(dialog).toBeHidden();
      await expect(value).toHaveText(text.full);
      // Escape declines as well.
      await button.click();
      await expect(dialog).toContainText(text.toFull);
      await page.keyboard.press("Escape");
      await expect(dialog).toBeHidden();
      expect(await sent(page, "role.apply_permission_default")).toEqual([]);
      await expect(button).toBeEnabled();
    });

    test("turned off it offers nothing, and the action lowers the roles", async ({
      page,
    }) => {
      await open(page, general, {
        newRolesPermission: "full",
        roles: three("full"),
      });
      const { row, value, button, status, consequence, dialog } = parts(page);
      await expect(consequence).toHaveText(text.means);
      await choose(row, text.client);
      await expect(value).toHaveText(text.client);
      await expect(consequence).toHaveCount(0);
      await expect(value).not.toHaveAttribute("aria-disabled", "true");
      await expect(dialog).toBeHidden();
      await button.click();
      await expect(dialog).toContainText(text.toClient);
      await expect(dialog).not.toContainText(text.means);
      await dialog
        .getByRole("button", { name: text.confirm, exact: true })
        .click();
      await expect(status).toHaveText(text.done);
      expect(await sent(page, "role.apply_permission_default")).toEqual([
        { permission: "default" },
      ]);
    });

    test("a setting changed elsewhere changes no role", async ({ page }) => {
      await open(page, general, {
        newRolesPermission: "full",
        roles: three("default"),
        settingChanges: true,
      });
      const { row, value, button, dialog } = parts(page);
      await button.click();
      await dialog
        .getByRole("button", { name: text.confirm, exact: true })
        .click();
      await expect(row.getByRole("alert")).toContainText(text.stale);
      await expect(value).toHaveText(text.client);
      await button.click();
      await expect(row.getByRole("status")).toHaveText(text.none);
    });

    test("an older core has no such row", async ({ page }) => {
      await open(page, general, { skipFolderTrust: true });
      await expect(page.locator(".language-setting")).toBeVisible();
      await expect(page.locator(".settings-switch").first()).toBeVisible();
      await expect(parts(page).row).toHaveCount(0);
    });

    test("equal roles and roles on OpenCode have no mark", async ({ page }) => {
      const { terminals: tabs, roles: listed } = worker("codex", "full");
      await open(page, workerTab, {
        newRolesPermission: "full",
        terminals: tabs,
        roles: listed,
      });
      const header = page.locator(".project-terminals .role-tab-header");
      const mark = header.locator(".worktree-sandbox-mark");
      await expect(header).toBeVisible();
      await expect(mark).toHaveCount(0);
      // The same tab, launched without it, has the mark; on OpenCode it has none.
      const plain = worker("codex", "default").terminals[0]!;
      await publishTerminal(page, plain);
      await expect(mark).toHaveText(text.chip);
      await publishTerminal(
        page,
        worker("open_code2", "default").terminals[0]!,
      );
      await expect(mark).toHaveCount(0);
    });

    // The form does not offer OpenCode; its value is in role-permission.test.ts.
    test("the form keeps the setting for another client and sends another choice", async ({
      page,
    }, info) => {
      await page.addInitScript(record);
      await open(page, `/?project=${teamId}&tab=agents`, {
        newRolesPermission: "full",
        launches: ["started"],
      });
      const panel = page.getByRole("tabpanel", { name: text.agents });
      await panel.getByRole("button", { name: text.add, exact: true }).click();
      const form = panel.getByRole("form", { name: text.add });
      await form.getByRole("textbox", { name: text.name }).fill(text.role);
      const field = form.locator(".role-permission-field");
      const client = form.getByRole("combobox", {
        name: text.clientField,
        exact: true,
      });
      await expect(field.getByRole("combobox")).toHaveText(text.full);
      await client.click();
      await form.getByRole("option", { name: "Codex", exact: true }).click();
      await expect(client).toHaveText("Codex");
      await expect(field.getByRole("combobox")).toHaveText(text.full);
      await choose(field, text.client);
      await form.getByRole("button", { name: text.start, exact: true }).click();
      let failed = true;
      try {
        await expect(form).toBeHidden();
        failed = false;
      } finally {
        const seen = await page.evaluate(() => ({
          focus: document.activeElement?.outerHTML.slice(0, 200),
          log: (window as unknown as { pressLog: unknown[] }).pressLog,
        }));
        const all = {
          run: `${language}-${String(info.repeatEachIndex)}`,
          failed,
          sent: (await controlRequests(page)).map((item) => item.op),
          ...seen,
        };
        writeFileSync(info.outputPath("press.json"), JSON.stringify(all));
        if (failed) console.log(`PRESS ${JSON.stringify(all)}`);
      }
      expect(await sent(page, "agent.start")).toEqual([
        expect.objectContaining({
          client: "codex",
          profile: { permission: "default" },
        }),
      ]);
    });

    test("the single agent's form opens on the setting too", async ({
      page,
    }) => {
      await open(page, `/?project=${singleId}`, {
        newRolesPermission: "full",
        ...worker("claude_code", "default"),
      });
      await page
        .getByRole("button", { name: text.openStart, exact: true })
        .click();
      const field = page
        .locator(".single-agent-start:visible")
        .locator(".role-permission-field");
      await expect(field.getByRole("combobox")).toHaveText(text.full);
    });
  });

  test.describe(`new roles on the paired phone, ${language}`, () => {
    test.use({ locale: text.locale, viewport: { width: 390, height: 844 } });

    test("the phone changes the setting and applies it", async ({
      page,
    }, info) => {
      await open(page, general, {
        phone: true,
        newRolesPermission: "default",
        roles: three("default"),
      });
      const { row, value, status, dialog } = parts(page);
      await expect(value).toBeEnabled();
      await choose(row, text.full);
      await expect(dialog).toContainText(text.toFull);
      await shot(page, {
        path: info.outputPath(`ade-419-phone-dialog-${language}-390.png`),
        animations: "disabled",
      });
      await dialog
        .getByRole("button", { name: text.confirm, exact: true })
        .click();
      await expect(status).toHaveText(text.done);
      expect(await sent(page, "settings.set")).toEqual([set("full")]);
      expect(await sent(page, "role.apply_permission_default")).toEqual([
        { permission: "full" },
      ]);
    });
  });
}
