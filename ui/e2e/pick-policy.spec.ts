// The bridge supplies owner IPC replies because Vite preview runs without a
// desktop core. The schema and policy engine have their own native tests.
import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type { ClientFrame } from "../src/ipc/wire";
import type {
  Common_account_model_options_result,
  Pick_hold,
  Pick_policy_policy,
} from "../src/ipc/wire.generated";
import { accounts, singleProject, teamProject } from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import { expectModelLabel } from "./support/model-label";
import { pressInPlace } from "./support/press";
import {
  addLateAnswers,
  answerIsLate,
  holdAnswers,
  pressThroughAnswer,
  sentTimes,
} from "./support/late-answer";

const defaultPolicy = JSON.parse(
  readFileSync(
    new URL(
      "../../crates/ade-core/src/pick/default-policy.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as Pick_policy_policy;

const labels = {
  en: {
    heading: "Model selection",
    own: "Your rules",
    details: "Details",
    advanced: "Rules as JSON, for advanced users",
    document: "Policy JSON",
    save: "Validate and save",
    unchanged: "Edit the policy to enable saving.",
    reload: "Discard draft and reload",
    conflict: "The saved policy changed while you were editing.",
    currentPolicy: "Current saved policy",
    repaired: "Policy saved.",
    repair: "Save repair",
    add: "Add hold",
    account: "Account",
    until: "Until (local time)",
    reason: "Reason",
    holdReason: "Migration",
    set: "Place hold",
    confirm: "Confirm hold",
    impact: "Confirm last subscription hold",
    affectedProjects: "Projects without a subscription:",
    lift: "Lift hold",
    project: "Project",
    confirmLift: "Confirm lift",
    client: "Agent program",
    model: "Model",
    effort: "Effort",
    addRule: "Add rule",
    removeRule: "Remove",
    moveUp: "Move up",
    moveDown: "Move down",
    row: "Rule",
    modelError: "Choose a model",
    strengthComparison: "Stronger or weaker than Claude Sonnet?",
    weaker: "Weaker",
    sameStrength: "About the same",
    returnToForm: "Close the JSON view to return to the form.",
    ownList: "Your list. adehq will not add new models to it.",
    releaseList: "Use adehq's list",
    damaged:
      "The rules file is damaged. Its text is below. Correct the error and save: the pauses and bans in the file stay.",
    takeRelease: "Take adehq's rules",
    cancel: "Cancel",
  },
  ru: {
    heading: "Выбор моделей",
    own: "Свои правила",
    details: "Подробнее",
    advanced: "Правила в JSON, для опытных",
    document: "Правила в JSON",
    save: "Проверить и сохранить",
    unchanged: "Чтобы сохранить правила, внесите изменения.",
    reload: "Сбросить черновик и загрузить правила",
    conflict: "Сохранённые правила изменились, пока вы их редактировали.",
    currentPolicy: "Текущие сохранённые правила",
    repaired: "Правила сохранены.",
    repair: "Сохранить исправление",
    add: "Поставить на паузу",
    account: "Аккаунт",
    until: "До (местное время)",
    reason: "Причина",
    holdReason: "Миграция",
    set: "Включить паузу",
    confirm: "Подтвердить паузу",
    impact: "Подтвердите паузу последней подписки",
    affectedProjects: "Проекты без подписки:",
    lift: "Снять паузу",
    project: "Проект",
    confirmLift: "Подтвердить снятие паузы",
    client: "Программа агента",
    model: "Модель",
    effort: "Усилие",
    addRule: "Добавить правило",
    removeRule: "Удалить",
    moveUp: "Выше",
    moveDown: "Ниже",
    row: "Правило",
    modelError: "Выберите модель",
    strengthComparison: "Сильнее или слабее, чем Claude Sonnet?",
    weaker: "Слабее",
    sameStrength: "Примерно так же",
    returnToForm: "Закройте JSON, чтобы вернуться к форме.",
    ownList: "Ваш список. Новые модели adehq сюда сам не добавит.",
    releaseList: "Вернуть список adehq",
    damaged:
      "Файл правил повреждён. Ниже его текст. Исправьте ошибку и сохраните: паузы и запреты из файла останутся.",
    takeRelease: "Взять правила adehq",
    cancel: "Отмена",
  },
} as const;

const policyPath = "/config/ade/pick-policy.json";
const policyCopy = "/config/ade/pick-policy.damaged-1f0c9a72.json";
const primaryAccount = accounts[0]!;
const pausedAccount = accounts[1]!;
const longLabel =
  "Учебный аккаунт Claude Code для проверки длинных названий моделей и еженедельного лимита";
const weeklyOnly = {
  ...primaryAccount,
  label: longLabel,
  limits: {
    source: "claude_usage_control",
    read_at: "2026-12-28T14:00:00.000Z",
    verdict: "room",
    windows: [
      {
        name: "week",
        window_minutes: 10080,
        reached: false,
        used_percent: 22,
        resets_at: null,
      },
    ],
  },
} satisfies typeof primaryAccount;

type FixturePolicy = Omit<Pick_policy_policy, "projects"> & {
  projects?: Record<
    string,
    { kinds: Pick_policy_policy["kinds"]; paused?: boolean }
  >;
};

type Setup = FixtureBuild & {
  language: keyof typeof labels;
  policy: FixturePolicy;
  projects: [typeof teamProject, typeof singleProject];
  accounts: [typeof primaryAccount, typeof pausedAccount];
  policyState: "valid" | "invalid" | "unavailable";
  collide?: boolean;
  inspectInvalidDraft?: boolean;
  trackPolicyRequests?: boolean;
  releaseKinds?: Pick_policy_policy["kinds"];
  /** What the core says of a damaged file, and of its copy after a save. */
  damaged?: { path: string; pointer: string; reason: string; text?: string };
  damagedCopy?: string;
  /** Why the system does not give the file. */
  unreadable?: { path: string; reason: string };
  catalogModels?: Common_account_model_options_result["models"];
  catalogMode?:
    | "legacy"
    | "bundled"
    | "unavailable"
    | "organization"
    | "switch"
    | "fixed"
    | "passive"
    | "versioned";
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
  const holdUntil = new Date(Date.now() + 86400000).toISOString();
  let holds: Pick_hold[] = [
    {
      hold_id: "01a254bc-f780-7008-8006-5eed00000004",
      account_id: setup.accounts[1].id,
      issuer: { kind: "owner" },
      issued_at: at,
      until: holdUntil,
      why:
        setup.language === "en"
          ? "Subscription maintenance"
          : "Обслуживание подписки",
    },
  ];
  let invalid = setup.policyState === "invalid";
  let failLoad = setup.policyState === "unavailable";
  let policy: object = setup.policy;
  let revision = { policy: "1".repeat(64), engine: 1 };
  let collide = setup.collide ?? !invalid;
  let policyReads = 0;
  let policyWrites = 0;
  const impact = "a".repeat(64);
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let defaultAccount = setup.accounts[0];
  let modelReads = 0;
  const secondaryClient =
    setup.catalogMode === "passive"
      ? "codex"
      : setup.catalogMode === "fixed"
        ? "antigravity"
        : null;
  const secondaryAccount = secondaryClient
    ? {
        ...setup.accounts[1],
        client: secondaryClient,
        label: "Fixture secondary",
        is_default: true,
        sign_in: { ...setup.accounts[1].sign_in, method: null },
      }
    : null;
  let passiveReads = 0;
  let replacementVisible = false;

  function send(frame: object) {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  }

  function answer(frame: Extract<ClientFrame, { t: "req" }>) {
    const { id, op } = frame;
    const args = frame.args as Record<string, unknown>;
    const reply = (result: object) =>
      send({ t: "res", id, ev: 1, ok: true, result });
    const refuse = (code: string, details: object = {}) =>
      send({
        t: "res",
        id,
        ev: 1,
        ok: false,
        error: {
          code,
          message: code,
          retryable: false,
          admitted: false,
          details,
        },
      });
    switch (op) {
      case "core.status":
        return reply(status);
      case "events.subscribe":
        return reply({
          sub: 1,
          cursor: { epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: setup.projects,
            accounts: secondaryAccount
              ? [setup.accounts[0], secondaryAccount]
              : setup.accounts,
            operations: [],
            terminals: [],
            worktrees: [],
          },
        });
      case "project.list":
        return reply({ root: "/projects", projects: setup.projects });
      case "account.model_options": {
        if (args.account_id || args.project_id || args.role_id)
          return refuse("invalid_argument");
        if (secondaryAccount && args.client === secondaryAccount.client) {
          const account = secondaryAccount;
          const passive = args.passive === true;
          const codex = args.client === "codex";
          if (passive && !codex) return refuse("invalid_argument");
          const catalog = (): Common_account_model_options_result => {
            const id = codex
              ? replacementVisible
                ? "fixture-cache-replacement"
                : "gpt-6.2-sol"
              : "gemini-4-neon-high";
            return {
              default_model: null,
              models: [
                {
                  id,
                  display_name: replacementVisible
                    ? "Fixture Cache Replacement"
                    : undefined,
                  output_micros_per_mtok: null,
                  efforts: ["high"],
                },
              ],
              efforts: ["high"],
              catalog: {
                account_id: account.id,
                account_kind: account.kind,
                source: codex ? "vendor_cache" : "configured",
                fetched_at: codex ? at : null,
                stale_at: codex
                  ? new Date(Date.parse(at) + 300_000).toISOString()
                  : null,
                published_on: null,
                refreshable: false,
                status: "ready",
                error: null,
              },
            };
          };
          if (passive) {
            document.documentElement.dataset.pickPassiveReads = String(
              ++passiveReads,
            );
            return window.addEventListener(
              "fixture:pick-release-passive",
              () => {
                replacementVisible = passiveReads === 1;
                reply(catalog());
              },
              { once: true },
            );
          }
          return reply(catalog());
        }
        const account =
          args.client === defaultAccount.client ? defaultAccount : undefined;
        const afterSwitch = account?.id === setup.accounts[1].id;
        const organization = !!account && setup.catalogMode === "organization";
        const unavailable =
          !account || organization || setup.catalogMode === "unavailable";
        const bundled = !!account && setup.catalogMode === "bundled";
        const result: Common_account_model_options_result = {
          default_model: null,
          models: unavailable
            ? []
            : afterSwitch
              ? [
                  {
                    id: "fixture-night-model",
                    display_name: "Fixture Night",
                    output_micros_per_mtok: null,
                    efforts: ["low"],
                  },
                ]
              : [
                  {
                    id: "claude-sonnet-5-5",
                    display_name: "Fixture Claude",
                    output_micros_per_mtok: null,
                    efforts: ["medium", "high", "xhigh"],
                  },
                  {
                    id: "fixture-unrated-model",
                    display_name: "Fixture Unrated",
                    output_micros_per_mtok: null,
                    efforts: ["medium", "high", "xhigh"],
                  },
                  {
                    id: "fixture-sonnet-model",
                    display_name: "Claude Sonnet 5.5",
                    output_micros_per_mtok: null,
                    efforts:
                      setup.catalogMode === "fixed"
                        ? []
                        : ["medium", "high", "xhigh"],
                  },
                  ...(setup.catalogMode === "versioned"
                    ? [
                        "claude-opus-5-5",
                        "claude-opus-4-8",
                        "claude-opus-4-6",
                      ].map((id) => ({
                        id,
                        output_micros_per_mtok: null,
                        efforts: ["medium", "high"],
                      }))
                    : []),
                  setup.catalogMode === "versioned"
                    ? {
                        id: "opus",
                        resolved_id: "claude-opus-5-6",
                        display_name: "Opus",
                        output_micros_per_mtok: null,
                        efforts: ["low", "medium", "high"],
                      }
                    : {
                        id: "claude-opus-5-5",
                        display_name: "Claude Opus 5.5",
                        output_micros_per_mtok: null,
                        efforts: ["medium", "high", "xhigh"],
                      },
                ],
          efforts: unavailable ? [] : ["medium", "high", "xhigh"],
        };
        if (account && !unavailable && setup.catalogModels)
          result.models = setup.catalogModels;
        if (setup.catalogMode !== "legacy") {
          result.catalog = {
            account_id: account?.id ?? null,
            account_kind: account?.kind ?? null,
            source: unavailable
              ? null
              : bundled
                ? "ade_builtin"
                : afterSwitch
                  ? "vendor_client"
                  : "configured",
            fetched_at: afterSwitch
              ? new Date(Date.now() - 600_000).toISOString()
              : null,
            stale_at: afterSwitch
              ? new Date(Date.now() - 300_000).toISOString()
              : null,
            published_on: bundled ? at.slice(0, 10) : null,
            refreshable: false,
            status: unavailable
              ? "unavailable"
              : afterSwitch
                ? "stale"
                : "ready",
            error: unavailable && account ? "unsupported" : null,
            ...(organization ? { set_by_organization: true } : {}),
          };
        }
        if (setup.catalogMode === "switch" && account && ++modelReads === 2) {
          document.documentElement.dataset.pickModelReadPending = "";
          window.addEventListener(
            "fixture:pick-switch-default",
            () => {
              defaultAccount = { ...setup.accounts[1], is_default: true };
              [
                { ...setup.accounts[0], is_default: false },
                defaultAccount,
              ].forEach((updated, index) =>
                send({
                  t: "evt",
                  sub: 1,
                  ev: index + 2,
                  name: "account.updated",
                  data: { account: updated },
                }),
              );
            },
            { once: true },
          );
          window.addEventListener(
            "fixture:pick-release-read",
            () => {
              reply(result);
              delete document.documentElement.dataset.pickModelReadPending;
            },
            { once: true },
          );
          return;
        }
        reply(result);
        if (account && setup.catalogMode && setup.catalogMode !== "switch")
          document.documentElement.dataset.pickModelReply = setup.catalogMode;
        return;
      }
      case "account.model_options_refresh":
        document.documentElement.dataset.pickRefreshRequested = "";
        return refuse("invalid_argument");
      case "pick.policy.get":
        if (setup.trackPolicyRequests) {
          const data = document.documentElement.dataset;
          data.pickPolicyReads = String(++policyReads);
          data.pickPolicyWrites ??= "0";
        }
        // A case can make a later load fail, for as long as it wants.
        if (failLoad || "policyLoadFails" in document.documentElement.dataset) {
          failLoad = false;
          return refuse("os_error", setup.unreadable);
        }
        return invalid
          ? refuse("invalid_pick_policy", {
              pointer: "/version",
              reason: "unknown_version",
              ...setup.damaged,
              revision,
            })
          : reply({
              policy,
              revision,
              ...(setup.releaseKinds && { release_kinds: setup.releaseKinds }),
            });
      case "pick.policy.replace": {
        if (setup.trackPolicyRequests)
          document.documentElement.dataset.pickPolicyWrites = String(
            ++policyWrites,
          );
        if (!frame.op_id) return refuse("invalid_argument");
        const expected = args.expected_revision as typeof revision;
        if (collide) {
          collide = false;
          invalid = !!setup.damaged;
          revision = { ...revision, policy: "2".repeat(64) };
          policy = {
            ...setup.policy,
            fallback_kind: "design",
            claude_reserve: { weekly_floor_pct: 65 },
          };
        }
        if (
          expected.policy !== revision.policy ||
          expected.engine !== revision.engine
        )
          return refuse("conflict", { revision });
        if (setup.inspectInvalidDraft) {
          Object.assign(window, { pickPolicyReplacement: args.policy });
          return refuse("invalid_pick_policy", {
            pointer: "/kinds/future_kind",
            reason: "unknown_field",
          });
        }
        Object.assign(window, { pickPolicySent: args.policy });
        // Version 2 holds only the changes, and the core answers with the whole rules.
        if ((args.policy as { version?: unknown } | undefined)?.version === 2)
          args.policy = {
            ...setup.policy,
            ...(args.policy as object),
            version: 1,
          };
        if (!args.policy || !(args.policy as { kinds?: unknown }).kinds)
          return refuse("invalid_pick_policy", {
            pointer: "/kinds",
            reason: "missing_field",
          });
        const kinds = (
          args.policy as { kinds: Record<string, { model: string }[]> }
        ).kinds;
        for (const [kind, rows] of Object.entries(kinds)) {
          const index = rows.findIndex((row) => !row.model);
          if (index !== -1)
            return refuse("invalid_pick_policy", {
              pointer: `/kinds/${kind}/${index}/model`,
              reason: "invalid_format",
            });
        }
        const copy = invalid ? setup.damagedCopy : undefined;
        invalid = false;
        policy = args.policy as object;
        revision = { ...revision, policy: "3".repeat(64) };
        return reply({ revision, ...(copy && { damaged_copy: copy }) });
      }
      case "pick.hold.list":
        return reply({ holds });
      case "pick.hold.set": {
        if (
          !frame.op_id ||
          args.project_id !== setup.projects[0].id ||
          args.account_id !== setup.accounts[0].id ||
          typeof args.until !== "string" ||
          typeof args.why !== "string"
        )
          return refuse("invalid_argument");
        if (args.confirm_impact !== impact)
          return refuse("hold_last_room", {
            confirm_impact: impact,
            plans: setup.projects.map((project) => ({
              project_id: project.id,
              revision: 1,
              source: "project",
            })),
            outside_scope_count: 0,
          });
        const hold: Pick_hold = {
          hold_id: "01a254bc-f780-7008-8006-5eed00000005",
          account_id: args.account_id,
          issuer: { kind: "owner" },
          issued_at: at,
          until: args.until,
          why: args.why,
        };
        holds = [hold, ...holds];
        return reply({ hold });
      }
      case "pick.hold.lift": {
        const hold = holds.find(
          (item) =>
            item.hold_id === args.hold_id &&
            item.account_id === args.account_id,
        );
        if (!frame.op_id || !hold || args.project_id !== setup.projects[1].id)
          return refuse("conflict");
        holds = holds.filter((item) => item !== hold);
        return reply({ hold });
      }
      default:
        return reply({});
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
                features: [
                  "accounts",
                  "account_model_catalog",
                  ...(setup.catalogMode === "passive" &&
                  frame.features?.includes("account_model_catalog_passive")
                    ? ["account_model_catalog_passive"]
                    : []),
                ],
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
  language: Setup["language"],
  policyState: Setup["policyState"] = "valid",
  options?: Partial<
    Pick<
      Setup,
      | "policy"
      | "accounts"
      | "collide"
      | "inspectInvalidDraft"
      | "catalogMode"
      | "catalogModels"
      | "trackPolicyRequests"
      | "releaseKinds"
      | "damaged"
      | "damagedCopy"
      | "unreadable"
    >
  >,
  automatic = false,
) {
  await addCoreBridge<Setup>(page, bridge, {
    language,
    policy: defaultPolicy,
    projects: [teamProject, singleProject],
    accounts: [primaryAccount, pausedAccount],
    policyState,
    ...options,
  });
  await page.goto("/?section=settings&settings=pick_policy");
  await expect(page.locator("html")).toHaveAttribute("lang", language);
  const editor = page.locator('[data-settings="pick_policy"]');
  await expect(
    editor.getByRole("heading", { name: labels[language].heading }),
  ).toBeVisible();
  if (policyState === "valid" && !automatic)
    await editor
      .getByRole("button", { name: labels[language].own, exact: true })
      .click();
  return editor;
}

async function openRuleDetails(row: Locator) {
  const disclosure = row.locator(".pick-rule-details");
  if ((await disclosure.getAttribute("open")) === null) {
    await disclosure.locator("summary").click();
  }
}

async function openAdvanced(
  editor: Locator,
  text: (typeof labels)[keyof typeof labels],
) {
  const disclosure = editor.locator(".pick-policy-advanced");
  await expect(disclosure).toHaveJSProperty("open", false);
  const summary = disclosure.locator("summary");
  await expect(summary).toHaveText(text.advanced);
  await summary.click();
  await expect(
    disclosure.getByRole("textbox", { name: text.document }),
  ).toBeVisible();
  return disclosure;
}

async function choose(field: Locator, option: string, page: Page) {
  await field.click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

function shortPolicy() {
  return {
    ...defaultPolicy,
    kinds: {
      ...defaultPolicy.kinds,
      standing: defaultPolicy.kinds.standing!.slice(0, 2),
      client: defaultPolicy.kinds.client!.slice(0, 1),
    },
  } satisfies Pick_policy_policy;
}

async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  target?: Locator,
) {
  const width = page.viewportSize()?.width;
  await page.evaluate(() => document.fonts.ready);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(
    width,
  );
  if (width === 390) {
    // Full-page images need the sticky header back at the top of the document.
    await page.evaluate(() => window.scrollTo(0, 0));
    await expect.poll(() => page.evaluate(() => window.scrollY)).toBe(0);
  } else {
    await target?.evaluate((element) =>
      element.scrollIntoView({ block: "center" }),
    );
  }
  // Below the persistent rail's 1200px breakpoint, the menu opens the
  // sections drawer. Capture the actual navigation at this desktop width.
  const drawer = page.locator("dialog.drawer[open]");
  if (width === 1024) {
    await page.locator(".topbar-menu").click();
    await expect(drawer).toBeInViewport();
  } else if (width !== 390) {
    await expect(page.locator(".sections")).toBeInViewport();
  }
  await shot(page, {
    path: info.outputPath(`${info.project.name}-pick-policy-${name}.png`),
    animations: "disabled",
    fullPage: width === 390,
  });
  if (width === 1024) {
    await page.keyboard.press("Escape");
    await expect(drawer).toBeHidden();
  }
}

for (const language of ["en", "ru"] as const) {
  const text = labels[language];
  const defaultSource =
    language === "en"
      ? `Suggestions from the default account for Claude Code (${primaryAccount.label}).`
      : `Варианты из аккаунта Claude Code по умолчанию (${primaryAccount.label}).`;
  const unavailableSource =
    language === "en"
      ? "Default account suggestions are unavailable."
      : "Нет вариантов из аккаунта по умолчанию.";
  const maxEffort = language === "en" ? "Maximum" : "Максимальное";
  for (const width of [390, 1024, 1200, 1440]) {
    test(`Manual model validation at ${width}px in ${language}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const policy = shortPolicy();
      policy.kinds.standing = policy.kinds.standing.slice(0, 1);
      const editor = await open(page, language, "valid", {
        policy,
        catalogMode: "unavailable",
      });
      const row = editor
        .locator('[data-pick-kind="standing"]')
        .getByRole("group", { name: `${text.row} 1`, exact: true });
      await choose(
        row.getByRole("combobox", { name: text.model }),
        language === "en" ? "Enter model ID…" : "Ввести ID модели…",
        page,
      );
      const manual = row.locator(".pick-rule-model-input");
      const input = manual.getByRole("textbox", {
        name: language === "en" ? "Model ID" : "Идентификатор модели",
      });
      const apply = manual.getByRole("button", {
        name: language === "en" ? "Use model ID" : "Использовать ID",
        exact: true,
      });
      const cancel = manual.getByRole("button", {
        name: language === "en" ? "Cancel" : "Отмена",
        exact: true,
      });
      const validation = manual.getByRole("alert");
      await input.fill("invalid id");
      await apply.click();
      await expect(input).toHaveAttribute("aria-invalid", "true");
      await expect(validation).toHaveText(
        language === "en"
          ? "Enter a valid model ID without spaces."
          : "Введите корректный ID модели без пробелов.",
      );

      await page.evaluate(() => document.fonts.ready);
      await manual.evaluate((element) =>
        element.scrollIntoView({ block: "center" }),
      );
      await expect(page.locator("dialog.drawer[open]")).toHaveCount(0);
      if (width >= 1200)
        await expect(page.locator(".sections")).toBeInViewport();
      for (const element of [input, apply, cancel, validation]) {
        await expect(element).toBeVisible();
        await expect(element).toBeInViewport({ ratio: 1 });
      }
      await shot(page, {
        path: info.outputPath(
          `${info.project.name}-pick-policy-${language}-${width}-manual-model-validation.png`,
        ),
        animations: "disabled",
        fullPage: false,
      });
    });

    test(`Three numbered pick rules at ${width}px in ${language}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const policy = shortPolicy();
      policy.kinds.standing = defaultPolicy.kinds.standing!.slice(0, 3);
      policy.kinds.standing[2] = {
        ...policy.kinds.standing[2]!,
        model: "fixture-sonnet-model",
      };
      const editor = await open(page, language, "valid", { policy });
      const standing = editor.locator('[data-pick-kind="standing"]');
      const rules = standing.getByRole("group", {
        name: new RegExp(`^${text.row} [1-3]$`),
      });
      await expect(rules).toHaveCount(3);
      await expect(rules.locator(".pick-rule-number")).toHaveText([
        "1",
        "2",
        "3",
      ]);

      const middle = rules.nth(1);
      const client = middle.getByRole("combobox", { name: text.client });
      const model = middle.getByRole("combobox", { name: text.model });
      const effort = middle.getByRole("combobox", { name: text.effort });
      const up = middle.getByRole("button", { name: text.moveUp, exact: true });
      const down = middle.getByRole("button", {
        name: text.moveDown,
        exact: true,
      });
      const remove = middle.getByRole("button", {
        name: text.removeRule,
        exact: true,
      });
      await expect(effort).toBeEnabled();
      await openRuleDetails(middle);
      await expect(
        middle.getByText(defaultSource, { exact: true }),
      ).toBeVisible();
      await expect(
        rules.last().getByRole("combobox", { name: text.model }),
      ).toHaveText("Claude Sonnet 5.5");
      await openRuleDetails(rules.last());
      const comparison = { name: text.strengthComparison, exact: true };
      await expect(rules.getByRole("combobox", comparison)).toHaveCount(1);
      await expect(
        rules.last().getByRole("combobox", comparison),
      ).toBeVisible();
      await expect(
        rules.first().getByRole("combobox", { name: text.effort }),
      ).toHaveText(language === "ru" ? "Очень высокое" : "Extra high");
      await page.evaluate(() => document.fonts.ready);
      const clippedValues = await rules
        .getByRole("combobox")
        .locator(".dropdown-value")
        .evaluateAll((values) =>
          values
            .filter((value) => value.scrollWidth > value.clientWidth)
            .map((value) => value.textContent),
        );
      expect(clippedValues).toEqual([]);
      await expect(
        rules.first().getByRole("button", { name: text.moveUp, exact: true }),
      ).toBeDisabled();
      await expect(
        rules.last().getByRole("button", { name: text.moveDown, exact: true }),
      ).toBeDisabled();

      await expect(
        middle.locator(".pick-rule-field label, .pick-rule-controls label"),
      ).toHaveText([text.client, text.model, text.effort]);
      const center = (element: Element) => {
        const { top, height } = element.getBoundingClientRect();
        return top + height / 2;
      };
      if (width === 390 || width === 1024) {
        expect(await client.evaluate(center)).toBeLessThan(
          await model.evaluate(center),
        );
        expect(await model.evaluate(center)).toBeCloseTo(
          await effort.evaluate(center),
          0,
        );
      } else {
        if (width === 1200) {
          for (const [control, label] of [
            [client, "Claude Code"],
            [model, "Claude Opus 5.5"],
          ] as const) {
            const value = control.locator(".dropdown-value");
            await expect(value).toHaveText(label);
            expect(
              await value.evaluate((element) => {
                const range = document.createRange();
                range.selectNodeContents(element);
                return new Set(
                  Array.from(range.getClientRects(), (rect) => rect.top),
                ).size;
              }),
              label,
            ).toBe(1);
          }
          for (const rule of await rules.all()) {
            const controls = await rule
              .getByRole("combobox")
              .or(rule.getByRole("button"))
              .and(
                rule.locator(
                  `:not([aria-label=${JSON.stringify(text.strengthComparison)}])`,
                ),
              )
              .all();
            expect(controls).toHaveLength(6);
            const baseline = await rule
              .locator(".pick-rule-number")
              .evaluate(center);
            for (const control of controls)
              expect(await control.evaluate(center)).toBeCloseTo(baseline, 0);
          }
        } else {
          const baseline = await client.evaluate(center);
          for (const control of [model, effort, up, down, remove])
            expect(await control.evaluate(center)).toBeCloseTo(baseline, 0);
        }
      }
      await middle.locator(".pick-rule-details summary").click();
      const actionTop = await up.evaluate(
        (element) => element.getBoundingClientRect().top,
      );
      for (const button of [down, remove])
        expect(
          await button.evaluate(
            (element) => element.getBoundingClientRect().top,
          ),
        ).toBe(actionTop);

      await capture(page, info, `${language}-${width}-three-rules`, standing);

      await client.focus();
      for (const control of [model, effort, up, down, remove]) {
        await page.keyboard.press("Tab");
        await expect(control).toBeFocused();
      }

      await standing
        .getByRole("button", { name: text.addRule, exact: true })
        .click();
      const emptyRule = standing.getByRole("group", { name: `${text.row} 4` });
      const placeholders = emptyRule
        .getByRole("combobox")
        .locator(".dropdown-value");
      await expect(placeholders).toHaveCount(3);
      const clippedPlaceholders = await placeholders.evaluateAll((values) =>
        values
          .filter((value) => value.scrollWidth > value.clientWidth)
          .map((value) => value.textContent),
      );
      expect(clippedPlaceholders).toEqual([]);
    });

    test(`Pick rules form at ${width}px in ${language}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const editor = await open(page, language, "valid", {
        collide: false,
        policy: shortPolicy(),
      });
      const standing = editor.locator('[data-pick-kind="standing"]');
      const client = editor.locator('[data-pick-kind="client"]');
      const first = standing.getByRole("group", { name: `${text.row} 1` });
      const second = standing.getByRole("group", { name: `${text.row} 2` });
      const firstModel = first.getByRole("combobox", { name: text.model });
      await expect(firstModel).toBeVisible();
      await expect(
        client.getByRole("combobox", { name: text.model }),
      ).toBeVisible();
      await capture(page, info, `${language}-${width}-rule-form`, standing);

      await choose(
        second.getByRole("combobox", { name: text.model }),
        "Fixture Claude",
        page,
      );
      await second
        .getByRole("button", { name: text.moveUp, exact: true })
        .press("Enter");
      await expect(firstModel).toHaveText("Fixture Claude");
      await expect(first.locator('[data-move="1"]')).toBeFocused();
      await capture(page, info, `${language}-${width}-rule-reorder`, first);

      await standing
        .getByRole("button", { name: text.addRule, exact: true })
        .click();
      const third = standing.getByRole("group", { name: `${text.row} 3` });
      await choose(
        third.getByRole("combobox", { name: text.client }),
        "Claude Code",
        page,
      );
      await editor.getByRole("button", { name: text.save }).click();
      const alert = third.getByRole("alert");
      await expect(alert).toContainText(text.modelError);
      await expect(
        third.getByRole("combobox", { name: text.model }),
      ).toHaveAccessibleDescription(text.modelError);
      await capture(page, info, `${language}-${width}-rule-error`, alert);
      if (width === 390 || width === 1440)
        await shot(third.locator("xpath=.."), {
          path: info.outputPath(
            `${info.project.name}-pick-policy-${language}-${width}-rule-error-item.png`,
          ),
          animations: "disabled",
        });
      await third
        .getByRole("button", { name: text.removeRule, exact: true })
        .click();
      await expect(third).toHaveCount(0);

      const advanced = await openAdvanced(editor, text);
      await expect(standing).toBeHidden();
      await expect(
        advanced.getByText(text.returnToForm, { exact: true }),
      ).toBeVisible();
      const json = advanced.getByRole("textbox", { name: text.document });
      await expect(json).toHaveValue(
        /"standing":\s*\[\s*\{[^}]*"model": "claude-sonnet-5-5"/,
      );
      await capture(
        page,
        info,
        `${language}-${width}-form-draft-json`,
        advanced,
      );
    });

    test(`Pick policy and last-room confirmation at ${width}px in ${language}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const editor = await open(page, language);
      const holds = editor.locator("[data-pick-holds]");
      await expect(holds).toContainText(pausedAccount.label);
      await expect(editor.locator("#pick-policy-document")).toBeHidden();
      await capture(page, info, `${language}-${width}-settings`);

      await holds.getByRole("button", { name: text.add, exact: true }).click();
      await holds.getByRole("combobox", { name: text.account }).click();
      await page
        .getByRole("option", { name: primaryAccount.label, exact: true })
        .click();
      const tomorrow = new Date(Date.now() + 86400000);
      const day = String(tomorrow.getDate()).padStart(2, "0");
      const month = String(tomorrow.getMonth() + 1).padStart(2, "0");
      const year = tomorrow.getFullYear();
      const expiry =
        language === "ru"
          ? `${day}.${month}.${year} 12:00`
          : `${year}-${month}-${day} 12:00`;
      await holds.getByLabel(text.until).fill(expiry);
      await holds.getByLabel(text.reason).fill(text.holdReason);
      if (width === 390 || width === 1440)
        await capture(
          page,
          info,
          `${language}-${width}-hold-form`,
          holds.locator("form"),
        );
      await holds.getByRole("button", { name: text.set, exact: true }).click();
      const impact = holds.getByRole("group", { name: text.impact });
      await expect(
        impact.getByText(
          `${text.affectedProjects} ${teamProject.name}, ${singleProject.name}`,
          { exact: true },
        ),
      ).toBeVisible();
      await expect(
        holds.getByRole("listitem").filter({ hasText: text.holdReason }),
      ).toHaveCount(0);
      await capture(page, info, `${language}-${width}-last-room`, impact);
      await impact.getByRole("button", { name: text.confirm }).click();
      const newHold = holds
        .getByRole("listitem")
        .filter({ hasText: text.holdReason });
      await expect(newHold).toContainText(primaryAccount.label);
      await newHold.getByRole("button", { name: text.lift }).click();
      const lift = holds.getByRole("group", { name: text.lift, exact: true });
      const confirmLift = lift.getByRole("button", { name: text.confirmLift });
      await expect(confirmLift).toBeDisabled();
      await lift.getByRole("combobox", { name: text.project }).click();
      await page
        .getByRole("option", { name: singleProject.name, exact: true })
        .click();
      await confirmLift.click();
      await expect(newHold).toHaveCount(0);

      const advanced = await openAdvanced(editor, text);
      const document = advanced.getByRole("textbox", { name: text.document });
      const save = editor.getByRole("button", { name: text.save });
      await expect(document).toHaveValue(/"version": 1/);
      await expect(save).toBeDisabled();
      await expect(save).toHaveAccessibleDescription(text.unchanged);
      await capture(page, info, `${language}-${width}-editor`, advanced);

      await document.fill(
        JSON.stringify({ ...defaultPolicy, fallback_kind: "review" }, null, 2),
      );
      await expect(save).toBeEnabled();
      await save.click();
      await expect(
        editor.getByRole("status").filter({ hasText: text.conflict }),
      ).toBeVisible();
      await expect(
        editor.getByRole("textbox", { name: text.currentPolicy }),
      ).toHaveValue(/"fallback_kind": "design"/);
      await capture(page, info, `${language}-${width}-conflict`, advanced);
    });
  }

  test(`keeps an unsupported saved effort visible in ${language}`, async ({
    page,
  }) => {
    const policy = shortPolicy();
    const saved = { ...policy.kinds.standing[0]!, effort: "max" as const };
    policy.kinds.standing = [saved];
    const editor = await open(page, language, "valid", {
      policy,
      collide: false,
    });
    const row = editor
      .locator('[data-pick-kind="standing"]')
      .getByRole("group", { name: `${text.row} 1`, exact: true });
    const effort = row.getByRole("combobox", { name: text.effort });
    await openRuleDetails(row);
    await expect(row.getByText(defaultSource, { exact: true })).toBeVisible();
    await expect(effort).toHaveText(maxEffort);
    await effort.click();
    const invalid = page.getByRole("option", { name: maxEffort, exact: true });
    await expect(invalid).toBeVisible();
    await expect(invalid).toBeDisabled();
    await expect(invalid).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("Escape");
    await expect(
      editor.getByRole("button", { name: text.save }),
    ).toBeDisabled();

    await choose(effort, language === "en" ? "High" : "Высокое", page);
    await editor.getByRole("button", { name: text.save }).click();
    await expect(
      editor.getByText(text.repaired, { exact: true }),
    ).toBeVisible();
    const advanced = await openAdvanced(editor, text);
    const json = advanced.getByRole("textbox", { name: text.document });
    expect(JSON.parse(await json.inputValue()).kinds.standing).toEqual([
      { ...saved, effort: "high" },
    ]);
  });

  for (const catalogMode of [
    "legacy",
    "bundled",
    "unavailable",
    "organization",
  ] as const) {
    test(`keeps manual rules when suggestions are ${catalogMode} in ${language}`, async ({
      page,
    }) => {
      const policy = shortPolicy();
      const editor = await open(page, language, "valid", {
        policy,
        catalogMode,
      });
      await expect(page.locator("html")).toHaveAttribute(
        "data-pick-model-reply",
        catalogMode,
      );
      const row = editor
        .locator('[data-pick-kind="standing"]')
        .getByRole("group", { name: `${text.row} 1`, exact: true });
      const model = row.getByRole("combobox", { name: text.model });
      await openRuleDetails(row);
      const organization =
        language === "en"
          ? "The organization sets the models for this account"
          : "Модели этого аккаунта задаёт организация";
      await expect(
        row.getByText(
          catalogMode === "organization" ? organization : unavailableSource,
          { exact: true },
        ),
      ).toBeVisible();
      const effort = row.getByRole("combobox", { name: text.effort });
      await expect(effort).toHaveText(
        language === "en" ? "Extra high" : "Очень высокое",
      );
      await expect(effort).toBeEnabled();
      await model.click();
      await expect(
        page.getByRole("option", { name: "Claude Opus 5.5", exact: true }),
      ).toBeDisabled();
      await expect(
        page.getByRole("option", { name: "Fixture Claude", exact: true }),
      ).toHaveCount(0);
      await page.keyboard.press("Escape");
      const advanced = await openAdvanced(editor, text);
      await expect(
        advanced.getByRole("textbox", { name: text.document }),
      ).toHaveValue(JSON.stringify(policy, null, 2));
    });
  }
}

test("an open rule follows a default-account change and ignores a late old reply", async ({
  page,
}) => {
  const text = labels.en;
  const policy = shortPolicy();
  const editor = await open(page, "en", "valid", {
    policy,
    catalogMode: "switch",
  });
  const row = editor
    .locator('[data-pick-kind="standing"]')
    .getByRole("group", { name: "Rule 1", exact: true });
  await openRuleDetails(row);
  await expect(
    row.getByText(
      `Suggestions from the default account for Claude Code (${primaryAccount.label}).`,
      { exact: true },
    ),
  ).toBeVisible();
  await row.getByRole("combobox", { name: text.model }).click();
  await expect(
    page.getByRole("option", { name: "Fixture Claude", exact: true }),
  ).toBeEnabled();
  await expect(page.locator("html")).toHaveAttribute(
    "data-pick-model-read-pending",
    "",
  );
  await page.evaluate(() =>
    window.dispatchEvent(new Event("fixture:pick-switch-default")),
  );
  const newSource = row.getByText(
    `Last known suggestions from the default account for Claude Code (${pausedAccount.label}).`,
    { exact: true },
  );
  await expect(
    page.getByRole("option", { name: "Fixture Night", exact: true }),
  ).toBeEnabled();
  await page.evaluate(() =>
    window.dispatchEvent(new Event("fixture:pick-release-read")),
  );
  await expect(newSource).toBeVisible();
  await expect(
    page.getByRole("option", { name: "Fixture Claude", exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("option", { name: "Claude Opus 5.5", exact: true }),
  ).toBeDisabled();
  await page.keyboard.press("Escape");
  const advanced = await openAdvanced(editor, text);
  await expect(
    advanced.getByRole("textbox", { name: text.document }),
  ).toHaveValue(JSON.stringify(policy, null, 2));
});

for (const language of ["en", "ru"] as const) {
  test(`enters literal model IDs without a catalogue in ${language}`, async ({
    page,
  }) => {
    const text = labels[language];
    const manual = language === "en" ? "Enter model ID…" : "Ввести ID модели…";
    const useId = language === "en" ? "Use model ID" : "Использовать ID";
    const policy = shortPolicy();
    policy.kinds.standing = policy.kinds.standing.slice(0, 1);
    const editor = await open(page, language, "valid", {
      policy,
      catalogMode: "unavailable",
      collide: false,
    });
    const standing = editor.locator('[data-pick-kind="standing"]');
    const saved = standing.getByRole("group", { name: `${text.row} 1` });
    const model = saved.getByRole("combobox", { name: text.model });
    const inputName = language === "en" ? "Model ID" : "Идентификатор модели";
    const savedInput = saved.getByRole("textbox", { name: inputName });
    const save = editor.getByRole("button", { name: text.save });
    await choose(model, manual, page);
    await expect(savedInput).toBeFocused();
    await expect(savedInput).toHaveValue("claude-opus-5-5");
    await savedInput.fill("discard-this");
    await saved
      .getByRole("button", { name: language === "en" ? "Cancel" : "Отмена" })
      .click();
    await expect(savedInput).toHaveCount(0);
    await expect(model).toBeFocused();
    await expect(save).toBeDisabled();

    await standing.getByRole("button", { name: text.addRule }).click();
    const added = standing.getByRole("group", { name: `${text.row} 2` });
    await choose(
      added.getByRole("combobox", { name: text.client }),
      "Claude Code",
      page,
    );
    await save.click();
    await expect(added.getByRole("alert")).toHaveText(text.modelError);
    await choose(
      added.getByRole("combobox", { name: text.model }),
      manual,
      page,
    );
    const input = added.getByRole("textbox", { name: inputName });
    await input.fill("invalid id");
    await added.getByRole("button", { name: useId }).click();
    await expect(input).toHaveAttribute("aria-invalid", "true");
    await expect(input).toBeFocused();
    await input.fill("other");
    await input.press("Enter");
    await expect(added.getByRole("combobox", { name: text.model })).toHaveText(
      "other",
    );
    await expect(
      added.getByRole("combobox", { name: text.effort }),
    ).toBeEnabled();
    await openRuleDetails(added);
    await choose(
      added.getByRole("combobox", { name: text.strengthComparison }),
      text.weaker,
      page,
    );

    const advanced = await openAdvanced(editor, text);
    const json = advanced.getByRole("textbox", { name: text.document });
    const draft = JSON.parse(await json.inputValue()) as typeof policy;
    expect(draft.kinds.standing).toEqual([
      policy.kinds.standing[0],
      { client: "claude_code", model: "other", tier: 2, effort: null },
    ]);
    const literal = "fixture/provider@2[1m]";
    draft.kinds.standing[0] = {
      ...draft.kinds.standing[0]!,
      model: literal,
      effort: null,
    };
    await json.fill(JSON.stringify(draft, null, 2));
    await advanced.locator("summary").click();
    await expect(model).toHaveText(literal);
    await choose(model, manual, page);
    await expect(savedInput).toHaveValue(literal);
    await savedInput.fill("fixture/provider@3[1m]");
    await saved.getByRole("button", { name: useId }).click();
    await expect(model).toHaveText("fixture/provider@3[1m]");
    await openRuleDetails(saved);
    await choose(
      saved.getByRole("combobox", { name: text.strengthComparison }),
      text.sameStrength,
      page,
    );
    await save.click();
    await expect(
      editor.getByText(text.repaired, { exact: true }),
    ).toBeVisible();
    await openAdvanced(editor, text);
    expect(JSON.parse(await json.inputValue()).kinds.standing).toEqual([
      {
        client: "claude_code",
        model: "fixture/provider@3[1m]",
        tier: 3,
        effort: null,
      },
      draft.kinds.standing[1],
    ]);
  });
}

test("requires resolving manual model IDs before saving a dirty policy", async ({
  page,
}, info) => {
  const text = labels.en;
  const policy = shortPolicy();
  const editor = await open(page, "en", "valid", {
    policy,
    collide: false,
    trackPolicyRequests: true,
  });
  const html = page.locator("html");
  const form = editor.locator("form.pick-form");
  const standing = editor.locator('[data-pick-kind="standing"]');
  const first = standing.getByRole("group", { name: "Rule 1" });
  const second = standing.getByRole("group", { name: "Rule 2" });
  const model = second.getByRole("combobox", { name: text.model });
  const input = second.getByRole("textbox", { name: "Model ID" });
  const save = editor.getByRole("button", { name: text.save });
  const advanced = editor.locator(".pick-policy-advanced");
  const literal = "fixture/provider@2[1m]";

  await choose(
    first.getByRole("combobox", { name: text.effort }),
    "Medium",
    page,
  );
  await expect(save).toBeEnabled();
  await choose(model, "Enter model ID…", page);
  await input.fill(literal);
  await expect(editor.getByRole("textbox", { name: "Model ID" })).toHaveCount(
    1,
  );
  await expect(
    second.getByText("Use the model ID or cancel to continue editing."),
  ).toBeVisible();
  await expect(save).toBeDisabled();
  await expect(
    editor.getByRole("button", { name: text.reload }),
  ).toBeDisabled();
  await expect(
    first.getByRole("combobox", { name: text.model }),
  ).toBeDisabled();
  await expect(
    second.getByRole("combobox", { name: text.client }),
  ).toBeDisabled();
  await expect(
    first.getByRole("button", { name: text.moveDown }),
  ).toBeDisabled();
  await expect(
    second.getByRole("button", { name: text.moveUp }),
  ).toBeDisabled();
  await expect(
    second.getByRole("button", { name: text.removeRule }),
  ).toBeDisabled();
  await expect(
    standing.getByRole("button", { name: text.addRule }),
  ).toBeDisabled();

  await input.press("Tab");
  await expect(input).not.toBeFocused();
  await expect(input).toHaveValue(literal);
  await expect(model).not.toHaveText(literal);
  await expect(advanced.locator("summary")).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await advanced.locator("summary").press("Enter");
  await expect(advanced).toHaveJSProperty("open", false);
  await standing.locator(":scope > summary").press("Enter");
  await expect(standing).toHaveJSProperty("open", true);
  await form.evaluate((element) =>
    (element as HTMLFormElement).requestSubmit(),
  );
  await expect(input).toHaveValue(literal);
  await expect(html).toHaveAttribute("data-pick-policy-writes", "0");

  await input.fill("invalid id");
  await input.press("Enter");
  await expect(input).toHaveAttribute("aria-invalid", "true");
  await expect(second.getByRole("alert")).toHaveText(
    "Enter a valid model ID without spaces.",
  );
  await form.evaluate((element) =>
    (element as HTMLFormElement).requestSubmit(),
  );
  await expect(input).toHaveValue("invalid id");
  await expect(input).toHaveAttribute("aria-invalid", "true");
  await expect(html).toHaveAttribute("data-pick-policy-writes", "0");
  await expect(html).toHaveAttribute("data-pick-policy-reads", "1");
  await expect(editor.getByText(text.repaired, { exact: true })).toHaveCount(0);

  await second.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(input).toHaveCount(0);
  await expect(save).toBeEnabled();
  const priorDraft = {
    ...policy,
    kinds: {
      ...policy.kinds,
      standing: [
        { ...policy.kinds.standing[0]!, effort: "medium" },
        policy.kinds.standing[1],
      ],
    },
  };
  await openAdvanced(editor, text);
  const json = advanced.getByRole("textbox", { name: text.document });
  expect(JSON.parse(await json.inputValue())).toEqual(priorDraft);
  await advanced.locator("summary").click();

  await choose(model, "Enter model ID…", page);
  await input.fill(literal);
  await second.getByRole("button", { name: "Use model ID" }).click();
  await expect(input).toHaveCount(0);
  await expect(model).toHaveText(literal);
  await expect(second.getByRole("combobox", { name: text.effort })).toHaveText(
    "Chosen by adehq",
  );
  const viewport = page.viewportSize()!;
  for (const width of [390, 1440]) {
    await page.setViewportSize({ ...viewport, width });
    await expectModelLabel(model, literal);
    await capture(page, info, `manual-model-effort-reset-${width}`, second);
  }
  await page.setViewportSize(viewport);
  await openRuleDetails(second);
  await choose(
    second.getByRole("combobox", { name: text.strengthComparison }),
    text.weaker,
    page,
  );
  await expect(html).toHaveAttribute("data-pick-policy-writes", "0");
  await save.click();
  await expect(editor.getByText(text.repaired, { exact: true })).toBeVisible();
  await expect(html).toHaveAttribute("data-pick-policy-writes", "1");
  await expect(html).toHaveAttribute("data-pick-policy-reads", "2");
  await openAdvanced(editor, text);
  expect(JSON.parse(await json.inputValue())).toEqual({
    ...priorDraft,
    kinds: {
      ...priorDraft.kinds,
      standing: [
        priorDraft.kinds.standing[0],
        { client: "claude_code", model: literal, tier: 2, effort: null },
      ],
    },
  });
});

test(
  "keeps a conflicted draft and its pending manual model ID until Cancel",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const text = labels.en;
    const conflictMessage =
      "The saved policy changed while you were editing. Your draft is still here.";
    const editor = await open(page, "en", "valid", {
      policy: shortPolicy(),
      collide: true,
      trackPolicyRequests: true,
    });
    const html = page.locator("html");
    const standing = editor.locator('[data-pick-kind="standing"]');
    const first = standing.getByRole("group", { name: "Rule 1" });
    const second = standing.getByRole("group", { name: "Rule 2" });
    const advanced = editor.locator(".pick-policy-advanced");
    const json = advanced.getByRole("textbox", { name: text.document });
    const rebase = editor.getByRole("button", { name: "Rebase draft" });
    const reload = editor.getByRole("button", { name: text.reload });
    await choose(
      first.getByRole("combobox", { name: text.effort }),
      "Medium",
      page,
    );
    await editor.getByRole("button", { name: text.save }).click();
    await expect(
      editor.getByText(conflictMessage, { exact: true }),
    ).toBeVisible();
    await expect(rebase).toBeEnabled();
    await expect(json).toBeVisible();
    const conflictedDraft = await json.inputValue();
    await advanced.locator("summary").click();

    await choose(
      second.getByRole("combobox", { name: text.model }),
      "Enter model ID…",
      page,
    );
    const input = second.getByRole("textbox", { name: "Model ID" });
    await input.fill("fixture/pending");
    await expect(rebase).toBeDisabled();
    await expect(reload).toBeDisabled();
    await expect(input).toHaveValue("fixture/pending");
    await expect(html).toHaveAttribute("data-pick-policy-writes", "1");
    await expect(html).toHaveAttribute("data-pick-policy-reads", "2");

    await second.getByRole("button", { name: "Cancel", exact: true }).click();
    await expect(rebase).toBeEnabled();
    await expect(reload).toBeEnabled();
    await openAdvanced(editor, text);
    await expect(json).toHaveValue(conflictedDraft);
    await expect(
      editor.getByText(conflictMessage, { exact: true }),
    ).toBeVisible();
    await expect(html).toHaveAttribute("data-pick-policy-writes", "1");
    await expect(html).toHaveAttribute("data-pick-policy-reads", "2");
  },
);

test(
  "exposes a saved literal ID alongside a catalogue row with the same label",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const policy = shortPolicy();
    const savedId = "claude-opus-5-5-20261201";
    policy.kinds.standing[0] = { ...policy.kinds.standing[0]!, model: savedId };
    const editor = await open(page, "en", "valid", { policy });
    const row = editor
      .locator('[data-pick-kind="standing"]')
      .getByRole("group", { name: "Rule 1" });
    const model = row.getByRole("combobox", { name: "Model" });
    await openRuleDetails(row);
    await expect(
      row.getByText(savedId, { exact: true }).filter({ visible: true }),
    ).toBeVisible();
    await expect(model).toHaveAttribute("title", savedId);
    await model.click();
    const choices = page.getByRole("option", {
      name: "Claude Opus 5.5",
      exact: true,
    });
    await expect(choices).toHaveCount(2);
    await expect(
      choices.and(page.locator('[aria-description="claude-opus-5-5"]')),
    ).toBeEnabled();
    const saved = choices.and(page.locator(`[aria-description="${savedId}"]`));
    await expect(saved).toBeDisabled();
    await expect(saved).toHaveAttribute("aria-selected", "true");
  },
);

test(
  "clears invalid effort from catalogued empty and encoded effort rows",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const text = labels.en;
    const policy = shortPolicy();
    policy.kinds.standing = [
      {
        client: "claude_code",
        model: "fixture-sonnet-model",
        tier: 3,
        effort: "max",
      },
      {
        client: "antigravity",
        model: "gemini-4-neon-high",
        tier: 3,
        effort: "max",
      },
    ];
    const editor = await open(page, "en", "valid", {
      policy,
      catalogMode: "fixed",
      collide: false,
    });
    const standing = editor.locator('[data-pick-kind="standing"]');
    for (const index of [1, 2]) {
      const effort = standing
        .getByRole("group", { name: `Rule ${index}` })
        .getByRole("combobox", { name: text.effort });
      await expect(effort).toBeEnabled();
      await expect(effort).toHaveText("Maximum");
      await effort.click();
      const saved = page.getByRole("option", { name: "Maximum", exact: true });
      await expect(saved).toBeVisible();
      await expect(saved).toBeDisabled();
      await expect(saved).toHaveAttribute("aria-selected", "true");
      await expect(
        page.getByRole("option", { name: "High", exact: true }),
      ).toHaveCount(0);
      await page
        .getByRole("option", { name: "Clear effort", exact: true })
        .click();
      await expect(effort).toBeDisabled();
    }
    await editor.getByRole("button", { name: text.save }).click();
    await expect(
      editor.getByText(text.repaired, { exact: true }),
    ).toBeVisible();
    const advanced = await openAdvanced(editor, text);
    expect(
      JSON.parse(
        await advanced
          .getByRole("textbox", { name: text.document })
          .inputValue(),
      ).kinds.standing,
    ).toEqual(policy.kinds.standing.map((row) => ({ ...row, effort: null })));
  },
);

test("watches the negotiated cache only while a rule model menu is open", async ({
  page,
}) => {
  await page.clock.install();
  const text = labels.en;
  const policy = shortPolicy();
  policy.kinds.standing[1] = {
    client: "codex",
    model: "gpt-6.2-sol",
    tier: 4,
    effort: "high",
  };
  const editor = await open(page, "en", "valid", {
    policy,
    catalogMode: "passive",
  });
  const row = editor
    .locator('[data-pick-kind="standing"]')
    .getByRole("group", { name: "Rule 2" });
  const model = row.getByRole("combobox", { name: text.model });
  const effort = row.getByRole("combobox", { name: text.effort });
  const modelMenu = row.getByRole("listbox", {
    name: text.model,
    includeHidden: true,
  });
  const effortMenu = row.getByRole("listbox", {
    name: text.effort,
    includeHidden: true,
  });
  // Read the closed effort menu without closing the watched model menu.
  const expectFallbackEfforts = async () => {
    const savedModel = modelMenu.locator('[data-value="model:gpt-6.2-sol"]');
    await expect(savedModel).toHaveAttribute("aria-selected", "true");
    await expect(savedModel).toHaveAttribute("aria-disabled", "true");
    await expect(
      modelMenu.locator('[data-value="model:fixture-cache-replacement"]'),
    ).toHaveCount(1);
    await expect(effort).toBeEnabled();
    await expect(
      effortMenu.getByRole("option", { includeHidden: true }),
    ).toHaveText([
      "Chosen by adehq",
      "Low",
      "Medium",
      "High",
      "Extra high",
      "Maximum",
    ]);
    await expect(effortMenu.locator('[aria-disabled="true"]')).toHaveCount(0);
  };
  const html = page.locator("html");
  const releasePassive = () =>
    page.evaluate(() =>
      window.dispatchEvent(new Event("fixture:pick-release-passive")),
    );
  await expect(effort).toBeEnabled();
  await page.clock.runFor(2_100);
  await expect(html).not.toHaveAttribute("data-pick-passive-reads", /.+/);
  await model.click();
  await page.clock.runFor(2_100);
  await expect(html).toHaveAttribute("data-pick-passive-reads", "1");
  await releasePassive();
  await expect(
    page.getByRole("option", { name: "Fixture Cache Replacement" }),
  ).toBeEnabled();
  await expectFallbackEfforts();
  await page.clock.runFor(2_100);
  await expect(html).toHaveAttribute("data-pick-passive-reads", "2");
  await model.press("Escape");
  await releasePassive();
  await page.clock.runFor(2_100);
  await expect(html).toHaveAttribute("data-pick-passive-reads", "2");
  await expectFallbackEfforts();
  await expect(editor.getByRole("button", { name: text.save })).toBeDisabled();

  await model.click();
  await expect(effort).toBeEnabled();
  // Change the client without an outside pointer event closing Model first.
  await row.getByRole("combobox", { name: text.client }).press("Enter");
  await page
    .getByRole("option", { name: "Claude Code", exact: true })
    .evaluate((option) => (option as HTMLElement).click());
  await expect(model).toHaveAttribute("aria-expanded", "false");
  await page.clock.runFor(2_100);
  await expect(html).toHaveAttribute("data-pick-passive-reads", "2");

  await choose(row.getByRole("combobox", { name: text.client }), "Codex", page);
  await model.click();
  await page.clock.runFor(2_100);
  await expect(html).toHaveAttribute("data-pick-passive-reads", "3");
  // Remove the watched row with its passive reply still pending.
  await row
    .getByRole("button", { name: text.removeRule })
    .evaluate((button) => (button as HTMLButtonElement).click());
  await expect(row).toHaveCount(0);
  await releasePassive();
  await page.clock.runFor(2_100);
  await expect(html).toHaveAttribute("data-pick-passive-reads", "3");
  await expect(html).not.toHaveAttribute("data-pick-refresh-requested", "");
});

test("model rules show the version, offer family efforts and save a word comparison", async ({
  page,
}, info) => {
  const text = labels.ru;
  await page.setViewportSize({ width: 1200, height: 900 });
  const editor = await open(
    page,
    "ru",
    "valid",
    {
      policy: shortPolicy(),
      accounts: [weeklyOnly, pausedAccount],
      catalogMode: "versioned",
      collide: false,
      trackPolicyRequests: true,
    },
    true,
  );
  const overview = editor.locator(".pick-rules-overview");
  await expect(overview.locator(".pick-rule-group")).toHaveCount(4);
  await expect(overview.locator("details[open]")).toHaveCount(0);
  await capture(page, info, "ade-1141-ru-1200-first-rules", overview);
  await editor.getByRole("button", { name: text.own, exact: true }).click();
  const standing = editor.locator('[data-pick-kind="standing"]');
  const row = standing.getByRole("group", { name: `${text.row} 1` });
  const effort = row.getByRole("combobox", { name: text.effort });
  const model = row.getByRole("combobox", { name: text.model });
  const comparison = row.getByRole("combobox", {
    name: "Сильнее или слабее, чем Claude Sonnet?",
  });

  await expect(model).toHaveText("Claude Opus 5.5");
  await choose(effort, "Среднее", page);
  await openRuleDetails(row);
  await expect(row.getByText(longLabel, { exact: false })).toBeVisible();
  await capture(page, info, "ade-1141-ru-1200-own-rules", row);
  await row.locator(".pick-rule-details summary").click();
  await model.click();
  const versions = row.getByRole("listbox", { name: text.model, exact: true });
  await expect(
    versions.getByRole("option", { name: "Claude Opus 5.6", exact: true }),
  ).toBeEnabled();
  await expect(
    versions.getByRole("option", {
      name: "Claude Opus, всегда новейшая (сейчас 5.6)",
      exact: true,
    }),
  ).toBeEnabled();
  await shot(page, {
    path: info.outputPath("ade-1141-ru-1200-models.png"),
    animations: "disabled",
  });
  await versions
    .getByRole("option", {
      name: "Claude Opus, всегда новейшая (сейчас 5.6)",
      exact: true,
    })
    .click();
  await expect(comparison).toHaveCount(0);
  await expect(row.getByRole("spinbutton")).toHaveCount(0);
  await expect(effort).toHaveText("Среднее");
  const advanced = await openAdvanced(editor, text);
  const document = advanced.getByRole("textbox", { name: text.document });
  expect(
    JSON.parse(await document.inputValue()).kinds.standing[0],
  ).toMatchObject({
    model: "opus",
    effort: "medium",
    tier: 4,
  });
  await advanced.locator("summary").click();

  await choose(model, "Fixture Unrated", page);
  await openRuleDetails(row);
  await choose(comparison, "Слабее", page);
  await expect(comparison).toHaveText("Слабее");
  for (const width of [390, 1024, 1200, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await capture(page, info, `strength-${width}`, row);
  }

  await openAdvanced(editor, text);
  const draft = JSON.parse(await document.inputValue()) as ReturnType<
    typeof shortPolicy
  >;
  expect(draft.kinds.standing[0]).toMatchObject({
    model: "fixture-unrated-model",
    tier: 2,
  });
  draft.kinds.standing[0]!.tier = 27;
  await document.fill(JSON.stringify(draft, null, 2));
  const save = editor.getByRole("button", { name: text.save, exact: true });
  await save.click();
  await expect(
    editor.getByText(
      "Недопустимая сила модели. Выберите сравнение с Claude Sonnet.",
      { exact: true },
    ),
  ).toBeVisible();
  expect(await sentPolicy(page)).toBeUndefined();
  await capture(page, info, "invalid-strength-1440", advanced);

  draft.kinds.standing[0]!.tier = 2;
  await document.fill(JSON.stringify(draft, null, 2));
  await save.click();
  await expect.poll(() => sentPolicy(page)).toEqual(draft);
  await expect(editor.getByText(text.repaired, { exact: true })).toBeVisible();
  await capture(page, info, "saved-strength-1440", advanced);
});

test("shows the full max effort label at 1200px in ru", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1200, height: 900 });
  const text = labels.ru;
  const policy = shortPolicy();
  policy.kinds.standing = [{ ...policy.kinds.standing![0]!, effort: "max" }];
  const editor = await open(page, "ru", "valid", { policy });
  const standing = editor.locator('[data-pick-kind="standing"]');
  await expect(
    standing.locator(".pick-rule-controls label").last(),
  ).toBeVisible();
  const effort = standing.getByRole("combobox", { name: text.effort });
  const value = effort.locator(".dropdown-value");
  await expect(value).toBeVisible();
  await expect(value).toHaveText("Максимальное");
  await page.evaluate(() => document.fonts.ready);
  const { visibleWidth, textWidth } = await value.evaluate((element) => ({
    visibleWidth: element.clientWidth,
    textWidth: element.scrollWidth,
  }));
  expect(textWidth).toBeLessThanOrEqual(visibleWidth);
  await capture(page, info, "ru-1200-max-effort", standing);
});

