import { expect, test, type Locator, type Page } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  ProfileRecoveryRegistration,
  ProfileRecoveryReview,
} from "../src/data/projects-source";
import type {
  Common_Account,
  Common_AdapterHandoverPackPreview,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const id = (suffix: number) =>
  `01a254bc-f780-7000-8000-${String(suffix).padStart(12, "0")}`;
const projectId = id(1);
const terminalId = id(2);
const roleId = id(3);
const accountId = id(4);
const alternateId = id(5);
const freshId = id(6);
const epoch = id(7);
const deviceId = id(8);
const at = "2026-12-10T04:00:00.000Z";
const expires = "2026-12-10T04:05:00.000Z";
const model = "fixture-custom-model";
const effort = "fixture-custom-effort";
const note = "Keep the handover draft.";
const alternateLabel = "Other Codex";
const freshLabel = "New Codex registration";

const project: Common_Project = {
  id: projectId,
  key: "fixture",
  name: "Fixture project",
  path: "/projects/fixture",
  canonical_path: "/projects/fixture",
  common_dir: "/projects/fixture/.git",
  default_branch: "main",
  agent_mode: "single",
  state: "ok",
  summary: {
    worktrees: {
      total: 0,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 1 },
  },
  added_at: at,
};
const account: Common_Account = {
  id: accountId,
  client: "codex",
  label: "Original Codex",
  kind: "subscription",
  overage: "none",
  limit_ceiling_percent: 90,
  home: {
    path: "/profiles/original",
    canonical_path: "/profiles/original",
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "signed_in",
    source: "vendor_status",
    method: "chatgpt",
    checked_at: at,
    identity: null,
    plan: null,
    expires_at: null,
  },
  limits: null,
  projection: "none",
  created_at: at,
  updated_at: at,
};
const terminal: Common_Terminal = {
  id: terminalId,
  project_id: projectId,
  worktree_id: null,
  cwd: project.path,
  shell: { program: "/usr/bin/codex", args: [] },
  title: "Fixture agent",
  title_user: "Fixture agent",
  title_program: null,
  size: { cols: 80, rows: 24 },
  state: "running",
  generation: 1,
  process: null,
  exit: null,
  survivors: "none",
  output_epoch: epoch,
  seq_head: 0,
  attached: 0,
  position: 0,
  created_at: at,
  accounts: [{ client: "codex", account_id: accountId, resolved_by: "role" }],
  agent: {
    role_id: roleId,
    client: "codex",
    session_mode: "new",
    model: "fixture-original-model",
    effort: "high",
    state: "waiting_input",
    state_since: at,
    idle_confirmed_at: at,
    session: {
      client: "codex",
      id: id(9),
      bound_by: "launch",
      verification: "verified",
      resumable: true,
    },
    last_error: null,
    limit: null,
    usage: {
      input_tokens: 11200,
      output_tokens: 1300,
      cache_read_tokens: 0,
      cache_write_tokens: 0,
      reasoning_tokens: null,
    },
    notes: [],
  },
};

type Request = {
  t: "req";
  id: number;
  op: string;
  args: Record<string, unknown>;
  op_id?: string;
};

type FixtureWindow = Window & {
  profileFixtureRequest?: (text: string) => Promise<void>;
  profileFixtureDeliver?: (frame: object) => void;
};

function desktopBridge({ desktop }: FixtureBuild) {
  const bridge: FixtureWindow = window;
  const callbacks = new Map<number, (message: unknown) => void>();
  let index = 0;
  let channel: ((message: unknown) => void) | undefined;
  bridge.profileFixtureDeliver = (frame) => {
    const payload = new TextEncoder().encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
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
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "core_send":
            await bridge.profileFixtureRequest?.(
              new TextDecoder().decode((args as Uint8Array).subarray(1)),
            );
            return null;
          case "desktop_build":
            return desktop;
          case "list_repositories":
            return [];
          default:
            return null;
        }
      },
    },
  });
}

const readOps = [
  "core.status",
  "events.subscribe",
  "terminal.list",
  "role.list",
  "worktree.list",
  "account.list",
  "account.resolve",
  "account.project.get",
  "account.model_options",
  "agent.handover_pack",
];
const profileOps = [
  "account.profile.review",
  "account.profile.cancel",
  "account.profile.confirm",
];

