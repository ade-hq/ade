import { expect, test, type Page } from "@playwright/test";
import type { ClientFrame, Result } from "../src/ipc/wire";
import type { Wire } from "../src/ipc/wire.generated";
import {
  accounts,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Setup = FixtureBuild & {
  language: "en" | "ru";
  project: typeof teamProject;
  roles: typeof roles;
  terminals: typeof terminals;
  accounts: typeof accounts;
};

type Probe = {
  arm: () => void;
  event: (
    kind: "account" | "role" | "terminal" | "usage",
    turn: number,
  ) => void;
  answer: (code?: Wire["error"]["code"]) => void;
  counts: () => { asks: number; open: number; peak: number };
  log: unknown[];
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const core = {
    build: setup.build,
    version: "0.1.0",
    instance_id: "01a254bc-f780-7000-8000-5eed00000000",
    boot: "fixture",
    state: "ready",
    started_at: new Date().toISOString(),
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
    store: { state: "ok" },
    git: { available: true, version: null },
    environment: {
      source: "inherited",
      warning: null,
      read_at: core.started_at,
    },
    projects_root: "/projects",
    control: { available: true },
  };
  const features = ["agents", "accounts", "account_plan", "control"];
  const plan: Result<"account.plan.get"> = {
    revision: 0,
    mode: "legacy",
    plan: { auto_move: false, allowed: [], overflow: [] },
    roles: setup.roles.map(({ id, title }) => ({ id, title })),
    limits: [],
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const pending: number[] = [];
  const log: unknown[] = [];
  let hold = false;
  let asks = 0;
  let peak = 0;
  let ev = 1;
  let index = 0;
  let sub = 0;
  let channel: ((message: unknown) => void) | undefined;

  function send(frame: object) {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  }

  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const publish = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
  const probe: Probe = {
    log,
    arm() {
      hold = true;
    },
    counts: () => ({ asks, open: pending.length, peak }),
    answer(code) {
      const id = pending.shift();
      if (id === undefined) throw new Error("No pending plan read");
      if (code === undefined) return reply(id, plan);
      send({
        t: "res",
        id,
        ev,
        ok: false,
        error: {
          code,
          message: "private fixture /tmp/private-fixture",
          retryable: true,
          admitted: false,
          details: {},
        },
      });
    },
    event(kind, turn) {
      const account = setup.accounts[0]!;
      const terminal = setup.terminals[0]!;
      const role = setup.roles[0]!;
      const at = new Date(
        Date.parse(core.started_at) + turn * 1000,
      ).toISOString();
      switch (kind) {
        case "account":
          publish("account.updated", {
            account: { ...account, updated_at: at },
          });
          break;
        case "role":
          publish("role.updated", { role: { ...role, updated_at: at } });
          break;
        case "terminal":
          publish("terminal.updated", {
            terminal: { ...terminal, updated_at: at },
          });
          break;
        case "usage":
          publish("usage.changed", {
            account_ids: [account.id],
            first_hour: at,
            last_hour: at,
          });
          break;
      }
    },
  };

  function answer({ id, op, args }: Extract<ClientFrame, { t: "req" }>) {
    switch (op) {
      case "core.status":
        return reply(id, status);
      case "events.subscribe":
        return reply(id, {
          sub: ++sub,
          cursor: { epoch: core.instance_id, ev },
          snapshot: {
            core: status,
            projects: [setup.project],
            terminals: setup.terminals,
            accounts: setup.accounts,
            worktrees: [],
            operations: [],
            roles: setup.roles,
          },
        });
      case "project.list":
        return reply(id, {
          root: "/projects",
          projects: [setup.project],
          creations: [],
        });
      case "account.plan.get":
        if ((args as { project_id?: string }).project_id !== setup.project.id)
          return reply(id, { ...plan, mode: "template", roles: [] });
        if (!hold) return reply(id, plan);
        asks++;
        pending.push(id);
        peak = Math.max(peak, pending.length);
        return;
      case "account.project.get":
        return reply(id, {
          settings: {
            project_id: setup.project.id,
            auto_move: false,
            allowed: [],
          },
        });
      case "account.plan.preview":
        return reply(id, {
          active: null,
          next: null,
          reason: null,
          retry_at: null,
          auto_move: false,
          skipped: [],
          limits: [],
        });
      case "role.list":
        return reply(id, { roles: setup.roles });
      case "terminal.list":
        return reply(id, { terminals: setup.terminals });
      case "control.approval.list":
        return reply(id, { approvals: [] });
      case "control.session.list":
        return reply(id, { sessions: [] });
      case "control.overage.list":
        return reply(id, { consents: [] });
      default:
        return reply(id, {});
    }
  }

  Object.assign(window, {
    ADE_PLAN_READ_PROBE: probe,
    isTauri: true,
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
            return setup.desktop;
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "core_request_problem":
            log.push(args);
            return null;
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as ClientFrame;
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features,
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t === "req") answer(frame);
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

declare global {
  interface Window {
    ADE_PLAN_READ_PROBE: Probe;
  }
}

async function open(
  page: Page,
  language: Setup["language"] = "en",
  width = 800,
) {
  await page.setViewportSize({ width, height: 900 });
  await addCoreBridge<Setup>(page, bridge, {
    language,
    project: teamProject,
    terminals: terminals.filter(
      (terminal) => terminal.project_id === teamProject.id,
    ),
    roles: roles.filter((role) => role.project_id === teamProject.id),
    accounts,
  });
  await page.goto(`/?project=${teamProject.id}&tab=overview`);
  const settings = page.getByRole("tab", {
    name: language === "ru" ? "Настройки" : "Settings",
    exact: true,
  });
  await expect(settings).toBeEnabled();
  await page.evaluate(() => window.ADE_PLAN_READ_PROBE.arm());
  await settings.click();
  const plan = page.locator("#project-account-plan");
  await expect(plan).toBeVisible();
  await expect.poll(async () => (await counts(page)).open).toBeGreaterThan(0);
  return plan;
}

const counts = (page: Page) =>
  page.evaluate(() => window.ADE_PLAN_READ_PROBE.counts());
const answer = (page: Page, code?: Wire["error"]["code"]) =>
  page.evaluate((code) => window.ADE_PLAN_READ_PROBE.answer(code), code);

test("@chromium @nightly-webkit ADE-944 slow reads coalesce team events and show an answer while events continue", async ({
  page,
}, info) => {
  const plan = await open(page);
  const burstMs = await page.evaluate(async () => {
    const start = performance.now();
    const probe = window.ADE_PLAN_READ_PROBE;
    for (let turn = 1; turn <= 68; turn++) {
      probe.event("terminal", turn);
      probe.event("role", turn);
      probe.event("usage", turn);
      probe.event("account", turn);
      await new Promise(requestAnimationFrame);
    }
    return Math.round(performance.now() - start);
  });
  const trace = {
    burstMs,
    events: 272,
    ...(await counts(page)),
    screen: await plan.innerText(),
  };
  await info.attach("slow-core-counts", {
    body: JSON.stringify(trace, null, 2),
    contentType: "application/json",
  });
  console.log(JSON.stringify(trace));
  expect(trace.screen, "waiting for a slow core must stay quiet").not.toContain(
    "Unexpected error",
  );
  expect(
    trace.peak,
    "unanswered account.plan.get requests after normal team events",
  ).toBe(1);
  await answer(page);
  await expect(
    plan.getByRole("button", { name: "Set up account plan" }),
  ).toBeVisible();
  await expect.poll(() => counts(page)).toEqual({ asks: 2, open: 1, peak: 1 });
});

test("@chromium @nightly-webkit ADE-944 a refused plan read retries with the previous answer on screen", async ({
  page,
}) => {
  const plan = await open(page);
  await answer(page);
  const edit = plan.getByRole("button", { name: "Set up account plan" });
  await expect(edit).toBeVisible();
  await page.evaluate(() => window.ADE_PLAN_READ_PROBE.event("account", 1));
  await expect.poll(() => counts(page)).toMatchObject({ asks: 2, open: 1 });
  await answer(page, "store_unavailable");
  await expect(edit).toBeVisible();
  await expect
    .poll(() => counts(page), {
      message: "a refusal schedules another read without a click",
    })
    .toMatchObject({ asks: 3, open: 1 });
  await expect(plan.getByRole("alert")).toHaveCount(0);
});

test("@chromium @nightly-webkit ADE-944 a core refusal without localized words leaves a safe window trace", async ({
  page,
}) => {
  const plan = await open(page);
  await answer(page, "response_too_large");
  await expect
    .poll(() => page.evaluate(() => window.ADE_PLAN_READ_PROBE.log), {
      message: "record a single safe line for the refusal",
    })
    .toEqual([
      {
        operation: "account.plan.get",
        kind: "untranslated_core_error",
        pending: 1,
      },
    ]);
  await expect(plan.getByRole("alert")).toHaveText(
    "The account plan is too large for the core to send.",
  );
});

test("@webkit ADE-944 account plan frames", async ({ browser }, info) => {
  test.setTimeout(150_000);
  for (const language of ["en", "ru"] as const) {
    for (const width of [800, 390, 1024, 1200, 1440]) {
      for (const state of ["retry", "refusal"] as const) {
        const page = await browser.newPage();
        try {
          const plan = await open(page, language, width);
          const edit = plan.getByRole("button", {
            name:
              language === "ru"
                ? "Настроить план аккаунтов"
                : "Set up account plan",
          });
          if (state === "retry") {
            await answer(page);
            await expect(edit).toBeVisible();
            await page.evaluate(() =>
              window.ADE_PLAN_READ_PROBE.event("account", 1),
            );
            await expect
              .poll(() => counts(page))
              .toMatchObject({ asks: 2, open: 1 });
            await answer(page, "store_unavailable");
            await expect
              .poll(() => counts(page))
              .toMatchObject({ asks: 3, open: 1 });
            await expect(edit).toBeVisible();
            await expect(plan.getByRole("alert")).toHaveCount(0);
            await expect(plan.getByRole("status")).toContainText(
              language === "ru" ? "Повторяем загрузку" : "Trying to read",
            );
          } else {
            await answer(page, "response_too_large");
            await expect(plan.getByRole("alert")).toContainText(
              language === "ru"
                ? "План аккаунтов слишком большой"
                : "The account plan is too large",
            );
          }
          await plan.evaluate((element) =>
            element.scrollIntoView({ block: "center" }),
          );
          await page.evaluate(() => document.fonts.ready);
          const overflow = await plan.evaluate(
            (element) => element.scrollWidth - element.clientWidth,
          );
          expect(
            overflow,
            `${language} ${width} ${state} horizontal overflow`,
          ).toBeLessThanOrEqual(1);
          await shot(page, {
            animations: "disabled",
            path: info.outputPath(`${language}-${width}-${state}.png`),
          });
        } finally {
          await page.close();
        }
      }
    }
  }
});
