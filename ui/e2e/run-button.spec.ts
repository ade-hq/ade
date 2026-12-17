import { expect, test, type Page } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import type {
  Common_Project,
  Projects_run_binding,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Snapshot = Result<"project.run.show">;
type Delivery = NonNullable<Snapshot["run"]>["delivery"];
type Locale = "ru" | "en";
type Setup = FixtureBuild & {
  project: Common_Project;
  binding: Projects_run_binding;
  locale: Locale;
};

const projectId = "01a254bc-f780-7001-8001-82000000001a";
const project: Common_Project = {
  id: projectId,
  key: "reverie",
  name: "Reverie",
  path: "/home/user/project/Reverie",
  canonical_path: "/home/user/project/Reverie",
  common_dir: "/home/user/project/Reverie/.git",
  default_branch: "main",
  agent_mode: "team",
  state: "ok",
  summary: {
    worktrees: {
      total: 1,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 0 },
  },
  added_at: "2026-12-17T02:40:00.000Z",
};

declare global {
  interface Window {
    adeRunFixture: {
      display: (delivery?: Delivery, active?: boolean) => void;
      starts: unknown[];
      stops: unknown[];
    };
  }
}

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.locale);
  const epoch = "01a254bc-f780-7000-8000-820000000000";
  const core = {
    version: setup.build,
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.project.added_at,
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
  const status = {
    core,
    limits,
    store: {
      state: "ok",
      schema_version: 22,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: {
      source: "inherited",
      warning: null,
      read_at: setup.project.added_at,
    },
    git: { available: true, version: null },
    projects_root: "/home/user/project",
  };
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const callbacks = new Map<number, (message: unknown) => void>();
  const subscriptions = new Set<number>();
  const snapshot: Snapshot = { binding: null, run: null };
  let nextCallback = 0;
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const send = (frame: object) => {
    const body = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(body.length + 1);
    message.set(body, 1);
    channel?.({ message, index: index++ });
  };
  const update = () => {
    ++ev;
    for (const sub of subscriptions) {
      send({
        t: "evt",
        sub,
        ev,
        name: "project.updated",
        data: { project: setup.project },
      });
    }
  };
  window.adeRunFixture = {
    display(delivery, active = false) {
      snapshot.binding = {
        ...setup.binding,
        confirmed: Boolean(delivery) || active,
      };
      snapshot.run =
        delivery || active
          ? {
              id: "01a254bc-f780-7002-8001-82000000001a",
              terminal_id: null,
              state: active ? "active" : "failed",
              exit_code: active ? null : 1,
              signal: null,
              start_error: null,
              finished_at: active ? null : setup.binding.bound_at + 60000,
              delivery: delivery ?? "none",
              recipient: setup.binding.bound_by,
            }
          : null;
      update();
    },
    starts: [],
    stops: [],
  };
  Object.assign(window, {
    isTauri: true,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = ++nextCallback;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send":
            break;
          default:
            return null;
        }
        const data = JSON.parse(
          decoder.decode((args as Uint8Array).subarray(1)),
        ) as {
          t: string;
          op: string;
          id: number;
          args: Record<string, unknown>;
        };
        if (data.t === "hello") {
          send({
            t: "welcome",
            protocol: 1,
            core,
            features: ["project_run"],
            limits,
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
          return null;
        }
        if (data.t !== "req") return null;
        const reply = (result: object) =>
          send({ t: "res", id: data.id, ev, ok: true, result });
        switch (data.op) {
          case "core.status":
            reply(status);
            break;
          case "events.subscribe": {
            const sub = data.id;
            subscriptions.add(sub);
            reply({
              sub,
              cursor: { epoch, ev },
              snapshot: {
                core: status,
                projects: [setup.project],
                terminals: [],
                operations: [],
                worktrees: [],
              },
            });
            break;
          }
          case "events.unsubscribe":
            subscriptions.delete(Number(data.args.sub));
            reply({});
            break;
          case "project.list":
            reply({ projects: [setup.project] });
            break;
          case "terminal.list":
            reply({ terminals: [] });
            break;
          case "worktree.list":
            reply({ worktrees: [] });
            break;
          case "project.run.show":
            reply(snapshot);
            break;
          case "project.run.start":
            window.adeRunFixture.starts.push(data.args);
            window.adeRunFixture.display("offline");
            send({
              t: "res",
              id: data.id,
              ev,
              ok: false,
              error: {
                code: "unavailable",
                message: "Fixture launch failed",
                retryable: false,
                admitted: true,
                details: {},
              },
            });
            break;
          case "project.run.stop":
            window.adeRunFixture.stops.push(data.args);
            if (snapshot.run) snapshot.run.state = "stopped";
            update();
            reply({});
            break;
          default:
            send({
              t: "res",
              id: data.id,
              ev,
              ok: false,
              error: {
                code: "unsupported",
                message: data.op,
                retryable: false,
                admitted: false,
                details: {},
              },
            });
        }
        return null;
      },
    },
  });
}

