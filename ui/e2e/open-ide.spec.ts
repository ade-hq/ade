import { expect, test } from "@playwright/test";
import type { Common_Worktree } from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import { epoch, teamProject } from "./support/control-core";

const editors = [
  { id: "code", label: "Visual Studio Code" },
  { id: "codium", label: "VSCodium" },
  { id: "zed", label: "Zed" },
  { id: "idea", label: "IntelliJ IDEA" },
  { id: "kate", label: "Kate" },
  { id: "system", label: "xdg-open" },
];

test.describe("custom editor application", () => {
  test.use({ locale: "en-US", viewport: { width: 800, height: 600 } });

  test("keeps a picked application path with spaces across a reload @chromium", async ({
    page,
  }) => {
    const program = "/opt/Example Editor/bin/example";
    await page.addInitScript((program) => {
      Object.assign(window, {
        isTauri: true,
        __ADE_DESKTOP__: { locale: "en-US", editorSupported: true },
        __TAURI_INTERNALS__: {
          async invoke(command: string, args: unknown) {
            if (command === "editor_options") return [];
            if (command === "plugin:dialog|open") {
              const { options } = args as {
                options: { directory: boolean; multiple: boolean };
              };
              if (options.directory || options.multiple)
                throw new Error("Expected a single application chooser");
              return program;
            }
            if (command === "open_editor") {
              Reflect.set(window, "ADE_OPENED_EDITOR", args);
            }
            return null;
          },
        },
      });
    }, program);
    await page.goto("/?data=demo&section=settings&settings=general");
    const setting = page.locator(".editor-setting");
    await setting.getByRole("combobox", { name: "Editor" }).click();
    await setting.getByRole("option", { name: "Other" }).click();
    await setting.getByRole("button", { name: "Choose application…" }).click();
    await expect(setting.getByRole("textbox", { name: "Command" })).toHaveValue(
      program,
    );
    await setting.getByRole("button", { name: "Save" }).click();
    await page.goto("/?data=demo&project=demo-lotos&tab=overview");
    await page.locator(".project-head-ide").click();
    await expect
      .poll(() => page.evaluate(() => Reflect.get(window, "ADE_OPENED_EDITOR")))
      .toEqual({
        id: "other",
        command: program,
        folder: "/home/user/project/lotos",
      });
  });
});

