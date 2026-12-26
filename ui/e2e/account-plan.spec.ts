import { expect, test, type Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Args, ClientFrame, Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AccountPlan,
  Common_AdapterRole,
  Common_Project,
  Common_Terminal,
  Events_account_updated,
} from "../src/ipc/wire.generated";
import {
  accounts,
  roles,
  teamProject,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Language = "ru" | "en";
type Read = Result<"account.plan.get">;
type Preview = Result<"account.plan.preview">;

const catalogs = { en, ru };
const baseAccount = accounts[0];
if (!baseAccount) throw new Error("Account fixture is missing");
function fixtureAccount(label: string, index: number): Common_Account {
  return {
    ...baseAccount!,
    id: `01a254bc-f780-7004-8004-5eed0000001${index}`,
    label,
    client: index === 0 ? "claude_code" : "codex",
    sign_in: {
      ...baseAccount!.sign_in,
      method: index === 0 ? "claude.ai" : "chatgpt",
    },
  };
}
const claude = fixtureAccount("Claude Code 1", 0);
const active = fixtureAccount("Codex 1", 1);
const next = fixtureAccount("Codex 2", 2);
const overflow = fixtureAccount("Codex 3", 3);
const extra = fixtureAccount("Codex 4", 4);

const plan: Common_AccountPlan = {
  auto_move: true,
  allowed: [claude, active, next].map((row) => ({
    account_id: row.id,
    client: row.client,
    spend_cap: null,
    limit_share_percent: 30,
    five_hour_share_percent: null,
  })),
  overflow: [
    {
      account_id: overflow.id,
      client: overflow.client,
      maximum: { window: "seven_day", max_percent: 80 },
    },
  ],
};

type Setup = FixtureBuild & {
  language: Language;
  project: Common_Project;
  accounts: Common_Account[];
  roles: Common_AdapterRole[];
  terminal: Common_Terminal;
  initial: Read;
  preview: Preview;
  collide: boolean;
  holdEditedPreview?: boolean;
  reviewerSignedOutAccount?: string;
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const at = new Date().toISOString();
  const epoch = "01a254bc-f780-7008-8006-5eed00000001";
  const core = {
    build: setup.build,
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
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
    environment: { source: "inherited", warning: null, read_at: at },
    projects_root: "/projects",
  };
  let plan = setup.initial;
  let template: Read = {
    revision: 0,
    mode: "template",
    plan: null,
    roles: [],
    limits: [],
  };
  let collide = setup.collide;
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let eventSequence = 1;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();

  function send(frame: object) {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  }

  if (setup.holdEditedPreview) {
    document.addEventListener(
      "update-preview-account",
      () => {
        // The last fixture account is outside the plan, so its label does not
        // change the text or layout of the preview being measured.
        const accountIndex = setup.accounts.length - 1;
        const account = {
          ...setup.accounts[accountIndex]!,
          label: "Codex 4 updated",
        };
        setup.accounts[accountIndex] = account;
        send({
          t: "evt",
          sub: 1,
          ev: ++eventSequence,
          name: "account.updated",
          data: { account },
        } satisfies Events_account_updated);
      },
      { once: true },
    );
  }

  function answer(frame: Extract<ClientFrame, { t: "req" }>) {
    const { id, op } = frame;
    const result = (value: object) =>
      send({ t: "res", id, ev: eventSequence, ok: true, result: value });
    switch (op) {
      case "core.status":
        return result(status);
      case "events.subscribe":
        return result({
          sub: 1,
          cursor: { epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: [setup.project],
            accounts: setup.accounts,
            operations: [],
            terminals: [setup.terminal],
            worktrees: [],
            roles: setup.roles,
          },
        });
      case "project.list":
        return result({ root: "/projects", projects: [setup.project] });
      case "account.list":
        return result({ accounts: setup.accounts });
      case "terminal.list":
        return result({ terminals: [setup.terminal] });
      case "role.list":
        return result({ roles: setup.roles });
      case "account.detect":
        return result({ clients: [], candidates: [] });
      case "account.project.get":
        return result({
          settings: {
            project_id: setup.project.id,
            allowed: [],
            auto_move: true,
          },
        });
      case "account.plan.get":
        return result(
          (frame.args as Args<"account.plan.get">).project_id ? plan : template,
        );
      case "account.plan.preview": {
        const args = frame.args as Args<"account.plan.preview">;
        if (
          setup.holdEditedPreview &&
          args.plan?.allowed.some((row) => row.limit_share_percent === 35) &&
          setup.preview.next
        ) {
          const next = {
            ...setup.preview.next,
            model: eventSequence === 1 ? "gpt-5.6-outdated" : "gpt-5.6-updated",
          };
          document.addEventListener(
            "release-edited-preview",
            () => result({ ...setup.preview, next }),
            { once: true },
          );
          document.documentElement.dataset.editedPreview =
            eventSequence === 1 ? "held" : "held-after-account-update";
          return;
        }
        return result(
          args.role_id === setup.roles[0]?.id
            ? setup.preview
            : {
                ...setup.preview,
                next: null,
                active: null,
                outcome: null,
                reason: setup.reviewerSignedOutAccount
                  ? "signed_out"
                  : "billing_unverified",
                skipped: setup.reviewerSignedOutAccount
                  ? [
                      {
                        account_id: setup.reviewerSignedOutAccount,
                        reason: "signed_out",
                      },
                    ]
                  : [],
              },
        );
      }
      case "account.plan.set": {
        const args = frame.args as Args<"account.plan.set">;
        const current = args.project_id ? plan : template;
        if (collide && args.project_id) {
          collide = false;
          plan = { ...plan, revision: plan.revision + 1 };
        }
        const stored = args.project_id ? plan : template;
        if (stored.revision !== args.revision)
          return send({
            t: "res",
            id,
            ev: 1,
            ok: false,
            error: {
              code: "conflict",
              message: "Conflict",
              retryable: true,
              admitted: false,
              details: {
                reason: "account_plan_changed",
                revision: stored.revision,
              },
            },
          });
        const saved = {
          ...current,
          revision: current.revision + 1,
          plan: args.plan,
        };
        if (args.project_id) plan = saved;
        else template = saved;
        return result(saved);
      }
      default:
        return result({});
    }
  }

  Object.assign(window, {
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
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as ClientFrame;
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["accounts", "account_plan", "agents"],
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

async function open(
  page: Page,
  language: Language,
  path: string,
  options: {
    collide?: boolean;
    reviewerSignedOut?: boolean;
    holdEditedPreview?: boolean;
    /** The only other account of the plan is on hold until this moment. */
    heldUntil?: string;
  } = {},
) {
  const source = terminals[0];
  const agent = source?.agent;
  if (!source || !agent) throw new Error("The role fixture has no agent");
  const terminal: Common_Terminal = {
    ...source,
    state: "running",
    generation: 2,
    title: "Worker 1",
    accounts: [
      { client: "codex", account_id: active.id, resolved_by: "explicit" },
    ],
    agent: {
      ...agent,
      client: "codex",
      model: "gpt-5.6",
      state: "waiting_input",
      session: {
        ...agent.session,
        client: "codex",
        verification: "verified",
        resumable: true,
      },
    },
  };
  const worker = roles.find((role) => role.id === agent.role_id);
  const reviewer = roles.find(
    (role) => role.project_id === teamProject.id && role.id !== agent.role_id,
  );
  if (!worker || !reviewer) throw new Error("Role fixtures are missing");
  const team = [
    { ...worker, title: "Worker 1" },
    { ...reviewer, title: "Reviewer 1" },
  ];
  const observed: Read["limits"] = [
    {
      account_id: active.id,
      gates: [
        {
          kind: "project_share",
          limit_percent: 30,
          gate: {
            state: "under",
            percent: 24,
            window: "seven_day",
            resets_at: null,
          },
          vendor_percent: 61,
        },
      ],
    },
  ];
  await addCoreBridge<Setup>(page, bridge, {
    language,
    project: teamProject,
    terminal,
    roles: team,
    accounts: [
      options.reviewerSignedOut
        ? { ...claude, sign_in: { ...claude.sign_in, state: "signed_out" } }
        : claude,
      {
        ...active,
        limits: {
          read_at: new Date().toISOString(),
          source: "codex_app_server",
          verdict: "room",
          windows: [
            {
              name: "five_hour",
              used_percent: 10,
              resets_at: null,
              window_minutes: 300,
              reached: false,
            },
          ],
        },
      },
      next,
      overflow,
      extra,
    ],
    collide: options.collide ?? false,
    holdEditedPreview: options.holdEditedPreview,
    reviewerSignedOutAccount: options.reviewerSignedOut ? claude.id : undefined,
    initial: {
      revision: 1,
      mode: "managed",
      plan,
      roles: team.map(({ id, title }) => ({ id, title })),
      limits: observed,
    },
    preview: {
      active: { account_id: active.id, client: active.client },
      next: options.heldUntil
        ? null
        : {
            account_id: next.id,
            client: next.client,
            model: "gpt-5.6",
            transition: "resume",
          },
      reason: options.heldUntil ? "account_held" : null,
      retry_at: options.heldUntil ?? null,
      limits: observed,
      auto_move: true,
      skipped: [],
      outcome: {
        id: "01a254bc-f780-7004-8004-5eed00000040",
        from_account_id: next.id,
        to_account_id: active.id,
        transition: "resume",
        done: true,
        share_percent: 30,
        failure: null,
      },
    },
  });
  await page.goto(path);
}

const projectSettings = `/?project=${teamProject.id}&tab=settings`;

test("@webkit the account plan names the program that can resume the session", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 960 });
  await open(page, "en", projectSettings);
  const preview = page.locator(".account-plan-preview");
  await expect(preview.locator(".account-plan-status")).toContainText(
    "The session continues if Codex verifies the move",
  );
  await expect(
    page.getByRole("heading", {
      name: teamProject.name,
      level: 2,
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    page.getByText("Could not load projects.", { exact: true }),
  ).toHaveCount(0);
  await preview.locator("summary").click();
  await expect(
    preview.getByText(/The session continues if Codex verifies the move/),
  ).toBeVisible();
});

for (const language of ["ru", "en"] as const) {
  const text = catalogs[language].accounts.plan;
  for (const width of [390, 1024, 1200, 1440]) {
    test(`Account plan editor and template, ${language} ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await open(page, language, projectSettings);
      const editor = page.locator(".account-plan");
      const account = (id: string) =>
        editor.locator(`[data-account-id="${id}"]`);
      await expect(
        account(active.id).getByText(text.current, { exact: true }),
      ).toBeVisible();
      await expect(
        account(next.id).getByText(text.next, { exact: true }),
      ).toBeVisible();
      await expect(account(claude.id)).toContainText(text.skipped("Codex"));
      await editor.getByRole("button", { name: text.edit }).click();
      if (width === 1440) {
        const actions = account(active.id).locator(".account-plan-actions");
        for (const name of [text.up, text.down, text.remove]) {
          const button = actions.getByRole("button", { name, exact: true });
          await expect(button.locator("svg")).toBeVisible();
        }
      }
      await expect(
        account(active.id).locator(".account-plan-usage"),
      ).toContainText(
        language === "ru" ? "На этом проекте (неделя)" : "This project (week)",
      );
      const unlimited = account(active.id)
        .getByLabel(text.unlimited, { exact: true })
        .first();
      await expect(unlimited).toBeVisible();
      await unlimited.check();
      await expect(
        account(active.id).getByRole("spinbutton", { name: text.weekly }),
      ).toBeDisabled();
      await unlimited.uncheck();

      if (width >= 1024) await expect(page.locator("#projects")).toBeVisible();
      if (width >= 1200) await expect(page.locator(".sections")).toBeVisible();
      await editor
        .locator("h4")
        .evaluate((element) => element.scrollIntoView({ block: "start" }));
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBe(width);
      const capture = (name: string) =>
        shot(page, {
          path: info.outputPath(
            `${info.project.name}-account-plan-${name}-${language}-${width}.png`,
          ),
          animations: "disabled",
          fullPage: width === 390,
        });
      await expect(editor.locator("select")).toHaveCount(0);
      await capture("project");
      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        await expect(page.locator("dialog.drawer[open]")).toBeVisible();
        await capture("project-rail");
        await page.keyboard.press("Escape");
      }
      await editor.locator(".account-plan-preview summary").click();
      await expect(editor.locator(".account-plan-preview")).toContainText(
        text.ranking,
      );
      await editor
        .locator(".account-plan-preview")
        .evaluate((element) => element.scrollIntoView({ block: "center" }));
      await capture("preview");
      await page.goto("/?section=settings&settings=accounts");
      await expect(
        editor.getByRole("heading", { name: text.template }),
      ).toBeVisible();
      await editor.getByRole("button", { name: text.edit }).click();
      const primary = editor.getByRole("region", { name: text.primary });
      await primary.getByRole("combobox", { name: text.account }).click();
      await page.getByRole("option", { name: /Codex 1/ }).click();
      await primary
        .getByRole("button", { name: text.add, exact: true })
        .click();
      await editor.getByRole("button", { name: text.save }).click();
      await expect(account(active.id)).toBeVisible();
      await expect(editor.getByText(text.preview)).toHaveCount(0);
      await editor
        .locator("h4")
        .evaluate((element) => element.scrollIntoView({ block: "start" }));
      await capture("template");
      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        await expect(page.locator("dialog.drawer[open]")).toBeVisible();
        await capture("template-rail");
      }
    });
  }
}

for (const language of ["ru", "en"] as const) {
  const text = catalogs[language];
  for (const width of [390, 1440]) {
    test(`The plan names the hold that keeps the next account out, ${language} ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await open(page, language, projectSettings, {
        heldUntil: new Date(Date.now() + 3_600_000).toISOString(),
      });
      const editor = page.locator(".account-plan");
      await editor
        .getByRole("button", { name: text.accounts.plan.edit })
        .click();
      const preview = editor.locator(".account-plan-preview");
      await preview.locator("summary").click();
      const blocked = preview.getByRole("status").filter({
        hasText: text.accounts.plan.held,
      });
      await expect(blocked.first()).toContainText(
        language === "ru" ? /До .*\d/ : /Until .*\d/,
      );
      await expect(
        blocked
          .first()
          .getByRole("link", { name: text.core.pickPolicy.lift, exact: true }),
      ).toHaveAttribute("href", /settings=pick_policy/);
      await blocked.first().scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`ade-489-plan-${language}-${width}.png`),
        animations: "disabled",
      });
    });
  }
}

