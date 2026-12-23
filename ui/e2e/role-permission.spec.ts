// ADE-418 (control.md 4.1 and section 10): the owner lets a role's client work
// without asking, in both start forms, in the role's menu and when the agent is
// replaced. OpenCode does not take it yet, so its row only clears a saved one.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_AccountClient,
  Common_AdapterHandover,
  Common_AdapterRole,
  Common_RoleProfile,
  Common_RoleProfileInput,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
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
    label: "Права",
    language: "Язык ответов",
    client: "Как у клиента",
    full: "Полный доступ",
    russian: "Русский",
    note: "Клиент будет выполнять команды и менять файлы без вопросов. Без песочницы рабочей копии ему доступны все файлы, доступные вам на этом компьютере.",
    codex:
      "Полный доступ в Codex отключает и его собственную песочницу: команды выполняются без ограничений и без запросов.",
    next: "Применится при следующем запуске",
    qwen: "Qwen Code будет спрашивать разрешение, пока не доверяет этой папке.",
    clientField: "Клиент",
    unavailable: "Для OpenCode пока недоступно",
    openCode:
      "В OpenCode полный доступ пока не применяется. OpenCode работает со своими настройками.",
    both: "В OpenCode язык ответов и полный доступ пока не применяются. OpenCode работает со своими настройками.",
    agents: "Агенты",
    add: "Добавить роль",
    name: "Название роли",
    role: "Ревьюер",
    start: "Запустить",
    openStart: "Запустить агента",
    startClaude: "Запустить Claude Code",
    more: "Ещё действия",
    replace: "Заменить агента…",
    replaceForm: "Заменить агента",
    submit: "Заменить",
    review: "Проверить и запустить",
    files: (client: string) => `Файлы для ${client}`,
  },
  en: {
    locale: "en-US",
    label: "Permissions",
    language: "Answer language",
    client: "As the client",
    full: "Full access",
    russian: "Russian",
    note: "The client will run commands and edit files without asking. With the worktree sandbox off, that reaches everything this user can reach.",
    codex:
      "Full access also removes Codex's own sandbox: commands run with no sandbox and no approvals.",
    next: "Applies on next start",
    qwen: "Qwen Code will ask for permission until it trusts this folder.",
    clientField: "Client",
    unavailable: "Not available for OpenCode yet",
    openCode:
      "Full access is not applied in OpenCode yet. OpenCode runs with its own settings.",
    both: "Answer language and full access are not applied in OpenCode yet. OpenCode runs with its own settings.",
    agents: "Agents",
    add: "Add role",
    name: "Role name",
    role: "Reviewer",
    start: "Start",
    openStart: "Start the agent",
    startClaude: "Start Claude Code",
    more: "More actions",
    replace: "Replace agent…",
    replaceForm: "Replace agent",
    submit: "Replace",
    review: "Check and start",
    files: (client: string) => `Files for ${client}`,
  },
} as const;

const full: Common_RoleProfile = { answer_language: null, permission: "full" };
const both: Common_RoleProfile = { answer_language: "ru", permission: "full" };

/** The worker's stopped tab on `client`, with the profile saved and asked. */
function worker(
  client: Common_AccountClient,
  saved: Common_RoleProfile | null,
  handover?: Common_AdapterHandover,
): Pick<ControlSetup, "roles" | "terminals"> {
  const source = terminals.find((item) => item.id === workerTerminal);
  if (!source?.agent) throw new Error("Missing the worker's tab");
  const profile = saved ? { profile: saved } : {};
  const tab: Common_Terminal = {
    ...source,
    state: "exited",
    exit: {
      status: { kind: "unix_code", code: 0 },
      reason: "closed",
      forced: false,
      at: ago(1),
    },
    agent: {
      ...source.agent,
      client,
      state: "ended",
      session: {
        ...source.agent.session,
        client,
        verification: "verified",
        resumable: true,
      },
      notes: [],
      ...(client === "open_code2" ? {} : profile),
    },
  };
  return {
    terminals: [tab],
    roles: roles
      .filter((item) => item.project_id === teamId)
      .map((item): Common_AdapterRole =>
        item.id === workerRole
          ? {
              ...item,
              client,
              state: "ended",
              control: { ...item.control!, launch: null },
              ...profile,
              ...(handover ? { handover } : {}),
            }
          : item,
      ),
  };
}