test(
  "saves one policy with edits from both the form and JSON",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const text = labels.en;
    const policy = shortPolicy();
    const editor = await open(page, "en", "valid", { policy, collide: false });
    const rule = editor
      .locator('[data-pick-kind="standing"]')
      .getByRole("group", { name: "Rule 1" });
    await choose(
      rule.getByRole("combobox", { name: text.model }),
      "Fixture Claude",
      page,
    );
    await expect(
      rule.getByRole("combobox", { name: text.strengthComparison }),
    ).toHaveCount(0);
    const advanced = await openAdvanced(editor, text);
    const json = advanced.getByRole("textbox", { name: text.document });
    const derived = JSON.parse(await json.inputValue()) as typeof policy;
    expect(derived.kinds.standing[0]).toMatchObject({
      model: "claude-sonnet-5-5",
      tier: 3,
    });
    await advanced.locator("summary").click();
    await choose(
      rule.getByRole("combobox", { name: text.model }),
      "Fixture Unrated",
      page,
    );
    const strength = rule.getByRole("combobox", {
      name: text.strengthComparison,
    });
    await expect(strength).toHaveText("Choose a comparison");
    await openRuleDetails(rule);
    await choose(strength, text.weaker, page);
    await choose(
      rule.getByRole("combobox", { name: text.effort }),
      "Chosen by adehq",
      page,
    );
    await openAdvanced(editor, text);
    const formDraft = JSON.parse(await json.inputValue()) as typeof policy;
    const expected = {
      ...policy,
      kinds: {
        ...policy.kinds,
        standing: [
          {
            ...policy.kinds.standing[0]!,
            model: "fixture-unrated-model",
            tier: 2,
            effort: null,
          },
          policy.kinds.standing[1]!,
        ],
      },
    };
    expect(formDraft).toEqual(expected);

    expected.kinds.standing[0] = {
      ...expected.kinds.standing[0]!,
      effort: "medium",
    };
    const edited = {
      ...expected,
      claude_reserve: { weekly_floor_pct: 65 },
    };
    await json.fill(JSON.stringify(edited));
    await advanced.locator("summary").click();
    await expect(rule.getByRole("combobox", { name: text.effort })).toHaveText(
      "Medium",
    );
    await editor.getByRole("button", { name: text.save }).click();
    await expect(
      editor.getByText(text.repaired, { exact: true }),
    ).toBeVisible();
    await editor
      .getByRole("button", { name: "Reload policy", exact: true })
      .click();
    await openAdvanced(editor, text);
    await expect(json).toHaveValue(JSON.stringify(edited, null, 2));
  },
);