test("An edited share keeps the previous preview rows in place until the reply", async ({
  page,
}) => {
  const text = catalogs.en.accounts.plan;
  await page.setViewportSize({ width: 1440, height: 960 });
  await open(page, "en", projectSettings, { holdEditedPreview: true });
  const editor = page.locator(".account-plan");
  await editor.getByRole("button", { name: text.edit }).click();
  const preview = editor.locator(".account-plan-preview");
  await preview.locator("summary").click();
  const rows = preview.locator(".account-plan-status p");
  await expect(rows).toHaveCount(2);
  await expect(rows.last()).toContainText("GPT-5.6");
  await page.evaluate(() => document.fonts.ready);
  const readRows = () =>
    rows.evaluateAll((elements) =>
      elements.map((element) => ({
        text: element.textContent,
        top:
          element.getBoundingClientRect().top -
          element.closest(".account-plan")!.getBoundingClientRect().top,
      })),
    );
  const previous = await readRows();

  await editor
    .locator(`[data-account-id="${active.id}"]`)
    .getByRole("spinbutton", { name: text.weekly })
    .fill("35");
  await expect(page.locator("html")).toHaveAttribute(
    "data-edited-preview",
    "held",
  );
  expect(await readRows()).toEqual(previous);

  await page.evaluate(async () => {
    document.dispatchEvent(new Event("update-preview-account"));
    await new Promise(requestAnimationFrame);
    document.dispatchEvent(new Event("release-edited-preview"));
  });
  await expect(page.locator("html")).toHaveAttribute(
    "data-edited-preview",
    "held-after-account-update",
  );
  expect(await readRows()).toEqual(previous);
  await expect(preview.getByText("gpt-5.6-outdated")).toHaveCount(0);

  await page.evaluate(() => {
    document.dispatchEvent(new Event("release-edited-preview"));
  });
  await expect(rows.last()).toContainText("gpt-5.6-updated");
});

