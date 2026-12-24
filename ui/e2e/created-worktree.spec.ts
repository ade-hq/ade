// Mac-2: «Worktree … создан» under the open form is true only while the core
// lists that worktree. The form, the list and the removal are the real ones;
// the core is a bridge in the page.
import { expect, test } from "@playwright/test";
import type {
  Common_Worktree,
  Worktrees_create_args,
  Worktrees_remove_args,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import { epoch, teamProject } from "./support/control-core";

const createdId = "01a254bc-f780-7009-8009-5eed00000361";

interface WorktreeCore {
  created: Worktrees_create_args[];
  removed: Worktrees_remove_args[];
}

test("the form says a worktree is created only until it is removed", async ({
  page,
}, info) => {
  await addCoreBridge<
    FixtureBuild & {
      project: typeof teamProject;
      createdId: string;
      epoch: string;
    }
  >(
    page,
    ({ project, createdId, epoch, build, desktop }) => {
      const callbacks = new Map<number, (message: unknown) => void>();
      let nextCallback = 1;
      let channel: ((message: unknown) => void) | undefined;
      let index = 0;
      const encoder = new TextEncoder();
      const decoder = new TextDecoder();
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
      let ev = 1;
      let worktrees: Common_Worktree[] = [];
      const state: WorktreeCore = { created: [], removed: [] };
      const emit = (name: string, data: object) =>
        send({ t: "evt", sub: 1, ev: ++ev, name, data });
      const replies: Record<string, (args: unknown) => object> = {
        "core.status": () => ({ ...status, limits }),
        "events.subscribe": () => ({
          sub: 1,
          cursor: { epoch, ev },
          snapshot: {
            core: status,
            projects: [project],
            terminals: [],
            operations: [],
            worktrees,
          },
        }),
        "terminal.list": () => ({ terminals: [] }),
        "worktree.list": () => ({ worktrees }),
        "worktree.create": (args) => {
          const asked = args as Worktrees_create_args;
          state.created.push(asked);
          const path = `/projects/.worktrees/${project.key}/${asked.task}`;
          const worktree: Common_Worktree = {
            id:
              state.created.length === 1
                ? createdId
                : createdId.slice(0, -1) + String(state.created.length + 1),
            project_id: asked.project_id,
            path,
            canonical_path: path,
            location: "sibling",
            origin: "ade",
            task: asked.task,
            branch: asked.branch.name,
            head: "a".repeat(40),
            base_commit: "a".repeat(40),
            state: "ready",
            locked: null,
            prunable: null,
            path_issue: null,
            holders: [],
            created_at: project.added_at,
            updated_at: project.added_at,
          };
          worktrees = [...worktrees, worktree];
          emit("worktree.added", { worktree });
          return { worktree };
        },
        "worktree.remove": (args) => {
          const asked = args as Worktrees_remove_args;
          state.removed.push(asked);
          const gone = worktrees.find(({ id }) => id === asked.worktree_id);
          worktrees = worktrees.filter((each) => each !== gone);
          emit("worktree.removed", {
            worktree_id: asked.worktree_id,
            project_id: project.id,
          });
          return {
            removed_path: gone?.path,
            evidence: { kind: "merged", ref: "main", commit: "a".repeat(40) },
            branch:
              gone?.task === "invoice-export"
                ? { outcome: "kept", reason: "not_merged" }
                : { outcome: "deleted" },
          };
        },
      };
      Object.assign(window, {
        isTauri: true,
        ADE_WORKTREES: state,
        __TAURI_INTERNALS__: {
          transformCallback(callback: (message: unknown) => void) {
            const id = nextCallback++;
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
              case "core_open":
                channel = callbacks.get(
                  (args as { channel: { id: number } }).channel.id,
                );
                index = 0;
                return { conn: 1 };
              case "core_send": {
                const frame = JSON.parse(
                  decoder.decode((args as Uint8Array).subarray(1)),
                ) as { t: string; id: number; op: string; args: unknown };
                if (frame.t === "hello")
                  send({
                    t: "welcome",
                    protocol: 1,
                    core,
                    limits,
                    features: [],
                    principal: { kind: "owner", via: "peer" },
                    grants: [{ ops: ["*"], scope: { kind: "all" } }],
                  });
                if (frame.t !== "req") return null;
                const result = replies[frame.op]?.(frame.args);
                send({
                  t: "res",
                  id: frame.id,
                  ev,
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
                return null;
              }
              default:
                return null;
            }
          },
        },
      });
    },
    { project: teamProject, createdId, epoch },
  );
  await page.goto(`/?project=${teamProject.id}&tab=worktree`);

  const panel = page.getByRole("tabpanel", { name: "Worktree" });
  const row = panel.locator('li.core-worktree[data-task="fix-login"]');
  const form = panel.locator("form.wt-create");
  const created = form.getByText("Worktree fix-login создан.", { exact: true });

  async function captureForm(stage: "created" | "removed") {
    const original = page.viewportSize();
    if (!original) throw new Error("Worktree screenshots need a viewport");
    try {
      for (const width of [390, 1024, 1200, 1440]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await page.evaluate(() => document.fonts.ready);
        await form.scrollIntoViewIfNeeded();
        await expect(form).toBeVisible();
        if (stage === "created") await expect(created).toBeInViewport();
        else await expect(created).toHaveCount(0);
        await shot(page, {
          path: info.outputPath(`worktree-${stage}-${String(width)}.png`),
          animations: "disabled",
        });
      }
    } finally {
      await page.setViewportSize(original);
    }
  }

  await panel
    .getByRole("button", { name: "Новый worktree", exact: true })
    .click();
  await form.getByLabel("Папка задачи", { exact: true }).fill("fix-login");
  await form.getByRole("button", { name: "Создать", exact: true }).click();
  await expect(created).toBeVisible();
  await expect(row).toBeVisible();
  await captureForm("created");

  await row
    .getByRole("button", { name: "Удалить worktree fix-login", exact: true })
    .click();
  await row.getByRole("button", { name: "Да, удалить", exact: true }).click();
  await expect(row).toHaveCount(0);
  // The form stayed open through the removal, so the line had to go by itself.
  await expect(form).toBeVisible();
  await expect(created).toHaveCount(0);
  await captureForm("removed");

  const asked = await page.evaluate(
    () => Reflect.get(window, "ADE_WORKTREES") as WorktreeCore,
  );
  expect(asked.created.map(({ task }) => task)).toEqual(["fix-login"]);
  expect(asked.removed.map(({ worktree_id }) => worktree_id)).toEqual([
    createdId,
  ]);

  // ADE-685, a probe that is never merged: the branch that stayed, ru, 390.
  await page.setViewportSize({ width: 390, height: 844 });
  const long =
    "feature/PAY-2417-export-invoices-with-attachments-to-accounting";
  for (const [task, branch] of [
    ["fix-refunds", "fix-refunds"],
    ["invoice-export", long],
  ] as const) {
    await form.getByLabel("Папка задачи", { exact: true }).fill(task);
    await form.getByLabel("Новая ветка", { exact: true }).fill(branch);
    await form.getByRole("button", { name: "Создать", exact: true }).click();
    await expect(
      panel.locator(`li.core-worktree[data-task="${task}"]`),
    ).toBeVisible();
  }
  const leaving = panel.locator('li.core-worktree[data-task="invoice-export"]');
  await leaving
    .getByRole("button", { name: "Удалить worktree invoice-export" })
    .click();
  await expect(leaving.getByRole("checkbox")).toBeChecked();
  await leaving
    .getByRole("button", { name: "Да, удалить", exact: true })
    .click();
  await expect(leaving).toHaveCount(0);
  const line = panel.locator(".wt-branch-kept");
  await expect(line).toHaveText(
    `Папка удалена, а ветка ${long} осталась: её коммитов нет в основной ветке.`,
  );
  await expect(line).toBeFocused();
  await expect(line).toBeInViewport({ ratio: 1 });
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(390);
  await page.evaluate(() => document.fonts.ready);
  await shot(page, {
    path: info.outputPath("ade-685-kept-branch-ru-390.png"),
    animations: "disabled",
  });

  // The next removal takes the line away, and a deleted branch brings none.
  const other = panel.locator('li.core-worktree[data-task="fix-refunds"]');
  await other
    .getByRole("button", { name: "Удалить worktree fix-refunds" })
    .click();
  await expect(line).toBeVisible();
  await other.getByRole("button", { name: "Да, удалить", exact: true }).click();
  await expect(other).toHaveCount(0);
  await expect(line).toHaveCount(0);
});