async function fixture(
  page: Page,
  options: {
    phone?: boolean;
    implicit?: boolean;
    compatible?: boolean;
    fault?: string;
    holdReview?: boolean;
    holdConfirm?: boolean;
    confirmError?: "conflict" | "timeout";
  } = {},
) {
  const accountRows = [
    { ...account },
    {
      ...account,
      id: alternateId,
      label: alternateLabel,
      is_default: false,
      home: {
        ...account.home,
        path: "/profiles/other",
        canonical_path: "/profiles/other",
      },
    },
  ];
  const current = {
    ...terminal,
    accounts: options.implicit ? [] : terminal.accounts,
  };
  let fault = options.fault;
  let ev = 1;
  let reviewNumber = 0;
  let reviewed: ProfileRecoveryReview | undefined;
  let negotiated: string[] = [];
  let heldConfirmation: (() => Promise<void>) | undefined;
  let registered = false;
  let deliver: (frame: object) => Promise<void> = (frame) =>
    page.evaluate(
      (frame) => (window as FixtureWindow).profileFixtureDeliver?.(frame),
      frame,
    );
  const requests: Request[] = [];
  const heldReviews: (() => Promise<void>)[] = [];
  const core = {
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
    build: "0.1.0",
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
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
      schema_version: 4,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const role = {
    id: roleId,
    project_id: projectId,
    key: "agent",
    title: terminal.title,
    client: "codex",
    model: terminal.agent?.model,
    effort: terminal.agent?.effort,
    worktree_id: null,
    terminal_id: terminalId,
    session: terminal.agent?.session,
    history: [],
    state: terminal.agent?.state,
    created_at: at,
    updated_at: at,
    removed_at: null,
  };
  const preview: Common_AdapterHandoverPackPreview = {
    estimate: true,
    resume: {
      available: true,
      via: "relaunch",
      reasons: [],
      checked: [],
      deferred: [],
    },
    note: { possible_after_wait: false, eligible_now: true },
    confirm_default: false,
    parts: [
      { kind: "header", state: "included", file: "README.md", bytes: 40 },
    ],
  };

  async function receive(text: string) {
    const frame = JSON.parse(text) as
      Request | { t: "hello"; features: string[]; auth?: { scheme: string } };
    if (frame.t === "hello") {
      const offered = [
        "agents",
        "accounts",
        "account_model_catalog",
        "account_profile_status",
      ];
      if (!options.phone && options.compatible !== false)
        offered.push("account_profile_recovery");
      if (options.phone) expect(frame.auth?.scheme).toBe("phone-session");
      negotiated = offered.filter((feature) =>
        frame.features.includes(feature),
      );
      await deliver({
        t: "welcome",
        protocol: 1,
        core,
        features: negotiated,
        limits,
        principal: options.phone
          ? { kind: "phone", via: "phone-session", device_id: deviceId }
          : { kind: "owner", via: "peer" },
        grants: [
          {
            ops: options.phone ? readOps : ["*"],
            scope: { kind: "all" },
          },
        ],
      });
      return;
    }
    if (frame.t !== "req") return;
    requests.push(frame);
    const reply = (result: object) =>
      deliver({ t: "res", id: frame.id, ev, ok: true, result });
    const refuse = (code: string, admitted = false) =>
      deliver({
        t: "res",
        id: frame.id,
        ev,
        ok: false,
        error: { code, message: code, details: {}, admitted, retryable: false },
      });
    const selected = accountRows.find((row) =>
      frame.args.account_id ? row.id === frame.args.account_id : row.is_default,
    );
    if (
      profileOps.includes(frame.op) &&
      !negotiated.includes("account_profile_recovery")
    ) {
      await refuse(options.phone ? "permission_denied" : "unknown_op");
      return;
    }
    switch (frame.op) {
      case "core.status":
        await reply(status);
        break;
      case "events.subscribe":
        await reply({
          sub: 1,
          cursor: { epoch, ev },
          snapshot: {
            core: status,
            projects: [project],
            terminals: [current],
            worktrees: [],
            operations: [],
            accounts: accountRows,
          },
        });
        break;
      case "terminal.list":
        await reply({ terminals: [current] });
        break;
      case "role.list":
        await reply({ roles: [role] });
        break;
      case "worktree.list":
        await reply({ worktrees: [] });
        break;
      case "account.list":
        await reply({ accounts: accountRows });
        break;
      case "account.resolve":
        if (frame.args.client !== "codex" || !selected)
          await refuse("no_account");
        else
          await reply({
            binding: {
              client: "codex",
              account_id: selected.id,
              resolved_by: "client_default",
            },
            account: selected,
          });
        break;
      case "account.project.get":
        await reply({
          settings: { project_id: projectId, auto_move: false, allowed: [] },
        });
        break;
      case "account.model_options": {
        const error =
          selected?.id === accountId && fault
            ? fault.startsWith("profile_") &&
              !negotiated.includes("account_profile_status")
              ? "auth_required"
              : fault
            : undefined;
        const available = selected && !error;
        const availableModel =
          selected?.id === alternateId
            ? "fixture-other-model"
            : "fixture-original-model";
        await reply({
          default_model: available ? availableModel : null,
          models: available
            ? [
                {
                  id: availableModel,
                  output_micros_per_mtok: null,
                  efforts: null,
                },
              ]
            : [],
          efforts: available ? ["high", effort] : [],
          catalog: {
            account_id: selected?.id ?? null,
            account_kind: selected ? "subscription" : null,
            source: available ? "vendor_cache" : null,
            fetched_at: null,
            stale_at: null,
            published_on: null,
            refreshable: false,
            status: available ? "ready" : "unavailable",
            error: error ?? null,
          },
        });
        break;
      }
      case "agent.handover_pack":
        await reply(preview);
        break;
      case "account.profile.review": {
        expect(frame.args).toEqual({ account_id: accountId });
        const review: ProfileRecoveryReview = {
          review_id: id(100 + ++reviewNumber),
          account_id: accountId,
          expires_at: expires,
          was_default: true,
          projects: [{ id: projectId, name: project.name }],
          roles: [{ id: roleId, name: terminal.title }],
        };
        reviewed = review;
        if (options.holdReview) heldReviews.push(() => reply(review));
        else await reply(review);
        break;
      }
      case "account.profile.cancel":
        expect(frame.args).toEqual({ review_id: reviewed?.review_id });
        reviewed = undefined;
        await reply({ cancelled: true });
        break;
      case "account.profile.confirm": {
        expect(reviewed).toBeDefined();
        expect(frame.args).toEqual({
          review_id: reviewed?.review_id,
          accept_new_registration: true,
        });
        expect(frame.op_id).toMatch(
          /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
        );
        reviewed = undefined;
        if (options.confirmError) {
          await refuse(
            options.confirmError,
            options.confirmError === "timeout",
          );
          break;
        }
        const receipt: ProfileRecoveryRegistration = {
          account_id: accountId,
          new_account_id: freshId,
          label: freshLabel,
        };
        const complete = () => {
          registered = true;
          return reply(receipt);
        };
        if (options.holdConfirm) heldConfirmation = complete;
        else await complete();
        break;
      }
      default:
        await refuse("unsupported");
    }
  }

  if (options.phone) {
    await page.addInitScript(() =>
      localStorage.setItem("ade.lan.device.v1", "synthetic-pairing-proof"),
    );
    await page.route(/\/\?project=/, async (route) => {
      const response = await route.fetch();
      const html = (await response.text()).replace(
        "<head>",
        '<head><meta name="ade-core" content="lan">',
      );
      await route.fulfill({ response, body: html });
    });
    await page.routeWebSocket("**/core", (socket) => {
      deliver = async (frame) => socket.send(JSON.stringify(frame));
      socket.onMessage(async (message) => receive(message.toString()));
    });
  } else {
    await page.exposeFunction("profileFixtureRequest", receive);
    await addCoreBridge(page, desktopBridge, {});
  }

  return {
    operations: () =>
      requests
        .filter((frame) => profileOps.includes(frame.op))
        .map((frame) => frame.op),
    writes: () =>
      requests
        .filter(
          (frame) =>
            frame.op_id ||
            /^(account\.(profile|model_options_refresh)|agent\.(relaunch|handover_confirm|stop)|terminal\.(create|respawn|close))/.test(
              frame.op,
            ),
        )
        .map((frame) => frame.op),
    publishFault: async (next: string) => {
      fault = next;
      const updated = { ...account, updated_at: "2026-12-10T04:00:01.000Z" };
      accountRows[0] = updated;
      await deliver({
        t: "evt",
        sub: 1,
        ev: ++ev,
        name: "account.updated",
        data: { account: updated },
      });
    },
    publishRegistration: async () => {
      expect(registered).toBe(true);
      const fresh = {
        ...account,
        id: freshId,
        label: freshLabel,
        is_default: false,
      };
      accountRows.push(fresh);
      await deliver({
        t: "evt",
        sub: 1,
        ev: ++ev,
        name: "account.added",
        data: { account: fresh },
      });
    },
    changeDefault: async () => {
      for (const [index, row] of accountRows.entries()) {
        const updated = { ...row, is_default: row.id === alternateId };
        accountRows[index] = updated;
        await deliver({
          t: "evt",
          sub: 1,
          ev: ++ev,
          name: "account.updated",
          data: { account: updated },
        });
      }
    },
    pendingReviews: () => heldReviews.length,
    answerReview: () => heldReviews.shift()?.(),
    holdingConfirm: () => Boolean(heldConfirmation),
    answerConfirm: () => heldConfirmation?.(),
  };
}

const labels = {
  en: {
    more: "More actions",
    open: "Replace agent…",
    form: "Replace agent",
    account: "Account",
    model: "Model",
    other: "Other model…",
    effort: "Effort",
    custom: "Model ID",
    fresh: "New session with the context handed over",
    resume: "Continue this session",
    note: "Anything else to pass on",
    agentNote: "Ask the agent to write a note before it stops",
    changed: "Profile folder changed",
    review: "Review profile",
    cancel: "Cancel review",
    register: "Register for future use",
    select: "Select new account",
    success: "Profile registered",
    phone: /Open adehq on the computer/,
    defaultImpact: /The default still points to the original account/,
  },
  ru: {
    more: "Ещё действия",
    open: "Заменить агента…",
    form: "Заменить агента",
    account: "Аккаунт",
    model: "Модель",
    other: "Другая модель…",
    effort: "Усилие",
    custom: "Идентификатор модели",
    fresh: "Новая сессия с передачей контекста",
    resume: "Продолжить эту сессию",
    note: "Что передать дополнительно",
    agentNote: "Попросить агента написать записку перед остановкой",
    changed: "Папка профиля изменилась",
    review: "Проверить профиль",
    cancel: "Отменить проверку",
    register: "Зарегистрировать для будущих сессий",
    select: "Выбрать новый аккаунт",
    success: "Профиль зарегистрирован",
    phone: /Откройте adehq на компьютере/,
    defaultImpact: /По умолчанию по-прежнему выбран прежний аккаунт/,
  },
};

async function open(page: Page, language: keyof typeof labels, width: number) {
  const text = labels[language];
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.clock.setFixedTime(new Date(at));
  await page.addInitScript(
    (locale) => localStorage.setItem("ade.ui.language.v1", locale),
    language,
  );
  await page.goto(`/?project=${projectId}`);
  const header = page.getByRole("region", {
    name: terminal.title,
    exact: true,
  });
  await header.getByRole("button", { name: text.more, exact: true }).click();
  await header.getByRole("button", { name: text.open, exact: true }).click();
  const form = header.getByRole("form", { name: text.form });
  await expect(form).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  return { form, header };
}

async function choose(form: Locator, field: string, option: string | RegExp) {
  await form.getByRole("combobox", { name: field, exact: true }).click();
  await form
    .getByRole("listbox", { name: field, exact: true })
    .getByRole("option", { name: option })
    .click();
}

for (const language of ["en", "ru"] as const) {
  const text = labels[language];
  for (const width of [390, 1024, 1200, 1440]) {
    test(`${language} profile review preserves the open draft at ${width}px`, async ({
      page,
    }, info) => {
      const backend = await fixture(page);
      const { form, header } = await open(page, language, width);
      if (width > 390)
        await expect(page.locator("nav.rail .project-list")).toBeVisible();
      const accountField = form.getByRole("combobox", {
        name: text.account,
        exact: true,
      });
      await expect(accountField).toContainText(account.label);
      await choose(form, text.model, text.other);
      const modelField = form.getByRole("textbox", { name: text.custom });
      await modelField.fill(model);
      await choose(form, text.effort, effort);
      const effortField = form.getByRole("combobox", {
        name: text.effort,
        exact: true,
      });
      await form.getByRole("radio", { name: text.fresh }).check();
      const noteField = form.getByRole("textbox", { name: text.note });
      await noteField.fill(note);
      const agentNote = form.getByRole("checkbox", { name: text.agentNote });
      await agentNote.uncheck();

      await backend.publishFault("profile_changed");
      const fault = form.getByRole("heading", { name: text.changed });
      await expect(fault).toBeVisible();
      await expect(form.getByRole("listbox")).toHaveCount(0);
      await fault.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`profile-fault-${language}-${width}.png`),
        animations: "disabled",
      });

      const review = form.getByRole("button", { name: text.review });
      await review.focus();
      await review.press("Enter");
      const register = form.getByRole("button", { name: text.register });
      const cancel = form.getByRole("button", { name: text.cancel });
      const impact = form.locator(".handover-profile-impact");
      await expect(impact.getByText(text.defaultImpact)).toBeVisible();
      await expect(
        impact.getByText(project.name, { exact: true }),
      ).toBeVisible();
      await expect(
        impact.getByText(terminal.title, { exact: true }),
      ).toBeVisible();
      await expect(fault).toBeFocused();
      expect(backend.operations()).toEqual(["account.profile.review"]);
      const popover = page.getByRole("dialog", { name: text.form });
      expect(
        await popover.evaluate(
          (element) => element.scrollWidth - element.clientWidth,
        ),
      ).toBeLessThanOrEqual(1);
      await shot(page, {
        path: info.outputPath(`profile-review-${language}-${width}.png`),
        animations: "disabled",
      });
      await cancel.focus();
      await expect(cancel).toBeInViewport();
      await cancel.press("Escape");
      await expect(register).toHaveCount(0);
      await expect(review).toBeFocused();
      await expect
        .poll(backend.operations)
        .toEqual(["account.profile.review", "account.profile.cancel"]);

      await review.press("Enter");
      await register.scrollIntoViewIfNeeded();
      await expect(register).toBeInViewport();
      if (width === 390)
        await shot(page, {
          path: info.outputPath(`profile-consent-${language}-${width}.png`),
          animations: "disabled",
        });
      await register.press("Enter");
      const success = form.getByRole("heading", { name: text.success });
      await expect(success).toBeFocused();
      const select = form.getByRole("button", { name: text.select });
      await expect(select).toBeDisabled();
      await backend.publishRegistration();
      await expect(select).toBeEnabled();
      await expect(accountField).toContainText(account.label);
      await shot(page, {
        path: info.outputPath(`profile-registered-${language}-${width}.png`),
        animations: "disabled",
      });
      await select.click();
      await expect(accountField).toBeFocused();
      await expect(accountField).toContainText(freshLabel);
      await expect(modelField).toHaveValue(model);
      await expect(effortField).toContainText(effort);
      await expect(noteField).toHaveValue(note);
      await expect(agentNote).not.toBeChecked();
      await expect(
        form.getByRole("radio", { name: text.resume }),
      ).toBeDisabled();
      await expect(header.locator(".role-tab-account dd")).toHaveText(
        account.label,
      );
      await expect(header.locator(".role-tab-facts")).toContainText(
        "fixture-original-model",
      );
      await expect(page).toHaveURL(new RegExp(`project=${projectId}`));
      expect(backend.writes()).toEqual([
        "account.profile.review",
        "account.profile.cancel",
        "account.profile.review",
        "account.profile.confirm",
      ]);
    });
  }

  test(`${language} paired phone keeps the guidance in the draft and offers no review`, async ({
    page,
  }, info) => {
    const backend = await fixture(page, {
      phone: true,
      fault: "profile_changed",
    });
    const { form } = await open(page, language, 390);
    const guidance = form.getByText(text.phone);
    await expect(guidance).toBeVisible();
    await expect(form.getByRole("button", { name: text.review })).toHaveCount(
      0,
    );
    await expect(form.getByRole("button", { name: text.register })).toHaveCount(
      0,
    );
    await expect(form.getByRole("listbox")).toHaveCount(0);
    await guidance.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`profile-phone-${language}-390.png`),
      animations: "disabled",
    });
    expect(backend.writes()).toEqual([]);
  });
}