function observePrimaryDrag(page: Page) {
  const { primary, current, next: nextBadge } = en.accounts.plan;
  return page.evaluateHandle(
    ({ primary, current, nextBadge, fixtureIds, source, target }) => {
      const selector = `#project-account-plan .account-plan-list[aria-label="${CSS.escape(primary)}"] > ol`;
      const list = () => document.querySelector(selector);
      const identities = new WeakMap<Element, number>();
      const statuses = new WeakMap<
        Element,
        { text: string; revision: number }
      >();
      let nextIdentity = 0;
      function identity(element: Element | null) {
        if (!element) return null;
        const id = identities.get(element) ?? ++nextIdentity;
        identities.set(element, id);
        return id;
      }
      function account(row: Element | null) {
        const id = row?.getAttribute("data-account-id");
        return id && fixtureIds.includes(id) ? id : null;
      }
      function statusRevision(status: Element | null) {
        if (!status) return null;
        const text = status.textContent ?? "";
        const previous = statuses.get(status);
        if (previous?.text === text) return previous.revision;
        const revision = ++nextIdentity;
        statuses.set(status, { text, revision });
        return revision;
      }
      const grip = (row: Element | null) =>
        row?.querySelector(".account-plan-grip") ?? null;
      function rendered() {
        const element = list();
        return {
          list: identity(element),
          rows: Array.from(element?.children ?? [], (row) => {
            const badges = Array.from(
              row.querySelectorAll(
                ":scope > .account-plan-row-head > .ov-badge",
              ),
              (badge) => badge.textContent,
            );
            return {
              account: account(row),
              row: identity(row),
              grip: identity(grip(row)),
              current: badges.includes(current),
              next: badges.includes(nextBadge),
              statusRevision: statusRevision(
                row.querySelector(":scope > p.muted"),
              ),
            };
          }),
        };
      }

      let sequence = 0;
      const stamp = () => ({ sequence: ++sequence, at: performance.now() });
      function retain<T>(records: T[], record: T, limit: number) {
        // Keep the first samples and the latest sample in each phase.
        if (records.length < limit) records.push(record);
        else records[limit - 1] = record;
      }
      function sample(event: MouseEvent, eventId: number) {
        const element = event.target instanceof Element ? event.target : null;
        const row =
          element?.closest("#project-account-plan li[data-account-id]") ?? null;
        const rowList = row?.parentElement ?? null;
        const primaryList = list();
        const order = Array.from(primaryList?.children ?? [], account);
        return {
          ...stamp(),
          eventId,
          xy: [event.clientX, event.clientY],
          target: identity(element),
          account: account(row),
          row: identity(row),
          grip: identity(grip(row)),
          rowList: identity(rowList),
          list: identity(primaryList),
          rowIndex:
            rowList && row ? Array.from(rowList.children).indexOf(row) : -1,
          sourceIndex: order.indexOf(source),
          targetIndex: order.indexOf(target),
          order,
          defaultPrevented: event.defaultPrevented,
          cancelable: event.cancelable,
        };
      }

      const initial = { ...stamp(), state: rendered() };
      let previous = JSON.stringify(initial.state);
      const changes: (typeof initial)[] = [];
      let changesSeen = 0;
      function recordChange() {
        const state = rendered();
        const key = JSON.stringify(state);
        if (key !== previous) {
          previous = key;
          changesSeen++;
          retain(changes, { ...stamp(), state }, 16);
        }
        return state;
      }
      const observer = new MutationObserver(recordChange);
      const listeners = new AbortController();
      const types = [
        "pointerdown",
        "pointercancel",
        "dragstart",
        "dragenter",
        "dragover",
        "dragleave",
        "drop",
        "dragend",
      ] as const;
      let nextEvent = 0;
      try {
        observer.observe(document.body, {
          subtree: true,
          childList: true,
          characterData: true,
          attributes: true,
          attributeFilter: ["aria-label", "data-account-id", "draggable"],
        });
        const phases = types.map((type) => {
          const eventIds = new WeakMap<Event, number>();
          let paired = 0;
          const read = [true, false].map((capture) => {
            const records: ReturnType<typeof sample>[] = [];
            let seen = 0;
            window.addEventListener(
              type,
              (event) => {
                seen++;
                let id = eventIds.get(event);
                if (capture || id === undefined) {
                  id = ++nextEvent;
                  if (capture) eventIds.set(event, id);
                } else {
                  paired++;
                }
                retain(records, sample(event, id), 8);
              },
              { capture, passive: true, signal: listeners.signal },
            );
            return () => ({
              phase: capture ? "capture" : "bubble",
              seen,
              lost: seen - records.length,
              unmatched: seen - paired,
              records,
            });
          });
          return () => ({ type, phases: read.map((phase) => phase()) });
        });
        return (collect: boolean) => {
          try {
            if (!collect) return;
            let final: typeof initial | null = null;
            try {
              observer.takeRecords();
              const state = recordChange();
              final = { ...stamp(), state };
            } catch {
              // Retain the event records even if the final DOM snapshot fails.
            }
            return {
              collection: final ? "drained" : "partial",
              source,
              target,
              initial,
              events: phases.map((read) => read()),
              changes,
              changesLost: changesSeen - changes.length,
              final,
            };
          } finally {
            observer.disconnect();
            listeners.abort();
          }
        };
      } catch (error) {
        observer.disconnect();
        listeners.abort();
        throw error;
      }
    },
    {
      primary,
      current,
      nextBadge,
      source: next.id,
      target: active.id,
      fixtureIds: [claude.id, active.id, next.id, overflow.id, extra.id],
    },
  );
}