async function openDesktopRails(page: Page, width: number) {
  if (width === 390) return;
  if (width === 1024) {
    // Keep the desktop rail open against the 1024px content width.
    await page.addStyleTag({
      content: `
      .workspace { grid-template-columns: var(--sections-width) minmax(0, 1fr); }
      .sections { grid-row: 2; grid-column: 1; display: flex; }
      .shell { grid-row: 2; grid-column: 2; }
      .topbar-menu { display: none; }
    `,
    });
  }
  await expect(page.locator(".sections")).toBeVisible();
  await expect(page.locator(".rail .project-list")).toBeVisible();
}

async function splitWords(page: Page) {
  return page
    .locator(
      ".run-summary, .project-tabs, .project-run-dialog .team-dialog-actions",
    )
    .evaluateAll((regions) => {
      const split: string[] = [];
      for (const region of regions) {
        if (!region.getClientRects().length) continue;
        const walker = document.createTreeWalker(region, NodeFilter.SHOW_TEXT);
        const range = document.createRange();
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
          for (const match of (node.textContent ?? "").matchAll(
            /\p{L}{2,}/gu,
          )) {
            range.setStart(node, match.index);
            range.setEnd(node, match.index + match[0].length);
            if (range.getClientRects().length > 1) split.push(match[0]);
          }
        }
      }
      return split;
    });
}