/** The pack of a handover to `client` waits for the owner's check. */
function confirming(
  client: Common_AccountClient,
  profile?: Common_RoleProfileInput,
): Common_AdapterHandover {
  return {
    id: "01a254bc-f780-7010-8010-5eed00000418",
    kind: "other_client",
    phase: "confirming",
    phase_started_at: ago(1),
    deadline_at: null,
    input_held: false,
    confirm: true,
    from: {
      generation: 1,
      client: "claude_code",
      model: null,
      effort: null,
      account_id: null,
      session_id: null,
    },
    to: {
      generation: null,
      client,
      model: null,
      effort: null,
      account_id: null,
      ...(profile ? { profile } : {}),
    },
    note: { state: "skipped", reason: "not_requested", bytes: null },
    parts: [],
    pack_sha256: "b".repeat(64),
    pack_bytes: 640,
    pack_kept: true,
    failure: null,
    running: "none",
    created_at: ago(2),
    ended_at: null,
  };
}

const files = [{ name: "README.md", text: "# Handover\n" }];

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

/** What the page sent of the starts and the setter, in order. */
async function sent(page: Page, op: string) {
  return (await controlRequests(page))
    .filter((item) => item.op === op)
    .map((item) => item.args);
}

async function choose(field: Locator, name: string) {
  await field.getByRole("combobox").click();
  await field.getByRole("option", { name, exact: true }).click();
  await expect(field.getByRole("combobox")).toHaveText(name);
}