test("Keyboard and drag reorder, addition, removal and revision conflict", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 1440, height: 960 });
  await open(page, "en", projectSettings, { collide: true });
  const text = en.accounts.plan;
  const editor = page.locator(".account-plan");
  const primary = editor.getByRole("region", { name: text.primary });
  const row = (id: string) => primary.locator(`[data-account-id="${id}"]`);
  await editor.getByRole("button", { name: text.edit }).click();
  const up = row(active.id).getByRole("button", { name: text.up, exact: true });
  const trace = await observePrimaryDrag(page).catch(() => null);
  let failed = true;
  try {
    await up.focus();
    await page.keyboard.press("Enter");
    await expect(primary.locator("li").first()).toHaveAttribute(
      "data-account-id",
      active.id,
    );
    const dropTarget = row(active.id);
    await primary
      .locator("ol")
      .evaluate((list) => list.scrollIntoView({ block: "center" }));
    await expect(row(next.id).locator("[draggable]")).toBeInViewport({
      ratio: 1,
    });
    await expect(dropTarget).toBeInViewport({ ratio: 1 });
    await row(next.id).locator("[draggable]").hover();
    await page.mouse.down();
    // The first move can start the drag. Move again to deliver dragover.
    await dropTarget.hover();
    await dropTarget.hover();
    await page.mouse.up();
    await expect(primary.locator("li").first()).toHaveAttribute(
      "data-account-id",
      next.id,
    );
    failed = false;
  } finally {
    const evidence = await trace
      ?.evaluate((stop, collect) => stop(collect), failed)
      .catch(() => null);
    await trace?.dispose().catch(() => {});
    if (failed) {
      try {
        await writeFile(
          testInfo.outputPath("ade-319-drag.json"),
          JSON.stringify(evidence ?? { collection: "unavailable" }),
        );
      } catch {
        // Keep the original gesture or assertion failure.
      }
    }
  }
  await primary.getByRole("combobox", { name: text.account }).click();
  await page.getByRole("option", { name: /Codex 4/ }).click();
  await primary.getByRole("button", { name: text.add, exact: true }).click();
  await expect(row(extra.id)).toBeVisible();
  await row(claude.id)
    .getByRole("button", { name: text.remove, exact: true })
    .click();
  await expect(row(claude.id)).toHaveCount(0);
  await editor.getByRole("button", { name: text.save }).click();
  await expect(editor.getByRole("alert")).toContainText(text.conflict);
  await expect(row(extra.id)).toBeVisible();
  await editor.getByRole("button", { name: text.reload }).click();
  await expect(row(claude.id)).toBeVisible();
  await expect(row(extra.id)).toHaveCount(0);
});