for (const width of [390, 1024, 1200, 1440]) {
  test(`a changed list says so and can be given back at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const text = labels.ru;
    const editor = await open(page, "ru", "valid", {
      policy: defaultPolicy,
      collide: false,
      trackPolicyRequests: true,
      releaseKinds: defaultPolicy.kinds,
    });
    const html = page.locator("html");
    const own = editor.getByText(text.ownList, { exact: true });
    const save = editor.getByRole("button", { name: text.save });
    const standing = editor.locator('[data-pick-kind="standing"]');
    const efforts = standing.getByRole("combobox", { name: text.effort });
    await expect(efforts).toHaveCount(defaultPolicy.kinds.standing!.length);
    const before = await efforts.allTextContents();
    await expect(own).toHaveCount(0);

    await standing
      .getByRole("group", { name: `${text.row} 1`, exact: true })
      .getByRole("button", { name: text.moveDown, exact: true })
      .click();
    // One line, under the list that was changed.
    await expect(own).toHaveCount(1);
    await expect(standing.getByText(text.ownList)).toBeVisible();
    // An edit of another list has nothing to do with the button of this one.
    const review = editor.locator('[data-pick-kind="review"]');
    const reviewGroup = editor.locator("details.pick-rule-group").filter({
      has: page.locator('[data-pick-kind="review"]'),
    });
    if (
      !(await reviewGroup.evaluate((group: HTMLDetailsElement) => group.open))
    )
      await reviewGroup.locator(":scope > summary").click();
    if (!(await review.evaluate((kind: HTMLDetailsElement) => kind.open)))
      await review.locator(":scope > summary").click();
    await review
      .getByRole("group", { name: `${text.row} 1`, exact: true })
      .getByRole("button", { name: text.moveDown, exact: true })
      .click();
    await expect(own).toHaveCount(2);
    const giveBack = standing.getByRole("button", { name: text.releaseList });
    await capture(page, info, `ru-${width}-own-list`, giveBack);
    await save.click();
    await expect(
      editor.getByText(text.repaired, { exact: true }),
    ).toBeVisible();
    await expect(own).toHaveCount(2);
    await expect(html).toHaveAttribute("data-pick-policy-writes", "1");

    // The button changes the draft, and only the save counts.
    await giveBack.click();
    await expect(standing.getByText(text.ownList)).toHaveCount(0);
    await expect(review.getByText(text.ownList)).toBeVisible();
    expect(await efforts.allTextContents()).toEqual(before);
    await expect(save).toBeEnabled();
    await expect(html).toHaveAttribute("data-pick-policy-writes", "1");
    await save.click();
    await expect(html).toHaveAttribute("data-pick-policy-writes", "2");
    await expect(
      editor.getByText(text.repaired, { exact: true }),
    ).toBeVisible();
    await expect(review.getByText(text.ownList)).toBeVisible();
    const [first, second, ...rest] = defaultPolicy.kinds.review!;
    const saved = {
      ...defaultPolicy,
      kinds: { ...defaultPolicy.kinds, review: [second!, first!, ...rest] },
    };
    const advanced = await openAdvanced(editor, text);
    await expect(
      advanced.getByRole("textbox", { name: text.document }),
    ).toHaveValue(JSON.stringify(saved, null, 2));
  });
}

test(
  "a core that sends no lists of its own gets no line under a list",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const text = labels.en;
    const editor = await open(page, "en", "valid", {
      policy: defaultPolicy,
      collide: false,
    });
    await editor
      .locator('[data-pick-kind="standing"]')
      .getByRole("button", { name: text.moveDown, exact: true })
      .first()
      .click();
    await expect(editor.getByRole("button", { name: text.save })).toBeEnabled();
    await expect(editor.getByText(text.ownList, { exact: true })).toHaveCount(
      0,
    );
    await expect(
      editor.getByRole("button", { name: text.releaseList }),
    ).toHaveCount(0);
  },
);

test(
  "form save preserves entries that only JSON can represent",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const text = labels.en;
    const policy = shortPolicy();
    const editor = await open(page, "en", "valid", {
      policy,
      collide: false,
      inspectInvalidDraft: true,
    });
    const standing = policy.kinds.standing[0]!;
    const draft = {
      ...policy,
      kinds: {
        ...policy.kinds,
        standing: [{ ...standing, extra_row_field: { value: 7 } }, null],
        future_kind: [{ ...standing }],
      },
      extra_policy_field: [1, 2],
    };
    const advanced = await openAdvanced(editor, text);
    const json = advanced.getByRole("textbox", { name: text.document });
    await json.fill(JSON.stringify(draft));
    await advanced.locator("summary").click();

    const rule = editor
      .locator('[data-pick-kind="standing"]')
      .getByRole("group", { name: "Rule 1" });
    await choose(
      rule.getByRole("combobox", { name: text.model }),
      "Fixture Claude",
      page,
    );
    await editor.getByRole("button", { name: text.save }).click();
    await expect(
      editor.getByText("/kinds/future_kind · This field is not supported."),
    ).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(
          () => Reflect.get(window, "pickPolicyReplacement") as unknown,
        ),
      )
      .toEqual({
        ...draft,
        kinds: {
          ...draft.kinds,
          standing: [
            { ...draft.kinds.standing[0], model: "claude-sonnet-5-5", tier: 3 },
            null,
          ],
        },
      });
  },
);

test("rebases a draft, reviews overlapping edits and confirms discard", async ({
  page,
}) => {
  const editor = await open(page, "en");
  const text = labels.en;
  await openAdvanced(editor, text);
  const document = editor.getByRole("textbox", { name: text.document });
  const save = editor.getByRole("button", { name: text.save });
  await expect(document).toBeVisible();
  const duplicate = '{"version":1,"version":1}';
  await document.fill(duplicate);
  await save.click();
  await expect(editor.getByRole("alert")).toContainText("appears twice");
  const draft = JSON.stringify({
    ...defaultPolicy,
    fallback_kind: "review",
    owner: { ...defaultPolicy.owner, effort_ceiling: "max" },
  });
  await document.fill(draft);
  await save.click();
  await expect(
    editor.getByRole("status").filter({ hasText: text.conflict }),
  ).toBeVisible();
  await expect(document).toHaveValue(draft);
  const latest = editor.getByRole("textbox", { name: text.currentPolicy });
  await expect(latest).toHaveValue(/"fallback_kind": "design"/);
  await expect(save).toBeDisabled();
  await editor.getByRole("button", { name: text.reload }).click();
  const discard = editor.getByRole("group", { name: text.reload });
  await expect(discard).toBeVisible();
  await expect(document).toHaveValue(draft);
  await discard.getByRole("button", { name: "Keep editing" }).click();
  await editor.getByRole("button", { name: "Rebase draft" }).click();
  await expect(document).toHaveValue(/"fallback_kind": "review"/);
  await expect(document).toHaveValue(/"weekly_floor_pct": 65/);
  await expect(document).toHaveValue(/"effort_ceiling": "max"/);
  await expect(editor.locator(".pick-rebase-review code")).toHaveText(
    "/fallback_kind",
  );
  await expect(latest).toHaveValue(/"fallback_kind": "design"/);
  const rebased = await document.inputValue();
  await document.fill('{"version":1}');
  await save.click();
  await expect(editor.getByRole("alert")).toContainText(
    "/kinds · A required field is missing.",
  );
  await document.fill(rebased);
  await save.click();
  await expect(editor.getByText(text.repaired, { exact: true })).toBeVisible();
  await expect(save).toBeDisabled();
  await document.fill(draft);
  await editor.getByRole("button", { name: text.reload }).click();
  await discard.getByRole("button", { name: "Discard changes" }).click();
  await expect(document).toHaveValue(rebased);
});

test("repairs an invalid file with its repair revision", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const editor = await open(page, "en", "invalid", {
    policy: defaultPolicy,
    damaged: {
      path: policyPath,
      pointer: "/version",
      reason: "unknown_version",
      text: JSON.stringify({ ...defaultPolicy, version: 7 }, null, 2),
    },
  });
  const text = labels.en;
  const disclosure = editor.locator(".pick-policy-advanced");
  const notice = editor.locator("div:has(+ .pick-policy-advanced)");
  await expect(disclosure).toHaveJSProperty("open", true);
  await expect(notice.getByRole("alert")).toContainText(
    "/version · This policy version is not supported.",
  );
  const document = editor.getByRole("textbox", { name: text.document });
  // The file's own text, and not adehq's rules.
  await expect(document).toHaveValue(/"version": 7/);
  await capture(page, info, "en-1440-invalid-file", notice);
  await document.fill(JSON.stringify(defaultPolicy, null, 2));
  await editor.getByRole("button", { name: text.repair }).click();
  await expect(editor.getByText(text.repaired, { exact: true })).toBeVisible();
  await expect(editor.getByRole("alert")).toHaveCount(0);
});

/** Every kind of rule that a person can lose, with a comma too many at the end. */
const damagedLines = `{
  "version": 2,
  "owner": {"allow_fable": true},
  "fallback_kind": "design",
  "claude_reserve": {"weekly_floor_pct": 65},
  "paused_models": [{"client": "codex", "model": "gpt-6.2-sol", "since": "2026-12-20T10:00:00Z", "reason_code": "operator_hold"}],
  "account_rules": {"${primaryAccount.id}": {"reserve_pct": 10}},
  "kinds": {"review": [{"client": "codex", "model": "gpt-6.2-sol", "tier": 4, "effort": "high"}]},
  "projects": {
    "${teamProject.id}": {"paused": true},
    "${singleProject.id}": {"paused_models": [{"client": "codex", "model": "gpt-6.2-sol", "since": "2026-12-20T10:00:00Z", "reason_code": "operator_hold"}]}
  },
}`;
const damagedStarts =
  "Пока файл не исправлен, adehq сам агентов не запускает. Вы можете запустить агента вручную, если сами выберете аккаунт.";
const corrected = damagedLines.replace(/,\n}$/, "\n}");
const sentPolicy = (page: Page) =>
  page.evaluate(() => Reflect.get(window, "pickPolicySent") as unknown);

/** The mark behind the text and the part of the text that is in sight. */
const markInSight = (field: Locator) =>
  field.evaluate((element: HTMLTextAreaElement) => {
    const [left = 0, top = 0] = getComputedStyle(element)
      .backgroundPosition.split(" ")
      .map(Number.parseFloat);
    const [width = 0, height = 0] = getComputedStyle(element)
      .backgroundSize.split(" ")
      .map(Number.parseFloat);
    const { scrollLeft, scrollTop, clientWidth, clientHeight } = element;
    const { scrollWidth, scrollHeight } = element;
    return {
      // From the mark to the end of the text, which the browser has laid out itself.
      characters: Math.round((scrollWidth - left) / width),
      lines: Math.round((scrollHeight - top) / height),
      selected: element.value.slice(
        element.selectionStart,
        element.selectionEnd,
      ),
      scrolled: scrollLeft > 0,
      inSight:
        left >= scrollLeft &&
        left < scrollLeft + clientWidth &&
        top >= scrollTop &&
        top < scrollTop + clientHeight,
    };
  });

for (const width of [390, 1024, 1200, 1440]) {
  test(`a damaged file is corrected in its own text at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const text = labels.ru;
    const editor = await open(page, "ru", "invalid", {
      policy: defaultPolicy,
      damaged: {
        path: policyPath,
        pointer: "",
        reason: "malformed_json",
        text: damagedLines,
      },
      damagedCopy: policyCopy,
    });
    const notice = editor.locator("div:has(+ .pick-policy-advanced)");
    await expect(notice.getByText(text.damaged, { exact: true })).toBeVisible();
    await expect(notice.getByRole("alert")).toHaveText(
      "Ошибка в записи JSON: лишняя или пропущенная запятая, кавычка или скобка.",
    );
    await expect(notice.getByText(`Файл: ${policyPath}`)).toBeVisible();
    await expect(notice.getByText("Строка 12, символ 4:")).toBeVisible();
    await expect(
      notice.getByText(damagedStarts, { exact: true }),
    ).toBeVisible();
    await expect(notice.locator("mark")).toHaveText(",");
    const document = editor.getByRole("textbox", { name: text.document });
    await expect(document).toHaveValue(damagedLines);
    await expect(document).toHaveAttribute("data-place");
    await expect
      .poll(() => markInSight(document))
      .toMatchObject({ selected: ",", inSight: true });
    await expect(
      editor.getByText("Перед заменой adehq сохранит копию файла рядом с ним."),
    ).toBeVisible();
    await capture(page, info, `ru-${width}-damaged-file`, notice);

    // Nothing goes to the core before the text can be read.
    const repair = editor.getByRole("button", {
      name: "Сохранить исправление",
    });
    await repair.click();
    await expect(editor.getByText("Исправьте синтаксис JSON.")).toBeVisible();
    expect(await sentPolicy(page)).toBeUndefined();
    await document.fill(corrected);
    await expect(document).not.toHaveAttribute("data-place");
    await repair.click();
    await expect(
      editor.getByText(
        `Правила сохранены. Копия повреждённого файла: ${policyCopy}`,
        { exact: true },
      ),
    ).toBeVisible();
    expect(await sentPolicy(page)).toEqual(JSON.parse(corrected));
    await expect(notice.getByRole("alert")).toHaveCount(0);
  });
}