test("an implicit default change discards a late review for the previous account", async ({
  page,
}) => {
  const backend = await fixture(page, {
    implicit: true,
    fault: "profile_changed",
    holdReview: true,
  });
  const { form } = await open(page, "en", 1024);
  await form.getByRole("button", { name: labels.en.review }).click();
  await expect.poll(backend.pendingReviews).toBe(1);
  await backend.changeDefault();
  await expect(
    form.getByRole("combobox", { name: "Model", exact: true }),
  ).toContainText("fixture-other-model");
  await backend.answerReview();
  await expect
    .poll(backend.operations)
    .toEqual(["account.profile.review", "account.profile.cancel"]);
  await expect(
    form.getByRole("button", { name: labels.en.register }),
  ).toHaveCount(0);
  await expect(
    form.getByRole("button", { name: labels.en.select }),
  ).toHaveCount(0);
});

test("a successful reply for a previous choice cannot select or reopen it", async ({
  page,
}) => {
  const backend = await fixture(page, {
    fault: "profile_changed",
    holdConfirm: true,
  });
  const { form } = await open(page, "en", 1024);
  await form.getByRole("button", { name: labels.en.review }).click();
  await form.getByRole("button", { name: labels.en.register }).click();
  await expect.poll(backend.holdingConfirm).toBe(true);
  await choose(form, "Account", alternateLabel);
  await backend.answerConfirm();
  await backend.publishRegistration();
  await expect(
    form.getByRole("combobox", { name: "Account", exact: true }),
  ).toContainText(alternateLabel);
  await expect(
    form.getByRole("heading", { name: labels.en.success }),
  ).toHaveCount(0);
  await expect(
    form.getByRole("button", { name: labels.en.select }),
  ).toHaveCount(0);
  expect(backend.operations()).toEqual([
    "account.profile.review",
    "account.profile.confirm",
  ]);
});