// ADE-715: at its limit, a Claude Code agent keeps its own session.
for (const [language, line] of [
  [
    "ru",
    "Если агент Claude Code упирается в лимит посреди работы, он остаётся в Claude Code и ждёт сброса лимита или свободного аккаунта Claude.",
  ],
  [
    "en",
    "If a Claude Code agent hits its account limit mid-task, it stays in Claude Code and waits for the reset or an available Claude account.",
  ],
] as const)
  for (const width of [390, 1440])
    test(`A plan with Claude and another client says who keeps its client, ${language} ${width}`, async ({
      page,
    }, info) => {
      const text = catalogs[language].accounts.plan;
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await open(page, language, projectSettings);
      const editor = page.locator(".account-plan");
      const said = editor.getByText(line, { exact: true });
      await expect(said).toBeVisible();
      await editor
        .locator("h4")
        .evaluate((element) => element.scrollIntoView({ block: "start" }));
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(page, {
        path: info.outputPath(`ade-715-plan-${language}-${width}.png`),
        animations: "disabled",
      });
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      if (width !== 1440) return;
      await editor.getByRole("button", { name: text.edit }).click();
      await editor
        .locator(`[data-account-id="${claude.id}"]`)
        .getByRole("button", { name: text.remove, exact: true })
        .click();
      await expect(said).toHaveCount(0);
    });