for (const width of [390, 1440]) {
  test(`adehq's rules are taken after the losses are named at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const text = labels.ru;
    const editor = await open(page, "ru", "invalid", {
      policy: defaultPolicy,
      damaged: {
        path: policyPath,
        pointer: "",
        reason: "malformed_json",
        text: damagedLines,
      },
      damagedCopy: policyCopy,
    });
    const take = editor.getByRole("button", { name: text.takeRelease });
    const confirm = editor.getByRole("group", { name: text.takeRelease });
    const cancel = confirm.getByRole("button", { name: text.cancel });
    // A text that cannot be read names nothing.
    await take.click();
    await expect(
      confirm.getByText(/^Все ваши правила из файла пропадут: паузы проектов,/),
    ).toBeVisible();
    await expect(confirm.getByRole("listitem")).toHaveCount(0);
    await cancel.click();
    await expect(confirm).toHaveCount(0);

    const document = editor.getByRole("textbox", { name: text.document });
    await document.fill(corrected);
    await take.click();
    await expect(confirm.getByRole("listitem")).toHaveText([
      `Паузы проектов: ${teamProject.name}. adehq снова будет запускать там агентов.`,
      "Запреты моделей: GPT-6.2 Sol",
      "Пределы усилия и правило для Fable",
      `Правила аккаунтов: ${primaryAccount.label}`,
      "Резерв Claude",
      "Запасной тип задач",
      /^Ваши списки моделей: \S/,
      `Другие правила проектов: ${singleProject.name}`,
    ]);
    await capture(page, info, `ru-${width}-take-release`, confirm);
    await cancel.click();
    expect(await sentPolicy(page)).toBeUndefined();
    await expect(document).toHaveValue(corrected);

    await take.click();
    await confirm.getByRole("button", { name: text.takeRelease }).click();
    await expect(
      editor.getByText(
        `Правила сохранены. Копия повреждённого файла: ${policyCopy}`,
        { exact: true },
      ),
    ).toBeVisible();
    expect(await sentPolicy(page)).toEqual({ version: 2 });
    await expect(take).toHaveCount(0);
  });

  test(`a file without access says why and where at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const editor = await open(page, "ru", "unavailable", {
      policy: defaultPolicy,
      unreadable: { path: policyPath, reason: "no_access" },
    });
    const notice = editor.locator("div:has(+ .pick-policy-advanced)");
    await expect(notice.getByRole("alert")).toHaveText(
      "У adehq нет доступа к файлу. Исправьте это и загрузите правила заново.",
    );
    await expect(notice.getByText(`Файл: ${policyPath}`)).toBeVisible();
    await expect(
      notice.getByText(damagedStarts, { exact: true }),
    ).toBeVisible();
    await expect(editor.locator(".pick-policy-advanced")).toBeHidden();
    await capture(page, info, `ru-${width}-no-access`, notice);
    await editor
      .getByRole("button", { name: "Загрузить правила заново" })
      .click();
    await expect(editor.getByText(/^У adehq нет доступа/)).toHaveCount(0);
    await expect(
      editor.getByRole("textbox", { name: labels.ru.document }),
    ).toBeVisible();
  });
}