const workerTab = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  for (const width of [390, 1024, 1200, 1440]) {
    const frame = async (page: Page, info: TestInfo, name: string) => {
      // At 1024 the sections are behind the menu button; their column joins at 1200.
      if (width > 390) {
        const sections = page.locator(".workspace > .sections");
        await expect(sections).toBeVisible({ visible: width >= 1200 });
        await expect(page.locator(".topbar-menu")).toBeVisible({
          visible: width < 1200,
        });
        await expect(page.locator(".shell > .rail")).toBeVisible();
      }
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-418-${name}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
      });
    };

    test.describe(`permissions, ${language} at ${String(width)}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 950 },
        hasTouch: width === 390,
      });

      const openMenu = async (page: Page) => {
        const header = page.locator(".project-terminals .role-tab-header");
        await header
          .getByRole("button", { name: text.more, exact: true })
          .click();
        const menu = header.getByRole("group", {
          name: text.more,
          exact: true,
        });
        const row = menu.getByRole("button", { name: text.label, exact: true });
        await expect(row).toBeVisible();
        return { header, menu, row };
      };

      test("a new role starts with full access and reads what it means", async ({
        page,
      }, info) => {
        await open(page, `/?project=${teamId}&tab=agents`, {
          ...worker("claude_code", null),
          launches: ["started"],
        });
        const panel = page.getByRole("tabpanel", { name: text.agents });
        await panel
          .getByRole("button", { name: text.add, exact: true })
          .click();
        const form = panel.getByRole("form", { name: text.add });
        await form.getByRole("textbox", { name: text.name }).fill(text.role);
        const field = form.locator(".role-permission-field");
        const choice = field.getByRole("combobox", {
          name: text.label,
          exact: true,
        });
        await expect(choice).toHaveText(text.client);
        await expect(choice).toHaveAccessibleDescription("");
        // A warning, in the strip of a held role, not a muted hint.
        const warning = field.locator(".role-permission-warning");
        await expect(warning).toHaveCount(0);
        await choose(field, text.full);
        await expect(choice).toHaveAccessibleDescription(text.note);
        await expect(warning).toHaveText(text.note);
        await expect(warning).toHaveCSS("border-inline-start-width", "3px");
        await field.scrollIntoViewIfNeeded();
        await expect(field).toBeInViewport({ ratio: 1 });
        await frame(page, info, "start");
        await form
          .getByRole("button", { name: text.start, exact: true })
          .click();
        await expect(form).toBeHidden();
        const [start, ...others] = await sent(page, "agent.start");
        expect(others).toEqual([]);
        expect(start).toMatchObject({ profile: { permission: "full" } });
      });

      test("the single agent's form offers it too", async ({ page }, info) => {
        await open(page, `/?project=${singleId}`, {
          ...worker("claude_code", null),
          launches: ["started"],
        });
        await page
          .getByRole("button", { name: text.openStart, exact: true })
          .click();
        const form = page.locator(".single-agent-start:visible");
        const field = form.locator(".role-permission-field");
        await expect(field.getByRole("combobox")).toHaveText(text.client);
        await choose(field, text.full);
        await field.scrollIntoViewIfNeeded();
        await frame(page, info, "start-single");
        await form
          .getByRole("button", { name: text.startClaude, exact: true })
          .click();
        await expect
          .poll(() => sent(page, "agent.start"))
          .toEqual([
            expect.objectContaining({ profile: { permission: "full" } }),
          ]);
      });

      test("the role's menu saves it, and the header marks it", async ({
        page,
      }, info) => {
        await open(page, workerTab, worker("codex", null));
        const { header, row } = await openMenu(page);
        const mark = header
          .locator(".worktree-sandbox-mark")
          .filter({ hasText: text.full });
        await expect(mark).toHaveCount(0);
        await expect(row).toHaveAccessibleDescription(text.client);
        await row.click();
        const field = header.locator(".role-permission-field");
        const choice = field.getByRole("combobox", {
          name: text.label,
          exact: true,
        });
        await expect(choice).toBeFocused();
        await choose(field, text.full);
        // Codex loses its own sandbox as well.
        await expect(choice).toHaveAccessibleDescription(
          `${text.note} ${text.codex} ${text.next}`,
        );
        expect(await sent(page, "role.set_profile")).toEqual([
          { role_id: workerRole, permission: "full" },
        ]);
        await expect(mark).toBeVisible();
        await frame(page, info, "menu-field");
        if (width === 390) {
          const panel = header.locator(".role-options-popover");
          const line = panel.locator(".role-permission-warning > *").last();
          await expect(line).toHaveText(text.codex);
          const left = () =>
            line.evaluate((node) => {
              const box = node.closest(".role-options-popover")!;
              return Math.round(
                node.getBoundingClientRect().bottom -
                  Math.min(box.getBoundingClientRect().bottom, innerHeight),
              );
            });
          const before = await left();
          await expect(choice).toBeFocused();
          await page.keyboard.press("PageDown");
          await expect.poll(left).toBeLessThanOrEqual(0);
          await frame(page, info, "menu-field-end");
          console.log(
            `scroll ${language}: below ${String(before)}, key ${String(await left())}`,
          );
          if (info.project.name === "chromium") {
            await panel.evaluate((node) => node.scrollTo(0, 0));
            await expect.poll(left).toBe(before);
            await page.waitForTimeout(600);
            await panel.evaluate((node) => node.scrollTo(0, 0));
            const cdp = await page.context().newCDPSession(page);
            const drag = async (x: number, y: number, by: number) => {
              await cdp.send("Input.dispatchTouchEvent", {
                type: "touchStart",
                touchPoints: [{ x, y }],
              });
              for (let step = 1; step <= 10; step += 1) {
                await cdp.send("Input.dispatchTouchEvent", {
                  type: "touchMove",
                  touchPoints: [{ x, y: y - (by * step) / 10 }],
                });
                await page.waitForTimeout(16);
              }
              await cdp.send("Input.dispatchTouchEvent", {
                type: "touchEnd",
                touchPoints: [],
              });
              await page.waitForTimeout(400);
            };
            const at = (await line.boundingBox())!;
            const sizes = () =>
              panel.evaluate((node) => [
                node.scrollTop,
                node.scrollHeight,
                node.clientHeight,
                scrollY,
              ]);
            console.log(`sizes ${language}: ${String(await sizes())}`);
            await drag(at.x + 40, at.y - 20, 150);
            console.log(
              `after panel drag ${language}: ${String(await sizes())}`,
            );
            const end = await left();
            // The control: the same finger on the page behind the panel.
            await drag(100, 500, 150);
            console.log(
              `after page drag ${language}: ${String(await sizes())}`,
            );
            expect(end).toBeLessThanOrEqual(0);
            console.log(`scroll ${language}: touch ${String(await left())}`);
          }
        }
        await choice.press("Escape");
        await expect(field).toHaveCount(0);
        const again = await openMenu(page);
        await expect(again.row).toHaveAccessibleDescription(
          `${text.full}. ${text.next}`,
        );
        await again.row.scrollIntoViewIfNeeded();
        await frame(page, info, "menu");
      });

      // One sentence in the form and in the menu of a role that runs so. No layout
      // of its own, so the phone's width is enough.
      if (width === 390)
        for (const skipFolderTrust of [false, true])
          test(`Qwen Code may still ask while adehq's folder trust is ${skipFolderTrust ? "on: not said" : "off"}`, async ({
            page,
          }, info) => {
            const running = (client: Common_AccountClient) => {
              const setup = worker(client, full);
              const tab = setup.terminals![0]!;
              return {
                ...setup,
                terminals: [
                  {
                    ...tab,
                    state: "running",
                    exit: null,
                    agent: { ...tab.agent!, state: "running" },
                  } satisfies Common_Terminal,
                ],
              };
            };
            await open(page, `/?project=${teamId}&tab=agents`, {
              ...running("qwen_code"),
              skipFolderTrust,
            });
            const panel = page.getByRole("tabpanel", { name: text.agents });
            await panel
              .getByRole("button", { name: text.add, exact: true })
              .click();
            const form = panel.getByRole("form", { name: text.add });
            const field = form.locator(".role-permission-field");
            const choice = field.getByRole("combobox");
            const pick = async (name: string) => {
              const client = form.getByRole("combobox", {
                name: text.clientField,
                exact: true,
              });
              await client.click();
              await form.getByRole("option", { name, exact: true }).click();
              await expect(client).toHaveText(name);
            };
            await pick("Qwen Code");
            await expect(choice).toHaveAccessibleDescription("");
            await choose(field, text.full);
            await expect(choice).toHaveAccessibleDescription(
              skipFolderTrust ? text.note : `${text.note} ${text.qwen}`,
            );
            await field.scrollIntoViewIfNeeded();
            if (!skipFolderTrust) await frame(page, info, "qwen-start");
            for (const [name, description] of [
              ["Claude Code", text.note],
              ["Codex", `${text.note} ${text.codex}`],
            ] as const) {
              await pick(name);
              await expect(choice).toHaveText(text.full);
              await expect(choice).toHaveAccessibleDescription(description);
            }

            await page.goto(workerTab);
            const { header, row } = await openMenu(page);
            await expect(row).toHaveAccessibleDescription(
              skipFolderTrust ? text.full : `${text.full}. ${text.qwen}`,
            );
            // The mark says what was asked for, and stays.
            await expect(
              header
                .locator(".worktree-sandbox-mark")
                .filter({ hasText: text.full }),
            ).toBeVisible();
            if (skipFolderTrust) return;
            await row.scrollIntoViewIfNeeded();
            await frame(page, info, "qwen-menu");
            await publishTerminal(page, running("claude_code").terminals[0]!);
            await expect(row).toHaveAccessibleDescription(text.full);
          });

      test("OpenCode keeps saved values visible until they are cleared", async ({
        page,
      }, info) => {
        await open(page, workerTab, worker("open_code2", both));
        const { header, menu, row } = await openMenu(page);
        // The chip would promise what OpenCode does not do.
        await expect(
          header
            .locator(".worktree-sandbox-mark")
            .filter({ hasText: text.full }),
        ).toHaveCount(0);
        // One note names both values, so it is said once.
        await expect(row).toHaveAccessibleDescription(
          `${text.full}. ${text.both}`,
        );
        await expect(
          menu.getByRole("button", { name: text.language, exact: true }),
        ).toHaveAccessibleDescription(text.russian);
        await row.click();
        const field = header.locator(".role-permission-field");
        const choice = field.getByRole("combobox", {
          name: text.label,
          exact: true,
        });
        await expect(choice).toBeEnabled();
        await expect(choice).toHaveText(text.full);
        await expect(choice).toHaveAccessibleDescription(
          `${text.unavailable} ${text.both}`,
        );
        await choice.click();
        await expect(
          field.getByRole("option", { name: text.full, exact: true }),
        ).toBeDisabled();
        await frame(page, info, "opencode");
        await field
          .getByRole("option", { name: text.client, exact: true })
          .click();
        await expect(choice).toHaveText(text.client);
        await expect(choice).toHaveAccessibleDescription(text.unavailable);
        expect(await sent(page, "role.set_profile")).toEqual([
          { role_id: workerRole, permission: "default" },
        ]);
      });
    });
  }

  test.describe(`permissions on a desktop, ${language}`, () => {
    test.use({
      locale: text.locale,
      viewport: { width: 1440, height: 950 },
    });

    test("the replacement opens on the saved value and sends a new one", async ({
      page,
    }) => {
      await open(page, workerTab, {
        ...worker("claude_code", full),
        launches: ["started"],
        handoverFiles: files,
      });
      const header = page.locator(".project-terminals .role-tab-header");
      await header
        .getByRole("button", { name: text.more, exact: true })
        .click();
      await header
        .getByRole("button", { name: text.replace, exact: true })
        .click();
      const form = header.getByRole("form", { name: text.replaceForm });
      const field = form.locator(".role-permission-field");
      await expect(field.getByRole("combobox")).toHaveText(text.full);
      await choose(field, text.client);
      await form
        .getByRole("button", { name: text.submit, exact: true })
        .click();
      await expect
        .poll(() => sent(page, "agent.relaunch"))
        .toEqual([
          expect.objectContaining({ profile: { permission: "default" } }),
        ]);
    });

    // Each opens as a window started anew: the launch's value and the saved one
    // come from the core and already differ.
    for (const launched of ["full", "default"] as const)
      test(`the header marks a launch with ${launched} until it ends`, async ({
        page,
      }) => {
        const other = launched === "full" ? "default" : "full";
        const profile = (permission: "full" | "default") =>
          permission === "full" ? full : null;
        const stopped = worker("codex", profile(other));
        const tab = stopped.terminals![0]!;
        const running = (
          generation: number,
          permission: "full" | "default",
        ): Common_Terminal => {
          const { profile: _, ...agent } = tab.agent!;
          return {
            ...tab,
            state: "running",
            exit: null,
            generation,
            agent: {
              ...agent,
              state: "running",
              ...(permission === "full" ? { profile: full } : {}),
            },
          };
        };
        await open(page, workerTab, {
          ...stopped,
          terminals: [running(1, launched)],
        });
        const header = page.locator(".project-terminals .role-tab-header");
        const mark = header
          .locator(".worktree-sandbox-mark")
          .filter({ hasText: text.full });
        const marks = (permission: "full" | "default") =>
          expect(mark).toHaveCount(permission === "full" ? 1 : 0);
        await expect(header).toBeVisible();
        await marks(launched);

        // Saved both ways while the agent runs: the mark stays with the launch.
        await header
          .getByRole("button", { name: text.more, exact: true })
          .click();
        await header
          .getByRole("group", { name: text.more, exact: true })
          .getByRole("button", { name: text.label, exact: true })
          .click();
        const field = header.locator(".role-permission-field");
        const saves: unknown[] = [];
        for (const saved of [launched, other]) {
          await choose(field, saved === "full" ? text.full : text.client);
          saves.push({ role_id: workerRole, permission: saved });
          await expect
            .poll(() => sent(page, "role.set_profile"))
            .toEqual(saves);
          // The field shows what the core saved, and says when that begins.
          await expect(field.getByRole("combobox")).toHaveAccessibleDescription(
            saved === launched
              ? saved === "full"
                ? `${text.note} ${text.codex}`
                : ""
              : saved === "full"
                ? `${text.note} ${text.codex} ${text.next}`
                : text.next,
          );
          await marks(launched);
        }

        // A core that restarts ends the agent, and its next launch has the saved value.
        await publishTerminal(page, { ...running(1, launched), state: "lost" });
        await marks(other);
        await publishTerminal(page, running(2, other));
        await marks(other);
      });

    for (const [name, client, title, saved, patch, line] of [
      [
        "the new agent's full access",
        "codex",
        "Codex",
        full,
        undefined,
        `${text.label}: ${text.full}`,
      ],
      [
        "that OpenCode leaves both values out",
        "open_code2",
        "OpenCode",
        both,
        undefined,
        text.both,
      ],
      [
        "only what the role will still have on OpenCode",
        "open_code2",
        "OpenCode",
        both,
        { answer_language: null },
        text.openCode,
      ],
    ] as const)
      test(`the pack's check says ${name}`, async ({ page }) => {
        await open(page, workerTab, {
          ...worker("claude_code", saved, confirming(client, patch)),
          handoverFiles: files,
        });
        await page
          .locator(".project-terminals .role-tab-header")
          .getByRole("button", { name: text.review, exact: true })
          .click();
        const pack = page.getByRole("region", { name: text.files(title) });
        await expect(pack.getByText(line, { exact: true })).toBeVisible();
      });
  });
}