test("Phone row menu and named blocked role", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "ru", projectSettings);
  const text = ru.accounts.plan;
  const editor = page.locator(".account-plan");
  await editor.getByRole("button", { name: text.edit }).click();
  const row = editor.locator(`[data-account-id="${active.id}"]`);
  await expect(row.locator(".account-plan-actions")).toBeHidden();
  await row.getByRole("button", { name: `${text.actions} · Codex 1` }).click();
  for (const name of [text.up, text.down, text.remove])
    await expect(row.getByRole("button", { name, exact: true })).toBeVisible();
  await row.getByRole("button", { name: text.up, exact: true }).press("Enter");
  await expect(editor.locator(".account-plan-row").first()).toHaveAttribute(
    "data-account-id",
    active.id,
  );
  await editor.locator(".account-plan-preview summary").click();
  await expect(
    editor.getByRole("combobox", { name: text.preview }),
  ).toContainText("Исполнитель 1");
  await editor.getByRole("combobox", { name: text.preview }).click();
  await page.getByRole("option", { name: "Reviewer 1" }).click();
  await expect(
    editor.getByText(text.blocked("Reviewer 1", text.billing)),
  ).toBeVisible();
});

test(
  "The role's header shows a recorded switch once, beside the dialogue too",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 960 });
    await open(
      page,
      "en",
      `/?project=${teamProject.id}&tab=terminals&terminal=${workerTerminal}`,
    );
    const line = en.accounts.plan.switchedShare("Codex 1", "Codex 2", 30);
    const inHeader = page
      .locator(".role-tab-header")
      .getByText(line, { exact: true });
    await expect(inHeader).toBeVisible();
    const dialogue = page.locator(".role-view-dialogue");
    if (!(await dialogue.isVisible()))
      await page.locator(".role-tab-dialog").click();
    await expect(dialogue).toBeVisible();
    await expect(inHeader).toBeVisible();
    await expect(page.getByText(line, { exact: true })).toHaveCount(1);
  },
);