/** A comma too many before the last bracket of a file that is one long line. */
function longLine(note = "") {
  const rules = Object.fromEntries(
    Array.from({ length: 40 }, (_, index) => [
      `01a254bc-f780-7001-8001-5eed000001${String(index).padStart(2, "0")}`,
      { reserve_pct: 5 },
    ]),
  );
  const line = JSON.stringify({ version: 2, note, account_rules: rules });
  return `${line.slice(0, -1)},}`;
}
const damagedText = (text: string) => ({
  path: policyPath,
  pointer: "",
  reason: "malformed_json",
  text,
});

for (const [name, note] of [
  ["one long line", ""],
  ["a long line with accents of their own", "e\u0301".repeat(200)],
] as const) {
  test(`a file in ${name} is scrolled to its error`, async ({ page }) => {
    const line = longLine(note);
    const editor = await open(page, "en", "invalid", {
      policy: defaultPolicy,
      damaged: damagedText(line),
    });
    const document = editor.getByRole("textbox", { name: labels.en.document });
    await expect(document).toHaveAttribute("data-place");
    await expect
      .poll(() => markInSight(document))
      .toMatchObject({
        selected: ",",
        scrolled: true,
        inSight: true,
        characters: 2,
      });
    // The page does not take the focus for it.
    await expect(document).not.toBeFocused();
    await expect(
      editor.getByText(`Line 1, character ${String(line.length - 1)}:`),
    ).toBeVisible();
  });
}