for (const locale of ["en-US", "ru-RU"]) {
  for (const viewport of [
    { width: 390, height: 844 },
    { width: 1024, height: 768 },
    { width: 1200, height: 800 },
    { width: 1440, height: 900 },
  ]) {
    test.describe(`Open in IDE at ${viewport.width}px in ${locale}`, () => {
      test.use({ viewport, locale });

      test("desktop header, Code and Editor setting", async ({
        page,
      }, info) => {
        await page.addInitScript(
          ({ locale, editors }) => {
            Object.assign(window, {
              isTauri: true,
              ADE_OPENED_FOLDERS: [],
              __ADE_DESKTOP__: {
                locale,
                ownFrame: true,
                editorSupported: true,
              },
              __TAURI_INTERNALS__: {
                async invoke(command: string, args: { folder: string }) {
                  if (command === "editor_options") return editors;
                  if (command === "window_maximized") return false;
                  if (command === "open_editor")
                    (
                      Reflect.get(window, "ADE_OPENED_FOLDERS") as string[]
                    ).push(args.folder);
                  return null;
                },
              },
            });
          },
          { locale, editors },
        );
        const label = locale === "ru-RU" ? "Открыть в IDE" : "Open in IDE";
        const editor = locale === "ru-RU" ? "Редактор" : "Editor";
        await page.goto("/?data=demo&project=demo-lotos&tab=overview");
        const header = page.locator(".project-head-ide");
        await expect(header).toBeVisible();
        await expect(header).toHaveText(label);
        const projectFolder = "/home/user/project/lotos";
        await expect(header).toHaveAttribute("title", projectFolder);
        if (viewport.width >= 1024)
          await expect(page.locator("#projects")).toBeVisible();
        if (viewport.width >= 1200)
          await expect(page.locator(".workspace > .sections")).toBeVisible();
        await page.evaluate(async () => {
          await document.fonts.ready;
        });
        const tabs = page.locator(".project-tabs");
        if (viewport.width >= 1024) {
          const title = page.locator(".project-head-title");
          await expect
            .poll(
              async () => {
                const [heading, action, row] = await Promise.all([
                  title.boundingBox(),
                  header.boundingBox(),
                  tabs.boundingBox(),
                ]);
                if (!heading || !action || !row) return false;
                return (
                  Math.abs(
                    heading.y +
                      heading.height / 2 -
                      (action.y + action.height / 2),
                  ) <= 1 &&
                  action.x >= heading.x + heading.width - 1 &&
                  row.y >= action.y + action.height - 1
                );
              },
              {
                message:
                  "Open in IDE shares the project title row above the tabs",
              },
            )
            .toBe(true);
        }
        if (viewport.width >= 1200) {
          await expect
            .poll(() =>
              tabs.evaluate((row) => row.scrollWidth - row.clientWidth),
            )
            .toBeLessThanOrEqual(1);
          await expect(tabs.locator("[data-clipped]")).toHaveCount(0);
        }
        await shot(page, {
          path: info.outputPath(
            `ade-268-${locale}-${viewport.width}-header.png`,
          ),
          animations: "disabled",
        });

        await header.click();
        const dialog = page.getByRole("dialog");
        await expect(dialog).toBeVisible();
        await dialog.getByRole("combobox", { name: editor }).click();
        await dialog
          .getByRole("option", { name: "Visual Studio Code" })
          .click();
        await dialog.getByRole("button", { name: label }).click();
        await expect(dialog).toHaveCount(0);
        await expect
          .poll(() =>
            page.evaluate(() => Reflect.get(window, "ADE_OPENED_FOLDERS")),
          )
          .toEqual([projectFolder]);

        await tabs.getByRole("tab", { name: /^(Code|Код)$/ }).click();
        const code = page.getByRole("tabpanel", { name: /^(Code|Код)$/ });
        const target = locale === "ru-RU" ? "Папка проекта" : "Project folder";
        await expect(header).toHaveCount(0);
        await expect(
          code.getByRole("button", {
            name: `${label} · ${target}`,
            exact: true,
          }),
        ).toBeVisible();
        await expect(
          page.getByRole("button", { name: /^(Open in IDE|Открыть в IDE)/ }),
        ).toHaveCount(1);
        await shot(page, {
          path: info.outputPath(`ade-268-${locale}-${viewport.width}-code.png`),
          animations: "disabled",
        });

        await page.goto("/?data=demo&section=settings&settings=general");
        const field = page.getByRole("combobox", { name: editor });
        await expect(field).toContainText("Visual Studio Code");
        await field.click();
        await expect(page.getByRole("option", { name: "Zed" })).toBeVisible();
        await page.evaluate(async () => {
          await document.fonts.ready;
        });
        const popup = page.locator(".editor-setting .dropdown-popup");
        await expect
          .poll(
            async () => {
              const [trigger, list] = await Promise.all([
                field.boundingBox(),
                popup.boundingBox(),
              ]);
              if (!trigger || !list) return false;
              return (
                Math.abs(list.x - trigger.x) <= 1 &&
                Math.abs(list.x + list.width - (trigger.x + trigger.width)) <=
                  1 &&
                list.y >= trigger.y + trigger.height
              );
            },
            {
              message: "The editor list opens under and aligns with the field",
            },
          )
          .toBe(true);
        await shot(page, {
          path: info.outputPath(
            `ade-268-${locale}-${viewport.width}-editor.png`,
          ),
          animations: "disabled",
        });
      });
    });
  }
}