test("Five-hour controls and the blocked account sign-in link", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 960 });
  await open(page, "ru", projectSettings, { reviewerSignedOut: true });
  const text = ru.accounts.plan;
  const editor = page.locator(".account-plan");
  await editor.getByRole("button", { name: text.edit }).click();
  const supported = editor.locator(`[data-account-id="${active.id}"]`);
  await supported.getByText(text.advanced, { exact: true }).click();
  await expect(
    supported.getByRole("spinbutton", { name: text.short }),
  ).toBeVisible();
  const unsupported = editor.locator(`[data-account-id="${next.id}"]`);
  await expect(
    unsupported.getByText(text.advanced, { exact: true }),
  ).toHaveCount(0);

  await editor.locator(".account-plan-preview summary").click();
  await editor.getByRole("combobox", { name: text.preview }).click();
  await page.getByRole("option", { name: "Reviewer 1" }).click();
  const signIn = editor.getByRole("link", { name: text.signIn });
  await expect(signIn).toBeVisible();
  await signIn.click();
  const target = page.locator(`#account-${claude.id}`);
  await expect(target).toBeFocused();
  await expect(
    target.getByRole("button", { name: ru.accounts.signInButton, exact: true }),
  ).toBeVisible();
});

// ADE-512: the plan's time and fields are those of the other forms.
for (const language of ["ru", "en"] as const) {
  const text = catalogs[language].accounts.plan;
  for (const width of [390, 1024, 1200, 1440])
    test(`The plan's time and fields look like the other forms, ${language} ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await open(page, language, projectSettings, {
        heldUntil: new Date(2030, 11, 24, 6, 17).toISOString(),
      });
      const editor = page.locator(".account-plan");
      await editor.getByRole("button", { name: text.edit }).click();
      const row = editor.locator(`[data-account-id="${active.id}"]`);
      const unlimited = row.getByLabel(text.unlimited, { exact: true }).first();
      await unlimited.uncheck();
      const percent = row.getByRole("spinbutton", { name: text.weekly });
      await percent.fill("100");
      expect((await percent.boundingBox())!.height).toBeGreaterThanOrEqual(44);
      expect((await unlimited.boundingBox())!.width).toBe(20);
      expect(
        await percent.evaluate((node) => node.scrollWidth - node.clientWidth),
      ).toBeLessThanOrEqual(0);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await editor
        .locator("h4")
        .evaluate((node) => node.scrollIntoView({ block: "start" }));
      const capture = (name: string) =>
        shot(page, {
          path: info.outputPath(
            `ade-512-plan-${name}-${language}-${width}.png`,
          ),
          animations: "disabled",
        });
      await capture("fields");
      const preview = editor.locator(".account-plan-preview");
      await preview.locator("summary").click();
      const blocked = preview.getByRole("status").filter({
        hasText: text.held,
      });
      await expect(blocked.first()).toContainText(
        language === "ru" ? "До 24 дек., 06:17" : "Until Dec 24, 06:17",
      );
      await blocked.first().scrollIntoViewIfNeeded();
      await capture("time");
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
    });
}