test("a whole file of many lines is scrolled to its error", async ({
  page,
}) => {
  const whole = JSON.stringify(defaultPolicy, null, 2);
  const editor = await open(page, "en", "invalid", {
    policy: defaultPolicy,
    damaged: damagedText(whole.replace(/\n}$/, ",\n}")),
  });
  const document = editor.getByRole("textbox", { name: labels.en.document });
  await expect(document).toHaveAttribute("data-place");
  await expect
    .poll(() => markInSight(document))
    .toMatchObject({ selected: ",", inSight: true, lines: 2 });
});

/** Event: the font comes late over a slow connection, and the person already reads the text. */
test("a damaged file stays where the person has moved it", async ({ page }) => {
  await page.addInitScript(() => {
    const { fonts } = window.document;
    const load = fonts.load.bind(fonts);
    const held = new Promise<void>((release) =>
      Object.assign(window, { releaseFont: release }),
    );
    fonts.load = (font, text) => held.then(() => load(font, text));
  });
  const editor = await open(page, "en", "invalid", {
    policy: defaultPolicy,
    damaged: damagedText(longLine()),
  });
  const document = editor.getByRole("textbox", { name: labels.en.document });
  await document.evaluate((field) => (field.scrollLeft = 300));
  await expect(document).not.toHaveAttribute("data-place");
  await page.evaluate(() => {
    (Reflect.get(window, "releaseFont") as () => void)();
  });
  await expect(document).toHaveAttribute("data-place");
  await expect(document).toHaveJSProperty("scrollLeft", 300);
});

test(
  "a damaged file that is no text leaves adehq's rules",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const editor = await open(page, "en", "invalid", {
      policy: defaultPolicy,
      damaged: { path: policyPath, pointer: "", reason: "malformed_json" },
    });
    const text = labels.en;
    await expect(
      editor.getByText(/^The rules file is damaged and cannot be shown:/),
    ).toBeVisible();
    await expect(editor.getByText(`File: ${policyPath}`)).toBeVisible();
    await expect(
      editor.getByRole("textbox", { name: text.document }),
    ).toHaveCount(0);
    await expect(editor.getByRole("button", { name: text.repair })).toHaveCount(
      0,
    );
    await editor.getByRole("button", { name: text.takeRelease }).click();
    await editor
      .getByRole("group", { name: text.takeRelease })
      .getByRole("button", { name: text.takeRelease })
      .click();
    await expect(
      editor.getByText(text.repaired, { exact: true }),
    ).toBeVisible();
    expect(await sentPolicy(page)).toEqual({ version: 2 });
  },
);

test(
  "a draft kept over a damaged file is not called the file's text",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const text = labels.en;
    const editor = await open(page, "en", "valid", {
      policy: defaultPolicy,
      collide: true,
      damaged: {
        path: policyPath,
        pointer: "",
        reason: "malformed_json",
        text: damagedLines,
      },
    });
    await editor
      .locator('[data-pick-kind="standing"]')
      .getByRole("button", { name: text.moveDown, exact: true })
      .first()
      .click();
    await editor.getByRole("button", { name: text.save }).click();
    await editor.getByRole("button", { name: "Rebase draft" }).click();
    await expect(
      editor.getByText(
        "The rules file is damaged. The editor holds your draft, not the file's text. Saving the draft replaces the file.",
        { exact: true },
      ),
    ).toBeVisible();
    await expect(editor.getByText(text.damaged, { exact: true })).toHaveCount(
      0,
    );
    const [first, second, ...rest] = defaultPolicy.kinds.standing!;
    const draft = {
      ...defaultPolicy,
      kinds: { ...defaultPolicy.kinds, standing: [second!, first!, ...rest] },
    };
    await expect(
      editor.getByRole("textbox", { name: text.document }),
    ).toHaveValue(JSON.stringify(draft, null, 2));
    const file = editor.getByRole("textbox", {
      name: "Text of the damaged file",
    });
    await expect(file).toHaveValue(damagedLines);
    await expect(file).toHaveJSProperty("readOnly", true);
    await editor.getByRole("button", { name: text.repair }).click();
    await expect(
      editor.getByText(text.repaired, { exact: true }),
    ).toBeVisible();
    expect(await sentPolicy(page)).toEqual(draft);
    await expect(file).toHaveCount(0);
  },
);

/** Event: the person brings rules back from the copy of a damaged file. */
test(
  "changes pasted over a file in force leave its other rules",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const text = labels.en;
    // A pause that is in force and that the pasted text does not name.
    const inForce = {
      ...defaultPolicy,
      projects: { [teamProject.id]: { paused: true } },
    } as unknown as Pick_policy_policy;
    const pasted = JSON.stringify({
      version: 2,
      owner: { allow_fable: true },
      projects: { [singleProject.id]: { paused: true } },
    });
    const whole = {
      ...inForce,
      owner: { ...inForce.owner, allow_fable: true },
      projects: {
        [teamProject.id]: { paused: true },
        [singleProject.id]: { paused: true },
      },
    };
    const editor = await open(page, "en", "valid", {
      policy: inForce,
      collide: false,
    });
    const disclosure = await openAdvanced(editor, text);
    const document = disclosure.getByRole("textbox", { name: text.document });
    const shown = async () =>
      JSON.parse(await document.inputValue()) as unknown;
    // Once more, when the draft has the result already.
    for (let paste = 0; paste < 2; paste += 1) {
      await document.fill(pasted);
      await expect.poll(shown).toEqual(whole);
    }
    await disclosure.locator("summary").click();
    await expect(
      editor
        .locator('[data-pick-kind="standing"]')
        .getByRole("combobox", { name: text.effort }),
    ).toHaveCount(defaultPolicy.kinds.standing!.length);
    expect(await sentPolicy(page)).toBeUndefined();
    await editor.getByRole("button", { name: text.save }).click();
    await expect(
      editor.getByText(text.repaired, { exact: true }),
    ).toBeVisible();
    expect(await sentPolicy(page)).toEqual(whole);
  },
);