test(
  "picking a Code worktree leaves the header pointed at the project folder",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const worktree: Common_Worktree = {
      id: "01a254bc-f780-7009-8009-5eed00000268",
      project_id: teamProject.id,
      path: "/projects/.worktrees/payments/worktree",
      canonical_path: "/projects/.worktrees/payments/worktree",
      location: "sibling",
      origin: "ade",
      task: "editor-follow-up",
      branch: "editor-follow-up",
      head: "a".repeat(40),
      base_commit: "a".repeat(40),
      state: "ready",
      locked: null,
      prunable: null,
      path_issue: null,
      holders: [],
      created_at: teamProject.added_at,
      updated_at: teamProject.added_at,
    };
    await addCoreBridge<
      FixtureBuild & {
        project: typeof teamProject;
        worktree: Common_Worktree;
        epoch: string;
      }
    >(
      page,
      ({ project, worktree, epoch, build, desktop }) => {
        const callbacks = new Map<number, (message: unknown) => void>();
        let channel: ((message: unknown) => void) | undefined;
        let index = 0;
        const opened: string[] = [];
        const decoder = new TextDecoder();
        const encoder = new TextEncoder();
        const send = (frame: object) => {
          const bytes = encoder.encode(JSON.stringify(frame));
          const message = new Uint8Array(bytes.length + 1);
          message.set(bytes, 1);
          channel?.({ index: index++, message });
        };
        const limits = {
          max_frame_bytes: 4194304,
          max_inflight: 64,
          max_input_bytes: 65536,
          input_queue_bytes: 1048576,
          max_snapshot_bytes: 2097152,
          max_outbound_bytes: 16777216,
          journal_events: 10000,
          journal_ms: 600000,
          max_sub_pending: 2000,
          hello_timeout_ms: 5000,
        };
        const core = {
          version: "0.1.0",
          instance_id: epoch,
          boot: "fixture",
          state: "ready",
          started_at: project.added_at,
          build,
        };
        const status = {
          core,
          store: {
            state: "ok",
            schema_version: 4,
            path: "/state/ade.sqlite3",
            last_backup: null,
            last_backup_missing: false,
          },
          environment: {
            source: "inherited",
            warning: null,
            read_at: project.added_at,
          },
          git: { available: true, version: null },
          projects_root: "/projects",
        };
        const replies: Record<string, object> = {
          "core.status": { ...status, limits },
          "events.subscribe": {
            sub: 1,
            cursor: { epoch, ev: 1 },
            snapshot: {
              core: status,
              projects: [project],
              terminals: [],
              operations: [],
              worktrees: [worktree],
            },
          },
          "terminal.list": { terminals: [] },
          "worktree.list": { worktrees: [worktree] },
        };
        localStorage.setItem("ade.ui.language.v1", "en");
        localStorage.setItem(
          "ade.desktop.editor.v1",
          JSON.stringify({ id: "code" }),
        );
        Object.assign(window, {
          isTauri: true,
          ADE_OPENED_FOLDERS: opened,
          __ADE_DESKTOP__: {
            locale: "en-US",
            ownFrame: true,
            editorSupported: true,
          },
          __TAURI_INTERNALS__: {
            transformCallback(callback: (message: unknown) => void) {
              const id = callbacks.size + 1;
              callbacks.set(id, callback);
              return id;
            },
            unregisterCallback(id: number) {
              callbacks.delete(id);
            },
            async invoke(command: string, args: unknown) {
              switch (command) {
                case "desktop_build":
                  return desktop;
                case "list_repositories":
                  return [];
                case "window_maximized":
                  return false;
                case "open_editor":
                  opened.push((args as { folder: string }).folder);
                  return null;
                case "core_open":
                  channel = callbacks.get(
                    (args as { channel: { id: number } }).channel.id,
                  );
                  return { conn: 1 };
                case "core_send": {
                  const frame = JSON.parse(
                    decoder.decode((args as Uint8Array).subarray(1)),
                  ) as { t: string; id: number; op: string };
                  if (frame.t === "hello") {
                    send({
                      t: "welcome",
                      protocol: 1,
                      core,
                      limits,
                      features: [],
                      principal: { kind: "owner", via: "peer" },
                      grants: [{ ops: ["*"], scope: { kind: "all" } }],
                    });
                  } else if (frame.t === "req") {
                    const result = replies[frame.op];
                    send({
                      t: "res",
                      id: frame.id,
                      ev: 1,
                      ok: Boolean(result),
                      ...(result
                        ? { result }
                        : {
                            error: {
                              code: "unsupported",
                              message: frame.op,
                              retryable: false,
                              admitted: false,
                              details: {},
                            },
                          }),
                    });
                  }
                  return null;
                }
                default:
                  return null;
              }
            },
          },
        });
      },
      { project: teamProject, worktree, epoch },
    );
    await page.goto(`/?project=${teamProject.id}&tab=overview`);
    const header = page.locator(".project-head-ide");
    const tabs = page.locator(".project-tabs");
    await expect(header).toHaveAttribute("title", teamProject.path);
    await tabs.getByRole("tab", { name: "Code", exact: true }).click();
    const code = page.getByRole("tabpanel", { name: "Code", exact: true });
    await code.getByRole("combobox", { name: "Folder" }).click();
    await code.getByRole("option", { name: /editor-follow-up/ }).click();
    const codeButton = code.getByRole("button", {
      name: "Open in IDE · editor-follow-up",
    });
    await expect(codeButton).toHaveAttribute("title", worktree.path);
    await codeButton.click();
    await tabs.getByRole("tab", { name: "Overview", exact: true }).click();
    await expect(header).toHaveAttribute("title", teamProject.path);
    await header.click();
    await expect
      .poll(() =>
        page.evaluate(() => Reflect.get(window, "ADE_OPENED_FOLDERS")),
      )
      .toEqual([worktree.path, teamProject.path]);
  },
);

test(
  "phone browser omits the editor setting and both launch buttons",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/?project=demo-lotos&tab=code");
    await expect(
      page.getByRole("tabpanel", { name: /^(Code|Код)$/ }),
    ).toBeVisible();
    await expect(
      page.getByRole("button", {
        name: /^(Open in IDE|Открыть в IDE)/,
        includeHidden: true,
      }),
    ).toHaveCount(0);
    await page.goto("/?section=settings&settings=general");
    await expect(
      page.locator('.settings-section[data-settings="general"]'),
    ).toBeVisible();
    await expect(page.locator(".editor-setting")).toHaveCount(0);
  },
);