for (const locale of ["ru", "en"] as const) {
  const ru = locale === "ru";
  const label = ru ? "Сборка" : "Build";
  const run = ru ? "Запустить" : "Run";
  const unboundHint = ru
    ? "Агент ещё ничего не привязал"
    : "An agent hasn’t bound a command yet";
  const binding: Projects_run_binding = {
    revision: "01a254bc-f780-7003-8001-82000000001a",
    label,
    command: "bun run build",
    worktree_id: null,
    bound_by: {
      role_id: "01a254bc-f780-7004-8001-82000000001a",
      client: "codex",
      title: ru ? "Разработка" : "Development",
    },
    bound_at: Date.parse(project.added_at),
    terms: { cwd: project.path, shell: "/bin/bash" },
    confirmed: false,
  };
  for (const width of [390, 1024, 1200, 1440]) {
    test(`project Run in ${locale} at ${width}px`, async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, bridge, { project, binding, locale });
      await page.goto(`/?project=${projectId}`);
      await openDesktopRails(page, width);
      const control = page.locator(".run-control");
      const status = page.locator(".run-summary");
      const tooltip = page.locator(".project-head-main .run-tooltip");
      await expect(control.getByRole("button", { name: run })).toBeDisabled();
      await control.hover();
      await expect(tooltip).toBeVisible();
      await expect(tooltip).toHaveText(unboundHint);
      if (width === 390) {
        const tabs = page.getByRole("tablist", {
          name: ru ? "Разделы проекта" : "Project tabs",
        });
        const dimensions = await tabs.evaluate((row) => ({
          width: row.clientWidth,
          scroll: row.scrollWidth,
          rows: new Set(
            Array.from(
              row.querySelectorAll("[role=tab]"),
              (tab) => tab.getBoundingClientRect().top,
            ),
          ).size,
        }));
        expect(dimensions.scroll).toBeGreaterThan(dimensions.width);
        expect(dimensions.rows).toBe(1);
      }

      const capture = (state: string) =>
        shot(page, {
          path: info.outputPath(`run-${state}-${locale}-${width}.png`),
        });
      await page.evaluate(() => window.adeRunFixture.display());
      const bound = control.getByRole("button", { name: label });
      await bound.hover();
      await expect(tooltip).toBeVisible();
      await expect(tooltip).toHaveText(binding.command);
      await bound.click();
      const dialog = page.getByRole("dialog");
      const padded = await dialog
        .locator(".team-dialog-body")
        .evaluate((body) => {
          const style = getComputedStyle(body);
          return [
            style.paddingBlockStart,
            style.paddingBlockEnd,
            style.paddingInlineStart,
            style.paddingInlineEnd,
          ].every((padding) => Number.parseFloat(padding) > 0);
        });
      expect(padded).toBe(true);
      await expect(dialog).toContainText(binding.command);
      await expect(dialog).toContainText(binding.terms.cwd);
      await expect(dialog).toContainText(
        ru ? "Привязал Codex" : "Bound by Codex",
      );
      await expect(
        dialog.getByRole("button", { name: ru ? "Изменить" : "Edit" }),
      ).toBeVisible();
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("confirm");

      await dialog.getByRole("button", { name: run }).click();
      await expect(status).toContainText(
        ru ? "агент не запущен" : "when started",
      );
      await expect(
        status.getByRole("button", {
          name: ru ? "Запустить агента" : "Start agent",
        }),
      ).toBeVisible();
      await expect
        .poll(() => page.evaluate(() => window.adeRunFixture.starts))
        .toMatchObject([
          { revision: binding.revision, confirm: binding.terms },
        ]);
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("offline");

      await bound.click();
      await expect
        .poll(() => page.evaluate(() => window.adeRunFixture.starts.length))
        .toBe(2);
      expect(
        await page.evaluate(() => window.adeRunFixture.starts[1]),
      ).not.toHaveProperty("confirm");
      await page.evaluate(() => window.adeRunFixture.display("queued"));
      await expect(status).toContainText(ru ? /в очереди/i : "queued");
      await capture("queued");
      await page.evaluate(() => window.adeRunFixture.display("delivered"));
      await expect(status).toContainText(
        ru ? "передана Codex (Разработка)" : "sent to Codex (Development)",
      );
      await expect(status).toContainText(ru ? "код выхода 1" : "exit code 1");
      await bound.hover();
      await expect(tooltip).toBeVisible();
      await expect
        .poll(async () => {
          const [hint, summary] = await Promise.all([
            tooltip.boundingBox(),
            status.boundingBox(),
          ]);
          return hint && summary && hint.y >= summary.y + summary.height;
        })
        .toBe(true);
      await page.mouse.move(0, 0);
      await expect(tooltip).toBeHidden();
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("delivered");

      await page.locator("#project-title").focus();
      await page.keyboard.press("Tab");
      await expect(bound).toBeFocused();
      await expect(tooltip).toBeVisible();
      await expect(tooltip).toHaveText(binding.command);
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("keyboard");
      await page.keyboard.press("Tab");
      await expect(tooltip).toBeHidden();

      await page.evaluate(() => window.adeRunFixture.display(undefined, true));
      await expect(status).toContainText(ru ? "Выполняется" : "Running");
      await control
        .getByRole("button", { name: ru ? "Остановить" : "Stop" })
        .click();
      await expect(status).toContainText(ru ? "Остановлено" : "Stopped");
      await expect
        .poll(() => page.evaluate(() => window.adeRunFixture.stops.length))
        .toBe(1);
    });
  }

  test.describe(`project Run touch in ${locale}`, () => {
    test.use({
      viewport: { width: 390, height: 844 },
      isMobile: true,
      hasTouch: true,
    });

    test("tapping unbound Run shows the hint", async ({ page }, info) => {
      await addCoreBridge(page, bridge, { project, binding, locale });
      await page.goto(`/?project=${projectId}`);
      const unbound = page
        .locator(".run-control")
        .getByRole("button", { name: run });
      const tooltip = page.locator(".project-head-main .run-tooltip");
      await expect(unbound).toBeDisabled();
      expect(
        await page.evaluate(() => matchMedia("(hover: none)").matches),
      ).toBe(true);
      await expect(tooltip).toBeHidden();

      // The aria-disabled button still accepts a tap to explain why it is disabled.
      await unbound.tap({ force: true });
      await expect(tooltip).toBeVisible();
      await expect(tooltip).toHaveText(unboundHint);
      await expect.poll(() => splitWords(page)).toEqual([]);
      await shot(page, {
        path: info.outputPath(`run-unbound-tap-${locale}-390.png`),
      });

      await unbound.tap({ force: true });
      await expect(tooltip).toBeHidden();
    });
  });
}