/** Event: the person has changed the rules, reloads them, and the file cannot be read. */
test(
  "a draft stays in the editor when a reload brings nothing",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const text = labels.en;
    const editor = await open(page, "en", "valid", {
      policy: defaultPolicy,
      collide: false,
      unreadable: { path: policyPath, reason: "no_access" },
    });
    const disclosure = await openAdvanced(editor, text);
    const document = disclosure.getByRole("textbox", { name: text.document });
    const draft = JSON.stringify(
      { ...defaultPolicy, fallback_kind: "design" },
      null,
      2,
    );
    await document.fill(draft);
    await page.evaluate(() => {
      window.document.documentElement.dataset.policyLoadFails = "";
    });

    // The page asks before it drops the draft.
    const reload = editor.getByRole("button", { name: text.reload });
    const question = editor.getByRole("group", { name: text.reload });
    await reload.click();
    await question.getByRole("button", { name: "Keep editing" }).click();
    await expect(question).toHaveCount(0);
    await expect(editor.getByRole("alert")).toHaveCount(0);
    await expect(document).toHaveValue(draft);

    // The person agrees, but there is nothing to put in its place.
    await reload.click();
    await question.getByRole("button", { name: "Discard changes" }).click();
    await expect(editor.getByRole("alert")).toHaveText(
      /^adehq has no access to the file\./,
    );
    await expect(question).toHaveCount(0);
    await expect(disclosure).toBeVisible();
    await expect(document).toBeVisible();
    await expect(document).toHaveValue(draft);
    await expect(document).toBeEditable();

    // The draft goes only when the rules are there again, and the page asks again.
    await page.evaluate(() => {
      delete window.document.documentElement.dataset.policyLoadFails;
    });
    await reload.click();
    await question.getByRole("button", { name: "Discard changes" }).click();
    await expect(document).toHaveValue(JSON.stringify(defaultPolicy, null, 2));
    await expect(editor.getByRole("alert")).toHaveCount(0);
  },
);

test(
  "shows a failed policy load and opens the editor for retry",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const editor = await open(page, "en", "unavailable");
    const disclosure = editor.locator(".pick-policy-advanced");
    const notice = editor.locator("div:has(+ .pick-policy-advanced)");
    await expect(notice.getByRole("alert")).toContainText(
      "Operating system error",
    );
    // It would be empty without a policy.
    await expect(disclosure).toBeHidden();
    await editor.getByRole("button", { name: "Reload policy" }).click();
    await expect(
      disclosure.getByRole("textbox", { name: labels.en.document }),
    ).toHaveValue(/"version": 1/);
    await expect(editor.getByRole("alert")).toHaveCount(0);
    await expect(disclosure).toHaveJSProperty("open", true);
  },
);

// ADE-567: what the core answers while a button of the rules is down waits for
// the release, so the button stays under the finger.
for (const width of [390, 1440]) {
  test.describe(`rules pressed as the core answers, ${width}px`, () => {
    test.use({ viewport: { width, height: width === 390 ? 844 : 900 } });
    const text = labels.ru;
    const raiseSecond = (editor: Locator) =>
      editor
        .locator('[data-pick-kind="standing"]')
        .getByRole("group", { name: `${text.row} 2` })
        .getByRole("button", { name: text.moveUp, exact: true })
        .press("Enter");
    const frames =
      (page: Page, info: TestInfo, name: string) => (moment: string) =>
        shot(page, {
          path: info.outputPath(`ade-567-${name}-${moment}-ru-${width}.png`),
          animations: "disabled",
        });

    test("a model list comes under «Save»", async ({ page }, info) => {
      const policy = shortPolicy();
      const [rule] = policy.kinds.client;
      // Keep the last rule’s details open while the delayed account reply changes its source.
      policy.kinds.client = [rule!, { ...rule!, model: "fixture-unlisted" }];
      await addLateAnswers(page, "account.model_options");
      const editor = await open(page, "ru", "valid", {
        policy,
        collide: false,
      });
      const frame = frames(page, info, "rules");
      await raiseSecond(editor);
      await answerIsLate(page);
      const lastRule = editor
        .locator('[data-pick-kind="client"]')
        .getByRole("group", { name: "Правило 2" });
      await openRuleDetails(lastRule);
      const source = lastRule.locator(".pick-rule-source").last();
      await expect(source).toHaveText(
        "Нет вариантов из аккаунта по умолчанию.",
      );
      const moved = await pressThroughAnswer(
        page,
        editor.getByRole("button", { name: text.save, exact: true }),
        () => frame("pressed").then(() => undefined),
      );
      await expect(source).toHaveText(
        `Варианты из аккаунта Claude Code по умолчанию (${primaryAccount.label}).`,
      );
      await frame("released");
      expect(moved).toBeLessThan(1);
      await expect.poll(() => sentTimes(page, "pick.policy.replace")).toBe(1);
      await expect(
        editor.getByText(text.repaired, { exact: true }),
      ).toBeVisible();
    });

    // A save locks the buttons, but not the heading of the rules in JSON.
    test("a conflict comes under the JSON heading", async ({ page }, info) => {
      await addLateAnswers(page);
      const editor = await open(page, "ru", "valid", {
        policy: shortPolicy(),
        collide: true,
      });
      const frame = frames(page, info, "conflict");
      await raiseSecond(editor);
      await holdAnswers(page, "pick.policy.replace");
      await editor
        .getByRole("button", { name: text.save, exact: true })
        .click();
      await answerIsLate(page);
      await expect(editor.locator("#pick-policy-status")).toBeVisible();
      const conflict = editor
        .getByRole("status")
        .filter({ hasText: text.conflict });
      await expect(conflict).toHaveCount(0);
      const disclosure = editor.locator(".pick-policy-advanced");
      const moved = await pressThroughAnswer(
        page,
        disclosure.locator("summary"),
        () => frame("pressed").then(() => undefined),
      );
      await expect(conflict).toBeVisible();
      await expect(disclosure).toHaveJSProperty("open", true);
      await frame("released");
      expect(moved).toBeLessThan(1);
    });
  });
}

// ADE-726: an Add rule press still lands while the strength field loses focus.
// The comparison stays visible for an unknown model.
test(
  "a press under the strength lands as the strength goes",
  { tag: "@chromium" },
  async ({ page }) => {
    const text = labels.en;
    const editor = await open(page, "en", "valid", {
      policy: shortPolicy(),
      collide: false,
    });
    const standing = editor.locator('[data-pick-kind="standing"]');
    const rules = standing.getByRole("group", { name: /^Rule \d+$/ });
    await choose(
      rules.first().getByRole("combobox", { name: text.model }),
      "Fixture Unrated",
      page,
    );
    const strength = rules
      .first()
      .getByRole("combobox", { name: text.strengthComparison });
    await openRuleDetails(rules.first());
    await choose(strength, text.weaker, page);
    await expect(strength).toBeFocused();
    await expect(rules).toHaveCount(2);
    const moved = await pressInPlace(
      page,
      standing.getByRole("button", { name: "Add rule", exact: true }),
    );
    expect.soft(moved, "how far the button went").toBeLessThan(1);
    await expect(rules).toHaveCount(3);
    await expect(strength).toHaveText(text.weaker);
  },
);

test(
  "finds an earlier exact model and keeps a pinned rule until the person updates it",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const text = labels.ru;
    const policy = shortPolicy();

    await page.setViewportSize({ width: 390, height: 844 });
    const editor = await open(
      page,
      "ru",
      "valid",
      {
        policy,
        catalogMode: "versioned",
        collide: false,
        accounts: [weeklyOnly, pausedAccount],
      },
      true,
    );
    const auto = editor.locator(".pick-rules-overview");
    await expect(auto.locator(".pick-rule-group")).toHaveCount(4);
    await expect(auto.locator("details[open]")).toHaveCount(0);
    await capture(page, info, "ade-1141-ru-390-first-rules", auto);
    await editor.getByRole("button", { name: text.own, exact: true }).click();
    const row = editor
      .locator('[data-pick-kind="standing"]')
      .getByRole("group", { name: "Правило 1" });
    const model = row.getByRole("combobox", { name: text.model, exact: true });
    const list = row.getByRole("listbox", { name: text.model, exact: true });
    await expect(model).toHaveText("Claude Opus 5.5");
    await expect(
      editor.getByRole("button", { name: text.save }),
    ).toBeDisabled();
    await openRuleDetails(row);
    await expect(row.getByText(longLabel, { exact: false })).toBeVisible();
    await capture(page, info, "ade-1141-ru-390-own-rules", row);
    await row.locator(".pick-rule-details summary").click();
    await model.press("Enter");
    const search = row.getByRole("combobox", { name: "Название или версия" });
    await expect(search).toBeFocused();
    await expect(
      list.getByRole("option", { name: "Claude Opus 4.6", exact: true }),
    ).toHaveCount(0);
    const earlier = row.getByRole("button", {
      name: "Прежние версии",
      exact: true,
    });
    const oldVersion = list.getByRole("option", {
      name: "Claude Opus 4.6",
      exact: true,
    });
    await expect(earlier).toBeVisible();
    await earlier.press("Enter");
    await expect(oldVersion).toBeVisible();
    await row
      .getByRole("button", { name: "Свернуть прежние версии", exact: true })
      .press("Enter");
    await expect(oldVersion).toHaveCount(0);
    await search.fill("opus 4.6");
    await expect(
      list.getByRole("option", { name: "Claude Opus 4.6", exact: true }),
    ).toBeVisible();
    await shot(page, {
      path: info.outputPath("ade-1141-ru-390-search.png"),
      animations: "disabled",
    });
    await search.press("Enter");
    await expect(model).toBeFocused();
    await expect(model).toHaveText("Claude Opus 4.6");
    const upgrade = row.getByRole("button", {
      name: "Обновить строку до Claude Opus 5.6",
    });
    await expect(upgrade).toBeVisible();
    await upgrade.click();
    await expect(model).toHaveText("Claude Opus 5.6");
    await expect(await sentPolicy(page)).toBeUndefined();
    const advanced = await openAdvanced(editor, text);
    const document = advanced.getByRole("textbox", { name: text.document });
    expect(
      JSON.parse(await document.inputValue()).kinds.standing[0].model,
    ).toBe("claude-opus-5-6");
  },
);

test(
  "Set a model opens the matching kind for the only connected program",
  { tag: "@webkit" },
  async ({ page }) => {
    const text = labels.ru;
    await page.setViewportSize({ width: 390, height: 844 });
    const editor = await open(
      page,
      "ru",
      "valid",
      {
        accounts: [
          {
            ...weeklyOnly,
            client: "antigravity",
            label: "Учебный аккаунт Antigravity",
            sign_in: { ...weeklyOnly.sign_in, method: null },
            limits: null,
          },
          {
            ...pausedAccount,
            sign_in: { ...pausedAccount.sign_in, state: "signed_out" },
          },
        ],
        catalogMode: "unavailable",
        releaseKinds: defaultPolicy.kinds,
      },
      true,
    );
    const overview = editor.locator(".pick-rules-overview");
    const missing = "Нет правила для подключённой программы";
    const setModel = "Задать модель";
    const group = (name: string) =>
      overview.locator(".pick-rule-group").filter({
        has: page.locator("summary").getByText(name, { exact: true }),
      });
    const save = editor.getByRole("button", { name: text.save, exact: true });
    async function expectKind(kind: "standing" | "routine", heading: string) {
      await expect(overview).toBeHidden();
      await expect(
        editor.getByRole("heading", { name: text.own }),
      ).toBeVisible();
      const target = editor.locator(`[data-pick-kind="${kind}"]`);
      await expect(target).toHaveJSProperty("open", true);
      const summary = target.locator(":scope > summary");
      await expect(summary).toContainText(heading);
      await expect(summary).toBeFocused();
      await expect(
        target.getByRole("button", { name: text.addRule }),
      ).toBeEnabled();
      await expect(save).toBeDisabled();
    }

    const collapsed = group("Команда и общение")
      .locator(".pick-overview-missing")
      .filter({ visible: true });
    await expect(collapsed.getByText(missing, { exact: true })).toBeVisible();
    await collapsed
      .getByRole("button", { name: setModel, exact: true })
      .click();
    await expectKind("standing", "Постоянные роли");

    await editor
      .getByRole("button", { name: "К автоматическому выбору" })
      .click();
    const daily = group("Повседневная работа");
    await daily.locator("summary").click();
    const routine = daily.locator("section").filter({
      has: page.getByRole("heading", { name: "Рутинные задачи", exact: true }),
    });
    await expect(routine.getByText(missing, { exact: true })).toBeVisible();
    await routine.getByRole("button", { name: setModel, exact: true }).click();
    await expectKind("routine", "Рутинные задачи");
  },
);

test(
  "a mouse click opens earlier models while the model search has focus",
  { tag: "@webkit" },
  async ({ page }) => {
    const text = labels.en;
    const editor = await open(page, "en", "valid", {
      policy: shortPolicy(),
      catalogMode: "versioned",
    });
    const row = editor
      .locator('[data-pick-kind="standing"]')
      .getByRole("group", { name: "Rule 1", exact: true });
    const model = row.getByRole("combobox", { name: text.model, exact: true });
    const search = row.getByRole("combobox", { name: "Name or version" });
    const old = row.getByRole("option", {
      name: "Claude Opus 4.6",
      exact: true,
    });

    await expect(model).toHaveText("Claude Opus 5.5");
    await model.press("Enter");
    await expect(search).toBeFocused();
    await expect(old).toHaveCount(0);
    await row.getByRole("button", { name: "Earlier versions" }).click();
    await expect(search).toBeFocused();
    await expect(old).toBeVisible();
    await expect(model).toHaveAttribute("aria-expanded", "true");
    await search.click();
    await row.getByRole("button", { name: "Hide earlier versions" }).click();
    await expect(search).toBeFocused();
    await expect(old).toHaveCount(0);
    await expect(model).toHaveAttribute("aria-expanded", "true");

    await editor.getByRole("heading", { name: text.own, exact: true }).click();
    await expect(model).toHaveAttribute("aria-expanded", "false");
    await expect(model).toHaveText("Claude Opus 5.5");
  },
);

test("typing on a closed model picker searches from the first character", async ({
  page,
}) => {
  const editor = await open(page, "en", "valid", { catalogMode: "versioned" });
  const row = editor
    .locator('[data-pick-kind="standing"]')
    .getByRole("group", { name: "Rule 1", exact: true });
  const model = row.getByRole("combobox", { name: "Model", exact: true });
  const search = row.getByRole("combobox", { name: "Name or version" });
  await expect(model).toHaveText("Claude Opus 5.5");
  await model.press("4");
  await expect(search).toBeFocused();
  await expect(search).toHaveValue("4");
  await page.keyboard.type(".6");
  await expect(
    row.getByRole("option", { name: "Claude Opus 4.6" }),
  ).toBeVisible();
  await search.press("Escape");
  await expect(model).toBeFocused();
  await expect(model).toHaveText("Claude Opus 5.5");
});

const antigravityAccount = {
  ...primaryAccount,
  client: "antigravity",
  label: "Fixture Antigravity",
  sign_in: { ...primaryAccount.sign_in, method: null },
  limits: null,
} satisfies typeof primaryAccount;