for (const error of ["conflict", "timeout"] as const) {
  test(`a confirmation ending in ${error} cannot replay`, async ({ page }) => {
    const backend = await fixture(page, {
      fault: "profile_changed",
      confirmError: error,
    });
    const { form } = await open(page, "en", 1024);
    await form.getByRole("button", { name: labels.en.review }).click();
    await form.getByRole("button", { name: labels.en.register }).click();
    await expect(
      form.getByText(
        error === "conflict"
          ? /Review the profile again/
          : /Could not confirm the result/,
      ),
    ).toBeVisible();
    await expect(
      form.getByRole("button", { name: labels.en.register }),
    ).toHaveCount(0);
    await expect(
      form.getByRole("button", { name: labels.en.review }),
    ).toHaveCount(error === "conflict" ? 1 : 0);
    expect(backend.operations()).toEqual([
      "account.profile.review",
      "account.profile.confirm",
    ]);
  });
}

for (const [fault, heading] of [
  ["profile_missing", "Profile folder is missing"],
  ["profile_not_directory", "Profile path is not a folder"],
  ["profile_unreadable", "Access to the profile folder is denied"],
  ["unsupported", "Model discovery is unavailable for this account"],
  ["auth_required", "Account sign-in required"],
  ["access_denied", "Model list access denied"],
  ["profile_changed", "Profile folder changed"],
] as const) {
  test(`${fault} gives closed-menu guidance without owner operations on an incompatible build`, async ({
    page,
  }) => {
    const backend = await fixture(page, { fault, compatible: false });
    const { form } = await open(page, "en", 1024);
    await expect(
      form.getByRole("heading", { name: heading, exact: true }),
    ).toBeVisible();
    if (fault === "profile_changed")
      await expect(
        form.getByText(/Update adehq and its desktop core/),
      ).toBeVisible();
    await expect(form.getByRole("listbox")).toHaveCount(0);
    await expect(
      form.getByRole("button", { name: labels.en.review }),
    ).toHaveCount(0);
    expect(backend.writes()).toEqual([]);
  });
}