test("Antigravity shows one row per version with its listed efforts", async ({
  page,
}) => {
  const text = labels.en;
  const policy = shortPolicy();
  policy.kinds.standing = [
    {
      client: "antigravity",
      model: "gemini-4-neon-medium",
      tier: 3,
      effort: null,
    },
  ];
  const editor = await open(page, "en", "valid", {
    policy,
    accounts: [antigravityAccount, pausedAccount],
    catalogModels: [
      "gemini-4-neon-xhigh",
      "gemini-4-neon-high",
      "gemini-4-neon-medium",
      "gemini-4-neon-low",
      "gemini-3-neon-low",
      "gemini-2-neon-high",
    ].map((id) => ({ id, output_micros_per_mtok: null, efforts: [] })),
  });
  const row = editor
    .locator('[data-pick-kind="standing"]')
    .getByRole("group", { name: "Rule 1", exact: true });
  const model = row.getByRole("combobox", { name: text.model, exact: true });
  const effort = row.getByRole("combobox", { name: text.effort, exact: true });
  await expect(effort).toHaveText("Medium");
  await model.click();
  const options = row.getByRole("listbox", { name: text.model, exact: true });
  const current = options.getByRole("option", {
    name: "Gemini 4 Neon",
    exact: true,
  });
  await expect(current).toHaveCount(1);
  await expect(current).toHaveAttribute(
    "data-value",
    "model:gemini-4-neon-medium",
  );
  await expect(current).toHaveAttribute("aria-selected", "true");
  const previous = options.getByRole("option", { name: "Gemini 3 Neon" });
  const earlier = options.getByRole("option", { name: "Gemini 2 Neon" });
  await expect(previous).toBeVisible();
  await expect(earlier).toHaveCount(0);
  await row.getByRole("button", { name: "Earlier versions" }).click();
  await expect(earlier).toBeVisible();
  await model.press("Escape");

  await effort.click();
  await expect(
    row.getByRole("listbox", { name: text.effort }).getByRole("option"),
  ).toHaveText(["Low", "Medium", "High", "Extra high"]);
  await row.getByRole("option", { name: "High", exact: true }).click();
  const advanced = await openAdvanced(editor, text);
  const draft: Pick_policy_policy = JSON.parse(
    await advanced.getByRole("textbox", { name: text.document }).inputValue(),
  );
  expect(draft.kinds.standing?.[0]).toMatchObject({
    model: "gemini-4-neon-high",
    effort: null,
  });
});

test("the rules overview shows saved rules and leaves release versions to the account", async ({
  page,
}) => {
  const policy = structuredClone(defaultPolicy);
  policy.kinds.client = [
    {
      client: "claude_code",
      model: "claude-opus-4-6",
      tier: 4,
      effort: "high",
    },
  ];
  const editor = await open(
    page,
    "en",
    "valid",
    { policy, releaseKinds: defaultPolicy.kinds, catalogMode: "versioned" },
    true,
  );
  const overview = editor.locator(".pick-rules-overview");
  const group = overview.locator("details").filter({
    has: page.getByText("Team and conversations", { exact: true }),
  });
  await expect(group.locator("summary")).toContainText("Claude Opus");
  await expect(group.locator("summary")).not.toContainText("5.5");
  await expect(group.locator("summary")).not.toContainText("5.6");
  await group.locator("summary").click();
  const client = group.locator("section").filter({
    has: page.getByRole("heading", { name: "Client conversations" }),
  });
  await expect(
    client.getByText(labels.en.ownList, { exact: true }),
  ).toBeVisible();
  await expect(
    client.getByText("Claude Opus 4.6", { exact: true }),
  ).toBeVisible();
  await expect(
    group.getByText("Version depends on the account", { exact: false }).first(),
  ).toBeVisible();
  await expect(await sentPolicy(page)).toBeUndefined();
});

test("Replace everywhere previews general and project matches and keeps encoded effort in the model ID", async ({
  page,
}) => {
  const text = labels.en;
  const old = {
    client: "antigravity",
    model: "fixture-neon",
    effort: "high",
    tier: 3,
  } as const;
  const initial = shortPolicy();
  const policy = {
    ...initial,
    kinds: {
      ...initial.kinds,
      standing: [old, ...initial.kinds.standing],
    },
    projects: {
      [teamProject.id]: { kinds: { review: [old] }, paused: true },
      [singleProject.id]: {
        kinds: { helper: [{ ...old, model: "fixture-other-neon" }] },
      },
    },
  } satisfies FixturePolicy;
  const editor = await open(page, "en", "valid", {
    policy,
    accounts: [antigravityAccount, pausedAccount],
    catalogModels: [
      {
        id: "gemini-4-neon-medium",
        efforts: [],
        output_micros_per_mtok: null,
      },
    ],
  });
  const action = "Replace a model everywhere";
  const button = editor.getByRole("button", { name: action });
  await expect(button).toBeEnabled();
  await button.click();
  const fields = editor.getByRole("region", { name: action });
  await choose(
    fields.getByRole("combobox", { name: text.client }),
    "Antigravity",
    page,
  );
  await choose(
    fields.getByRole("combobox", { name: "Model to replace" }),
    old.model,
    page,
  );
  const target = fields.getByRole("combobox", {
    name: text.model,
    exact: true,
  });
  const medium = fields.locator('[data-value="model:gemini-4-neon-medium"]');
  await target.click();
  await medium.click();
  const preview = fields
    .getByRole("status")
    .filter({ hasText: "Rules to change" });
  await expect(preview).toContainText("Rules to change (2)");
  await expect(preview).toContainText("General rules · 1");
  await expect(preview).toContainText(teamProject.name + " · 1");
  await expect(preview).not.toContainText(singleProject.name);
  await expect(await sentPolicy(page)).toBeUndefined();
  const apply = fields.getByRole("button", { name: "Apply to draft" });
  await expect(apply).toBeEnabled();
  await apply.click();

  const advanced = await openAdvanced(editor, text);
  const document = advanced.getByRole("textbox", { name: text.document });
  const replacement = { ...old, model: "gemini-4-neon-medium", effort: null };
  expect(JSON.parse(await document.inputValue())).toEqual({
    ...policy,
    kinds: {
      ...policy.kinds,
      standing: [replacement, ...policy.kinds.standing.slice(1)],
    },
    projects: {
      ...policy.projects,
      [teamProject.id]: { kinds: { review: [replacement] }, paused: true },
    },
  });
  await expect(await sentPolicy(page)).toBeUndefined();

  await advanced.locator("summary").click();
  await editor.getByRole("button", { name: "Undo changes" }).click();
  await expect(editor.getByRole("button", { name: text.save })).toBeDisabled();
  await openAdvanced(editor, text);
  expect(JSON.parse(await document.inputValue())).toEqual(policy);

  // A conflict confined to a project must block the entire replacement.
  const collision = {
    ...policy,
    projects: {
      ...policy.projects,
      [teamProject.id]: {
        kinds: { review: [old, replacement] },
        paused: true,
      },
    },
  };
  await document.fill(JSON.stringify(collision));
  await advanced.locator("summary").click();
  await button.click();
  await choose(
    fields.getByRole("combobox", { name: text.client }),
    "Antigravity",
    page,
  );
  await choose(
    fields.getByRole("combobox", { name: "Model to replace" }),
    old.model,
    page,
  );
  await target.click();
  await medium.click();
  await expect(apply).toBeDisabled();
  await expect(preview).toHaveCount(0);
  await openAdvanced(editor, text);
  expect(JSON.parse(await document.inputValue())).toEqual(collision);
});

for (const client of ["qwen_code", "open_code2"] as const) {
  test("bulk rules accept a comparison for " + client, async ({ page }) => {
    const text = labels.en;
    const old = {
      client,
      model: "fixture/previous",
      effort: null,
      tier: 3,
    };
    const policy = {
      ...shortPolicy(),
      projects: { [teamProject.id]: { kinds: { review: [old] } } },
    } satisfies FixturePolicy;
    const account = {
      ...primaryAccount,
      client,
      label: "Fixture program",
      sign_in: { ...primaryAccount.sign_in, method: null },
      limits: null,
    } satisfies typeof primaryAccount;
    const modelId = "fixture/next";
    const listed = client === "qwen_code";
    const editor = await open(page, "en", "valid", {
      policy,
      accounts: [account, pausedAccount],
      catalogMode: listed ? undefined : "unavailable",
      catalogModels: [
        { id: modelId, output_micros_per_mtok: null, efforts: [] },
      ],
    });
    const action = "Replace a model everywhere";
    await editor.getByRole("button", { name: action }).click();
    const fields = editor.getByRole("region", { name: action });
    await choose(
      fields.getByRole("combobox", { name: text.client }),
      listed ? "Qwen Code" : "OpenCode 2",
      page,
    );
    await choose(
      fields.getByRole("combobox", { name: "Model to replace" }),
      old.model,
      page,
    );
    if (listed) {
      await choose(
        fields.getByRole("combobox", { name: text.model, exact: true }),
        modelId,
        page,
      );
    } else {
      await fields.getByRole("textbox", { name: "Model ID" }).fill(modelId);
    }
    const apply = fields.getByRole("button", { name: "Apply to draft" });
    await expect(apply).toBeDisabled();
    await choose(
      fields.getByRole("combobox", { name: text.strengthComparison }),
      text.weaker,
      page,
    );
    await expect(fields.getByText(teamProject.name + " · 1")).toBeVisible();
    await expect(apply).toBeEnabled();
    await apply.click();
    const advanced = await openAdvanced(editor, text);
    const draft: FixturePolicy = JSON.parse(
      await advanced.getByRole("textbox", { name: text.document }).inputValue(),
    );
    expect(draft.kinds).toEqual(policy.kinds);
    expect(draft.projects?.[teamProject.id]?.kinds?.review).toEqual([
      { ...old, model: modelId, tier: 2 },
    ]);

    if (listed) {
      await advanced.locator("summary").click();
      const oneProgram = "Use one program for everything";
      await editor.getByRole("button", { name: oneProgram }).click();
      const general = editor.getByRole("region", { name: oneProgram });
      await expect(
        general.getByText(
          "Rules set for individual projects stay as they are.",
        ),
      ).toBeVisible();
      await choose(
        general.getByRole("combobox", { name: text.client }),
        "Qwen Code",
        page,
      );
      await choose(
        general.getByRole("combobox", { name: text.model, exact: true }),
        modelId,
        page,
      );
      await choose(
        general.getByRole("combobox", { name: text.strengthComparison }),
        text.weaker,
        page,
      );
      await general.getByRole("button", { name: "Apply to draft" }).click();
      await openAdvanced(editor, text);
      const oneProgramDraft: FixturePolicy = JSON.parse(
        await advanced
          .getByRole("textbox", { name: text.document })
          .inputValue(),
      );
      expect(Object.values(oneProgramDraft.kinds)).toEqual(
        Object.keys(policy.kinds).map(() => [
          { client, model: modelId, effort: null, tier: 2 },
        ]),
      );
      expect(oneProgramDraft.projects).toEqual(draft.projects);
    }
  });
}

test("an Opus snapshot of the saved version is not a rule upgrade", async ({
  page,
}) => {
  const policy = shortPolicy();
  policy.kinds.standing = [
    {
      client: "claude_code",
      model: "claude-opus-5-6",
      tier: 4,
      effort: "high",
    },
  ];
  const editor = await open(page, "en", "valid", {
    policy,
    catalogModels: ["claude-opus-5-6-20260101", "claude-opus-5-6"].map(
      (id) => ({
        id,
        efforts: ["high"],
        output_micros_per_mtok: null,
      }),
    ),
  });
  const row = editor
    .locator('[data-pick-kind="standing"]')
    .getByRole("group", { name: "Rule 1", exact: true });
  const model = row.getByRole("combobox", { name: "Model", exact: true });
  await model.click();
  const versions = row.getByRole("option", {
    name: "Claude Opus 5.6",
    exact: true,
  });
  await expect(versions).toHaveCount(2);
  await expect(versions.first()).toHaveAttribute(
    "data-value",
    "model:claude-opus-5-6",
  );
  await model.press("Escape");
  await expect(
    row.getByRole("button", { name: "Update this rule to Claude Opus 5.6" }),
  ).toHaveCount(0);
});

test(
  "captures the Russian replacement preview with one project at 390",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const text = labels.ru;
    const policy = {
      ...defaultPolicy,
      projects: {
        [teamProject.id]: {
          kinds: {
            review: [
              {
                client: "antigravity",
                model: "gemini-4-hydrogen-medium",
                tier: 1,
                effort: null,
              },
            ],
          },
        },
      },
    } satisfies FixturePolicy;

    await page.setViewportSize({ width: 390, height: 844 });
    const editor = await open(page, "ru", "valid", {
      policy,
      accounts: [antigravityAccount, pausedAccount],
      catalogModels: [
        {
          id: "gemini-4-neon-medium",
          efforts: [],
          output_micros_per_mtok: null,
        },
      ],
    });
    const action = "Заменить модель везде";
    await editor.getByRole("button", { name: action, exact: true }).click();
    const fields = editor.getByRole("region", { name: action, exact: true });
    await choose(
      fields.getByRole("combobox", { name: text.client, exact: true }),
      "Antigravity",
      page,
    );
    await choose(
      fields.getByRole("combobox", { name: "Какую модель заменить" }),
      "Gemini 4 Hydrogen (Medium)",
      page,
    );
    await choose(
      fields.getByRole("combobox", { name: text.model, exact: true }),
      "Gemini 4 Neon",
      page,
    );

    const total = "Правила, которые изменятся (2)";
    const preview = fields.getByRole("status").filter({ hasText: total });
    await expect(preview.getByText(total, { exact: true })).toBeVisible();
    await expect(preview.getByRole("listitem")).toHaveText([
      "Общие правила · 1",
      teamProject.name + " · 1",
    ]);
    await expect(
      fields.getByRole("button", {
        name: "Применить к черновику",
        exact: true,
      }),
    ).toBeEnabled();
    expect(await sentPolicy(page)).toBeUndefined();
    await capture(page, info, "ade-1141-r1-ru-390-replace-everywhere");
  },
);

test(
  "captures the Russian overview with one saved list open at 1200",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const text = labels.ru;
    const policy = structuredClone(defaultPolicy);
    policy.kinds.client = [
      {
        client: "claude_code",
        model: "claude-opus-4-6",
        tier: 4,
        effort: "high",
      },
    ];

    await page.setViewportSize({ width: 1200, height: 900 });
    const editor = await open(
      page,
      "ru",
      "valid",
      {
        policy,
        releaseKinds: defaultPolicy.kinds,
        accounts: [weeklyOnly, pausedAccount],
        catalogMode: "versioned",
      },
      true,
    );
    const overview = editor.locator(".pick-rules-overview");
    await expect(overview.locator("details[open]")).toHaveCount(0);
    const group = overview.locator("details").filter({
      has: page.getByText("Команда и общение", { exact: true }),
    });
    await group.locator(":scope > summary").click();
    await expect(group).toHaveJSProperty("open", true);
    await expect(overview.locator("details[open]")).toHaveCount(1);
    const own = group.locator("section").filter({
      has: page.getByRole("heading", {
        name: "Диалоги с клиентами",
        exact: true,
      }),
    });
    const marker = own.getByText(text.ownList, { exact: true });
    const model = own.getByText("Claude Opus 4.6", { exact: true });
    await expect(marker).toBeVisible();
    await expect(model).toBeVisible();
    expect(await sentPolicy(page)).toBeUndefined();
    await capture(
      page,
      info,
      "ade-1141-r1-ru-1200-overview-own-list",
      overview,
    );
    await expect(marker).toBeInViewport();
    await expect(model).toBeInViewport();
  },
);
