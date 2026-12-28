// ADE-485: the account a role starts on in a project with a plan (accounts.md 3.4). The menu and the
// replace form name it before the press, the press sends what they named, and a refusal about it
// offers the plan or another account. The fake core keeps every request that changes something.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Args, ClientFrame, Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AdapterRole,
  Common_Project,
  Common_Terminal,
  Terminals_PastSession,
} from "../src/ipc/wire.generated";
import {
  accounts,
  leadRole,
  roles,
  teamProject,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  holdAnswers,
  pressThroughAnswer,
  publishEvent,
  receivedTimes,
  refuseFromLoad,
  refuseNoMore,
  releaseAnswers,
  releaseNextAnswer,
  sentTimes,
} from "./support/late-answer";
import { overMidnight, today } from "./support/next-try";

// No case leans on another, so each free worker takes the next one: in one process this file was
// the longest of its part.
test.describe.configure({ mode: "parallel" });

type Language = "ru" | "en";
type Preview = Result<"account.plan.preview">;
type Relaunch = Args<"agent.relaunch">;
type Refusal = { code: string; details: Record<string, unknown> };
/** What a start would take, by the session it asks for. */
type Previews = { new: Preview; resume: Preview };

const catalogs = { en, ru };
const until = new Date(Date.now() + 3 * 3_600_000).toISOString();

function account(label: string, index: number): Common_Account {
  return {
    ...accounts[0]!,
    id: `01a254bc-f780-7004-8004-5eed0000048${index}`,
    label,
    client: "codex",
  };
}
function codex(label: string, index: number): Common_Account {
  const base = account(label, index);
  return { ...base, sign_in: { ...base.sign_in, method: "chatgpt" } };
}
const own = codex("Codex 1", 1);
const planned = codex("Codex 2", 2);
const chosen = codex("Codex 3", 3);
const qwen: Common_Account = {
  ...account("Qwen 1", 5),
  client: "qwen_code",
};

function preview(
  next: Common_Account | null,
  transition: "start" | "resume",
  choice?: { applies: boolean; reason?: string },
): Preview {
  return {
    outcome: null,
    active: null,
    limits: [],
    skipped: [],
    next: next && {
      account_id: next.id,
      client: next.client,
      model: "gpt-5.6",
      transition,
    },
    reason: next ? null : "vendor_limit_reached",
    retry_at: null,
    auto_move: true,
    choice: choice
      ? {
          account_id: chosen.id,
          client: chosen.client,
          applies: choice.applies,
          reason: choice.reason ?? null,
          retry_at: null,
        }
      : null,
  };
}

const byPlan: Previews = {
  new: preview(planned, "start"),
  resume: preview(own, "resume"),
};
const byChoice: Previews = {
  new: preview(planned, "start", { applies: true }),
  resume: preview(own, "resume", { applies: true }),
};
const choiceStays: Previews = {
  new: preview(planned, "start", { applies: true }),
  resume: preview(own, "resume", { applies: false }),
};
const noRoom: Previews = {
  new: preview(null, "start", { applies: true }),
  resume: preview(null, "resume", { applies: true }),
};

/** The chosen account cannot start, for the reason with the most words. */
const full = { applies: true, reason: "vendor_limit_unknown" };
const choiceFull: Previews = {
  new: preview(planned, "start", full),
  resume: preview(own, "resume", full),
};

type Setup = FixtureBuild & {
  language: Language;
  project: Common_Project;
  accounts: Common_Account[];
  roles: Common_AdapterRole[];
  terminal: Common_Terminal;
  previews: Previews;
  /** The preview of a new session for these roles, instead of `previews`. */
  byRole?: Record<string, Preview>;
  /** The preview of a start that names this model and this effort, instead of `previews`. */
  named?: { model: string; effort: string; preview: Preview };
  /** The preview of a start on a client that the person picked, instead of `previews`. */
  byClient?: Partial<Record<Common_AccountClient, Preview>>;
  /** The past sessions of a client. Without them the core finds none. */
  past?: Partial<Record<Common_AccountClient, Terminals_PastSession[]>>;
  /** Answer the first starts and relaunches, one each; the later ones wait for good. */
  refusals?: Refusal[];
  /** The previews after the first refusal, when it changes them. */
  after?: Previews;
  /** `hold`: the previews wait for `ADE_NAME_ACCOUNTS`; `refuse`: there are none. */
  naming?: "hold" | "refuse";
  /** Of two reads of the plan sent together the second fails. */
  secondPlanRead?: "refuse";
  /** Fail only the terminal header’s plan status read, leaving launch previews usable. */
  planStatusError?: true;
  /** The core names an account for a client asked about by itself. */
  resolves?: true;
  noAccountsFeature?: true;
  resolveAntigravity?: Result<"account.resolve">;
  /**
   * Why the core names no account: by the client for its launch order, by the id for an account that
   * is asked for. Without it the client's first account is the answer to both.
   */
  unusable?: Record<string, Refusal>;
  /** The project has no plan. */
  unplanned?: true;
  /** The accounts that the project's plan names. */
  planOf?: Common_Account[];
  /** The plan moves nobody at a limit. */
  planStays?: true;
  /** The core offers role control. Without it the page reads nothing of a role's control. */
  control?: true;
  /** The model lists, by account id. Without them the core cannot give any. */
  models?: Record<string, Result<"account.model_options">>;
  automaticPlan?: Preview;
  usageLimits?: Result<"usage.limits">;
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const at = new Date().toISOString();
  const usagePeriod = {
    as_of: at,
    from: new Date(Date.parse(at) - 7 * 24 * 3_600_000).toISOString(),
    to: at,
    coverage: { model_filter_ignored: false, clients: [] },
    rates: [],
  };
  const epoch = "01a254bc-f780-7008-8006-5eed00000485";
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
    ...(setup.control ? { control: { available: true } } : {}),
  };
  let previews = setup.previews;
  let naming = setup.naming;
  let planRead = false;
  let planRefused = false;
  const refusals = [...(setup.refusals ?? [])];
  /** Every request that changes a role or anything else, in order. */
  const changes: { op: string; args: unknown }[] = [];
  const chargeReads: unknown[] = [];
  const previewed: unknown[] = [];
  const held: (() => void)[] = [];
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let events = 1;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();

  let down = false;

  function send(frame: object, type = 0) {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message[0] = type;
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  }

  function answer(frame: Extract<ClientFrame, { t: "req" }>) {
    const { id, op, args } = frame;
    // Account updates and a role's saved settings can go without an operation id.
    if (
      frame.op_id ||
      op === "account.update" ||
      /^role\.(set|recovery\.set)/.test(op)
    )
      changes.push({ op, args });
    if (op === "account.read_limits") chargeReads.push(args);
    if (op === "account.plan.preview") previewed.push(args);
    const result = (value: object) =>
      send({ t: "res", id, ev: 1, ok: true, result: value });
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
      case "usage.limits":
        return result(
          setup.usageLimits ?? {
            as_of: at,
            fresh_ms: 600_000,
            next_change_at: null,
            accounts: [],
          },
        );
      case "usage.spend": {
        const { by, period } = args as Args<"usage.spend">;
        return result({
          ...usagePeriod,
          by,
          period,
          total: {
            tokens: {
              input_tokens: 0,
              cache_write_tokens: 0,
              cache_read_tokens: 0,
              output_tokens: 0,
              reasoning_tokens: 0,
            },
            counted_tokens: 0,
            sessions: 0,
            equivalent: {
              state: "none",
              amount_micros: 0,
              currency: "USD",
              unpriced_tokens: 0,
              lower_bound: false,
            },
          },
          rows: [],
          unallocated: [],
        } satisfies Result<"usage.spend">);
      }
      case "usage.models": {
        const { period } = args as Args<"usage.models">;
        return result({
          ...usagePeriod,
          period,
          models: [],
          outcomes: { state: "unavailable", reason: "no_task_journal" },
        } satisfies Result<"usage.models">);
      }
      case "terminal.list": {
        const { past_sessions } = args as Args<"terminal.list">;
        const sessions = past_sessions && setup.past?.[past_sessions.client];
        return result({
          terminals: [setup.terminal],
          ...(sessions
            ? { past_sessions: { plan_account_id: null, sessions } }
            : {}),
        });
      }
      case "role.list":
        return result({ roles: setup.roles });
      case "control.approval.list":
        return result(setup.control ? { approvals: [] } : {});
      case "control.session.list":
        return result(setup.control ? { sessions: [] } : {});
      case "account.detect":
        return result({ clients: [], candidates: [] });
      case "account.plan.get":
        if (planRefused || (planRead && setup.secondPlanRead))
          return send({
            t: "res",
            id,
            ev: 1,
            ok: false,
            error: {
              code: "internal",
              message: "refused",
              retryable: true,
              admitted: false,
              details: {},
            },
          });
        planRead = true;
        setTimeout(() => (planRead = false));
        return result({
          revision: 1,
          mode: setup.unplanned ? "legacy" : "managed",
          plan: {
            auto_move: !setup.planStays,
            allowed: (setup.planOf ?? []).map((each) => ({
              account_id: each.id,
              client: each.client,
              spend_cap: null,
              limit_share_percent: null,
              five_hour_share_percent: null,
            })),
            overflow: [],
          },
          roles: [],
          limits: [],
        });
      case "account.plan.preview": {
        const { session, target } = args as {
          session?: "new" | "resume";
          target?: string;
        };
        if (target === "automatic_accounts" && setup.automaticPlan)
          return result(setup.automaticPlan);
        const name = () => result(previews[session ?? "new"]);
        const { role_id } = args as { role_id?: string };
        if (setup.planStatusError && role_id && !session && !target)
          return send({
            t: "res",
            id,
            ev: 1,
            ok: false,
            error: {
              code: "internal",
              message: "the read failed",
              retryable: false,
              admitted: false,
              details: {},
            },
          });
        const ofRole = setup.byRole?.[role_id ?? ""];
        if (ofRole) return result(ofRole);
        const { client } = args as { client?: Common_AccountClient };
        const ofClient = client && setup.byClient?.[client];
        if (ofClient) return result(ofClient);
        const { model, effort } = args as { model?: string; effort?: string };
        const { named } = setup;
        if (named && named.model === model && named.effort === effort)
          return result(named.preview);
        if (naming === "refuse")
          return send({
            t: "res",
            id,
            ev: 1,
            ok: false,
            error: {
              code: "invalid_argument",
              message: "unknown field",
              retryable: false,
              admitted: false,
              details: {},
            },
          });
        if (naming === "hold") {
          held.push(name);
          return;
        }
        return name();
      }
      case "account.resolve": {
        const { client, account_id } = args as Args<"account.resolve">;
        if (client === "antigravity" && !account_id && setup.resolveAntigravity)
          return result(setup.resolveAntigravity);
        const refusal = setup.unusable?.[account_id ?? client];
        if (refusal)
          return send({
            t: "res",
            id,
            ev: 1,
            ok: false,
            error: {
              ...refusal,
              message: "refused",
              retryable: false,
              admitted: false,
            },
          });
        const account = setup.accounts.find((item) =>
          setup.unusable && account_id
            ? item.id === account_id
            : item.client === client,
        );
        return result(
          setup.resolves && account
            ? {
                account,
                binding: {
                  client,
                  account_id: account.id,
                  resolved_by: "default",
                },
              }
            : {},
        );
      }
      // An open form refreshes a stale list by itself and gets the same list here.
      case "account.model_options_refresh":
      case "account.model_options": {
        // Only the list of the account asked for, and only as its own client.
        const { account_id, client } = args as Args<"account.model_options">;
        const asked = setup.accounts.find((item) => item.id === account_id);
        return result(
          (asked?.client === client && setup.models?.[asked.id]) || {
            default_model: null,
            models: [],
            efforts: [],
          },
        );
      }
      case "search.query": {
        // The palette finds a role that has not started yet through the core.
        const { text } = args as Args<"search.query">;
        const found: Result<"search.query"> = {
          hits: setup.roles
            .filter((role) => role.title === text)
            .map((role) => ({
              kind: "role",
              project_id: role.project_id,
              id: role.id,
              title: role.title,
              detail: role.key,
              state: role.state,
              task_id: null,
              task_key: null,
              role_id: role.id,
              matched: "title",
              at,
            })),
          skipped: [],
          truncated: [],
        };
        return result(found);
      }
      case "agent.handover_pack":
        return result({
          estimate: true,
          resume: {
            available: true,
            via: "relaunch",
            reasons: [],
            checked: [],
            deferred: [],
          },
          note: {
            possible_after_wait: false,
            eligible_now: false,
            reason: "no_note_transport",
            reason_now: "no_note_transport",
          },
          confirm_default: false,
          parts: [],
        });
      case "role.set_profile": {
        const { role_id, client_chosen } = args as Args<"role.set_profile">;
        const role = setup.roles.find((item) => item.id === role_id);
        if (client_chosen === undefined || !role?.control) return result({});
        const { chosen_client = role.client, ...control } = role.control;
        role.control = client_chosen ? { ...control, chosen_client } : control;
        result({ role });
        // The roles' own events come only with role control.
        if (!setup.control) return;
        send({
          t: "evt",
          sub: 1,
          ev: ++events,
          name: "role.updated",
          data: { role },
        });
        return;
      }
      case "agent.start":
      case "agent.relaunch": {
        const refusal = refusals.shift();
        if (!refusal) return;
        send({
          t: "res",
          id,
          ev: 1,
          ok: false,
          error: {
            ...refusal,
            message: "refused",
            retryable: true,
            admitted: false,
          },
        });
        previews = setup.after ?? previews;
        return;
      }
      default:
        return result({});
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_CHANGES: () => changes,
    ADE_CHARGE_READS: () => chargeReads,
    ADE_PREVIEWED: () => previewed,
    ADE_REFUSE_PLAN: (refused: boolean) => {
      planRefused = refused;
    },
    /** The connection ends, and the core stays out of reach until `up`. */
    ADE_LINE: (up: boolean) => {
      down = !up;
      if (down) send({ reason: "closed" }, 0xff);
    },
    ADE_NAME_ACCOUNTS: (next: Setup["naming"]) => {
      naming = next;
      if (!next) for (const name of held.splice(0)) name();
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
            return setup.desktop;
          case "core_open":
            if (down) throw new Error("the core is not reachable");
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
                  ...(setup.noAccountsFeature ? [] : ["accounts"]),
                  "account_plan",
                  "agents",
                  ...(setup.usageLimits ? ["usage"] : []),
                  ...(setup.control ? ["control"] : []),
                  ...(setup.models ? ["account_model_catalog"] : []),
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
  language: Language,
  width: number,
  scene: Pick<Setup, "previews" | "refusals" | "after" | "naming"> &
    Pick<Setup, "byRole" | "named" | "models" | "secondPlanRead" | "resolves"> &
    Pick<Setup, "byClient" | "past" | "unplanned" | "control" | "planOf"> &
    Pick<Setup, "resolveAntigravity"> &
    Pick<Setup, "planStays" | "unusable"> &
    Partial<
      Pick<
        Setup,
        | "project"
        | "accounts"
        | "roles"
        | "terminal"
        | "automaticPlan"
        | "noAccountsFeature"
        | "usageLimits"
        | "planStatusError"
      >
    >,
  /** A tab of the project, or the common «Агенты». */
  tab: "terminals" | "agents" | "overview" | "common list" = "terminals",
  running = true,
) {
  const source = terminals[0]!;
  const agent = source.agent!;
  await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
  await addCoreBridge<Setup>(page, bridge, {
    language,
    project: teamProject,
    accounts: [own, planned, chosen],
    roles: roles.filter((role) => role.id === agent.role_id),
    terminal: {
      ...source,
      state: running ? "running" : "exited",
      generation: 2,
      title: "Worker 1",
      accounts: [
        { client: "codex", account_id: own.id, resolved_by: "explicit" },
      ],
      agent: {
        ...agent,
        client: "codex",
        model: "gpt-5.6",
        state: "waiting_input",
        notes: [],
        session: {
          ...agent.session,
          client: "codex",
          id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb485",
          verification: "verified",
          resumable: true,
        },
      },
    },
    ...scene,
  });
  await page.goto(
    tab === "common list"
      ? "/?section=agents"
      : `/?project=${teamProject.id}&tab=${tab}${tab === "terminals" ? `&terminal=${workerTerminal}` : ""}`,
  );
  const words = catalogs[language];
  const role = words.terminal.role;
  const changes = () =>
    page.evaluate(() =>
      (window as unknown as { ADE_CHANGES: () => unknown[] }).ADE_CHANGES(),
    ) as Promise<{ op: string; args: unknown }[]>;
  return {
    words: words.core.launchAccount,
    role,
    handover: words.handover,
    menu: page.getByRole("group", { name: role.more, exact: true }),
    openMenu: () =>
      page.getByRole("button", { name: role.more, exact: true }).click(),
    /** A menu item and the question a running agent asks after it. */
    async press(label: string) {
      await page
        .getByRole("group", { name: role.more, exact: true })
        .getByRole("button", { name: label })
        .click();
      await page
        .getByRole("button", { name: role.confirmYes(label), exact: true })
        .click();
    },
    changes,
    /** The operations asked for so far, whatever they change. */
    changed: async () => (await changes()).map(({ op }) => op),
    relaunches: async () =>
      (await changes())
        .filter(({ op }) => op === "agent.relaunch")
        .map(({ args }) => args as Relaunch),
    /** How the core answers about accounts from now on; without a mode it names them. */
    nameAccounts: (next?: Setup["naming"]) =>
      page.evaluate(
        (mode) =>
          (
            window as unknown as {
              ADE_NAME_ACCOUNTS: (mode: string | undefined) => void;
            }
          ).ADE_NAME_ACCOUNTS(mode),
        next,
      ),
    /** Whether the core refuses to read the plan from now on. */
    refusePlan: (refused: boolean) =>
      page.evaluate(
        (refused) =>
          (
            window as unknown as { ADE_REFUSE_PLAN: (refused: boolean) => void }
          ).ADE_REFUSE_PLAN(refused),
        refused,
      ),
    /** The replace form with the model changed and nothing else. */
    async replaceModel(model: string) {
      await page
        .getByRole("group", { name: role.more, exact: true })
        .getByRole("button", { name: words.handover.menu, exact: true })
        .click();
      await page
        .getByRole("combobox", { name: words.modelPicker.model, exact: true })
        .click();
      await page.getByRole("option", { name: words.modelPicker.other }).click();
      await page
        .getByRole("textbox", { name: words.modelPicker.custom, exact: true })
        .fill(model);
    },
    async submitReplacement() {
      await page
        .getByRole("button", { name: words.handover.submit, exact: true })
        .click();
      await page
        .getByRole("button", {
          name: role.confirmYes(words.handover.submit),
          exact: true,
        })
        .click();
    },
  };
}

const frame = (
  info: TestInfo,
  name: string,
  language: Language,
  width: number,
) => info.outputPath(`ade-485-${name}-${language}-${width}.png`);

/** The refusal is as high as its own lines and buttons, whatever room the page has. */
async function expectOwnHeight(refusal: Locator) {
  const [shown, own] = await refusal.evaluate((element: HTMLElement) => {
    const shown = element.offsetHeight;
    element.style.flex = "none";
    const own = element.offsetHeight;
    element.style.flex = "";
    return [shown, own];
  });
  expect(shown).toBe(own);
}

const texts = ru.core.launchAccount;

test(
  "both session menu actions name the cost of their own preview account",
  {
    tag: "@webkit",
    annotation: {
      type: "why-widths",
      description:
        "both actions must remain reachable on a phone and in the minimum desktop window",
    },
  },
  async ({ context }, info) => {
    const included = {
      ...own,
      overage: "none" as const,
      sign_in: { ...own.sign_in, method: "chatgpt" },
    };
    for (const [width, height, appliesToResume] of [
      [390, 844, false],
      [800, 600, true],
    ] as const) {
      // The same session can keep the paid choice when it already runs on it.
      const paid = {
        ...(appliesToResume ? own : chosen),
        label: "Codex, оплаченный аккаунт команды международных переводов",
        kind: "api_key" as const,
        sign_in: { ...own.sign_in, method: "apiKey" },
      };
      const next = { ...included, id: planned.id, label: planned.label };
      const withChoice = (candidate: Preview, applies: boolean): Preview => ({
        ...candidate,
        choice: {
          account_id: paid.id,
          client: paid.client,
          applies,
          reason: null,
          retry_at: null,
        },
      });
      const page = await context.newPage();
      try {
        const view = await open(page, "ru", width, {
          accounts: appliesToResume ? [next, paid] : [included, next, paid],
          naming: "hold",
          previews: {
            new: withChoice(preview(next, "start"), true),
            resume: withChoice(
              preview(appliesToResume ? next : included, "resume"),
              appliesToResume,
            ),
          },
        });
        await page.setViewportSize({ width, height });
        await page
          .locator(".role-tab-header")
          .getByRole("button", {
            name: ru.terminal.dialogue.dialogueView,
            exact: true,
          })
          .click();
        await expect(page.locator(".role-view-terminal")).toBeHidden();
        await view.openMenu();
        const cost = view.menu.getByText(texts.paidStart, { exact: true });
        await expect(
          view.menu.getByText(ru.accounts.plan.checking),
        ).toHaveCount(2);
        await expect(cost).toHaveCount(0);
        await view.nameAccounts();
        for (const [session, name, account] of [
          ["New session", view.role.newSession, paid],
          [
            "Restart session",
            view.role.restartSession,
            appliesToResume ? paid : included,
          ],
        ] as const) {
          const button = view.menu.getByRole("button", { name, exact: true });
          const action = view.menu.locator(".role-tab-action").filter({
            has: page.getByRole("button", { name, exact: true }),
          });
          await expect(button).toBeEnabled();
          await expect(button).toHaveAccessibleDescription(
            new RegExp(account.label),
          );
          await expect(
            action.getByText(texts.paidStart, { exact: true }),
            `${session} names the cost of its own preview account`,
          ).toHaveCount(account === paid ? 1 : 0);
          if (account === paid)
            await expect(button).toHaveAccessibleDescription(
              new RegExp(texts.paidStart),
            );
        }
        await expect(view.menu).toHaveCSS("overflow-y", "auto");
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await cost.first().scrollIntoViewIfNeeded();
        for (const name of [view.role.newSession, view.role.restartSession])
          await expect(
            view.menu.getByRole("button", { name, exact: true }),
          ).toBeInViewport({ ratio: 1 });
        await shot(page, {
          path: info.outputPath(`ade-906-ru-${width}-paid-start-menu.png`),
          animations: "disabled",
        });
      } finally {
        await page.close();
      }
    }
  },
);

const refusedChoice: Refusal = {
  code: "account_unusable",
  details: {
    reason: "vendor_limit_reached",
    chosen_by: "person",
    role_id: terminals[0]!.agent!.role_id,
    account_id: chosen.id,
    resets_at: until,
  },
};

test(
  "the session menu still names the chosen paid account's cost after a refusal",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const paid = {
      ...chosen,
      kind: "api_key" as const,
      sign_in: { ...chosen.sign_in, method: "apiKey" },
    };
    const included = (entry: Common_Account): Common_Account => ({
      ...entry,
      overage: "none",
      sign_in: { ...entry.sign_in, method: "chatgpt" },
    });
    const view = await open(page, "ru", 1440, {
      accounts: [included(own), included(planned), paid],
      previews: choiceStays,
      refusals: [
        {
          ...refusedChoice,
          details: { ...refusedChoice.details, reason: "signed_out" },
        },
      ],
    });
    await view.openMenu();
    await view.press(view.role.newSession);
    await expect(page.getByRole("alert")).toContainText(
      texts.refusedRunning(paid.label, texts.reasons.signedOut, false),
    );
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "new", expect_account_id: paid.id }]);
    // The preview is usable again, while the refusal of the previous press is still shown.
    await view.openMenu();
    const start = view.menu.getByRole("button", {
      name: view.role.newSession,
      exact: true,
    });
    await expect(start).toBeEnabled();
    await expect(
      view.menu.getByText(texts.newChosen(paid.label)),
    ).toBeVisible();
    await expect(
      view.menu.getByText(texts.paidStart, { exact: true }),
      "an enabled action still describes the cost after a previous refusal",
    ).toBeVisible();
    await expect(start).toHaveAccessibleDescription(
      new RegExp(texts.paidStart),
    );
  },
);

function accountChanged(from: Common_Account, to: Common_Account): Refusal {
  return {
    code: "conflict",
    details: {
      reason: "account_changed",
      expected_account_id: from.id,
      account_id: to.id,
    },
  };
}

const sizes: [Language, number][] = [
  ["ru", 390],
  ["ru", 1024],
  ["ru", 1200],
  ["ru", 1440],
  ["en", 390],
  ["en", 1440],
];

for (const [language, width] of sizes) {
  test(`The menu names the account before the press, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, { previews: byChoice });
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.sameChosen(chosen.label)),
    ).toBeVisible();
    await expect(
      view.menu.getByText(view.words.newChosen(chosen.label)),
    ).toBeVisible();
    await shot(page, { path: frame(info, "same-chosen", language, width) });
  });

  test(`The menu says a session cannot go to the chosen account, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, { previews: choiceStays });
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.sameNotCarried(own.label, chosen.label)),
    ).toBeVisible();
    await shot(page, { path: frame(info, "not-carried", language, width) });
  });

  test(`A refused choice offers the plan and another account, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, {
      previews: byChoice,
      refusals: [refusedChoice],
    });
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.newChosen(chosen.label)),
    ).toBeVisible();
    await view.press(view.role.newSession);
    const refusal = page.locator(".launch-refusal");
    await expect(refusal).toContainText(
      view.words.refusedRunning(
        chosen.label,
        view.words.reasons.limitUntil(until),
      ),
    );
    const byPlanButton = refusal.getByRole("button", {
      name: view.words.startByPlan(planned.label),
    });
    await expect(byPlanButton).toBeVisible();
    await expect(
      refusal.getByRole("button", { name: view.words.chooseAnother }),
    ).toBeVisible();
    await refusal.scrollIntoViewIfNeeded();
    await expectOwnHeight(refusal);
    await shot(page, { path: frame(info, "refused", language, width) });
    // The refused press and nothing else, until the person chooses.
    expect(await view.changed()).toEqual(["agent.relaunch"]);
    await byPlanButton.click();
    await expect.poll(view.relaunches).toHaveLength(2);
    const [first, second] = await view.relaunches();
    expect(first).toMatchObject({
      session: "new",
      expect_account_id: chosen.id,
    });
    expect(first).not.toHaveProperty("account_id");
    expect(second).toMatchObject({
      session: "new",
      by_plan: true,
      expect_account_id: planned.id,
    });
  });

  test(`A refused choice says the plan has no room, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, {
      previews: noRoom,
      refusals: [refusedChoice],
    });
    await view.openMenu();
    await view.press(view.role.newSession);
    const refusal = page.locator(".launch-refusal");
    await expect(refusal.getByText(view.words.planNoRoom)).toBeVisible();
    await refusal.scrollIntoViewIfNeeded();
    await expectOwnHeight(refusal);
    await shot(page, { path: frame(info, "no-room", language, width) });
    expect(await view.changed()).toEqual(["agent.relaunch"]);
    await refusal
      .getByRole("button", { name: view.words.chooseAnother })
      .click();
    await expect(
      page.getByRole("combobox", {
        name: view.handover.account,
        exact: true,
      }),
    ).toBeFocused();
  });

  test(`An account that changed starts nothing and is shown, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, {
      previews: { ...byPlan, new: preview(own, "start") },
      refusals: [accountChanged(own, planned)],
      after: byPlan,
    });
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.newByPlan(own.label)),
    ).toBeVisible();
    await view.press(view.role.newSession);
    const notice = page.locator(".launch-refusal");
    await expect(notice).toContainText(
      view.words.changedRunning(own.label, planned.label),
    );
    await notice.scrollIntoViewIfNeeded();
    await expectOwnHeight(notice);
    await shot(page, { path: frame(info, "changed", language, width) });
    expect(await view.changed()).toEqual(["agent.relaunch"]);
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.newByPlan(planned.label)),
    ).toBeVisible();
    await view.press(view.role.newSession);
    await expect.poll(view.relaunches).toHaveLength(2);
    const asked = await view.relaunches();
    expect(asked.map((args) => args.expect_account_id)).toEqual([
      own.id,
      planned.id,
    ]);
  });
}

for (const session of ["new", "resume"] as const) {
  test(
    `A press on a chosen account without room leaves the agent running, ${session}`,
    { tag: "@nightly-webkit" },
    async ({ page }, info) => {
      const view = await open(page, "ru", 390, { previews: choiceFull });
      await view.openMenu();
      const reason = view.words.reasons.unread;
      const line = view.menu.getByText(
        view.words.chosenBlocked(chosen.label, reason),
      );
      await expect(line).toHaveCount(2);
      if (session === "new") {
        await line.last().scrollIntoViewIfNeeded();
        await shot(page, {
          path: frame(info, "no-room-before-press", "ru", 390),
        });
      }
      await view.menu
        .getByRole("button", {
          name:
            session === "new" ? view.role.newSession : view.role.restartSession,
        })
        .click();
      // At once: no question about the running agent, and nothing sent.
      const refusal = page.locator(".launch-refusal");
      await expect(refusal).toContainText(
        view.words.refusedRunning(chosen.label, reason),
      );
      await expect(page.locator(".core-confirm")).toHaveCount(0);
      await expect(
        refusal.getByRole("button", { name: view.words.chooseAnother }),
      ).toBeVisible();
      const target = session === "new" ? planned : own;
      const byPlanButton = refusal.getByRole("button", {
        name: view.words.startByPlan(target.label),
      });
      await expect(byPlanButton).toBeVisible();
      expect(await view.changed()).toEqual([]);
      await byPlanButton.click();
      await expect.poll(view.relaunches).toHaveLength(1);
      expect((await view.relaunches())[0]).toMatchObject({
        session,
        by_plan: true,
        expect_account_id: target.id,
      });
    },
  );
}

test("A start by the plan whose account changed offers the new one", async ({
  page,
}) => {
  const view = await open(page, "ru", 1440, {
    previews: byChoice,
    refusals: [refusedChoice, accountChanged(planned, own)],
  });
  await view.openMenu();
  await view.press(view.role.newSession);
  const refusal = page.locator(".launch-refusal");
  await refusal
    .getByRole("button", { name: view.words.startByPlan(planned.label) })
    .click();
  await expect(refusal).toContainText(
    view.words.changedRunning(planned.label, own.label),
  );
  await expect(
    refusal.getByRole("button", { name: view.words.chooseAnother }),
  ).toBeVisible();
  const again = refusal.getByRole("button", {
    name: view.words.startByPlan(own.label),
  });
  await expect(again).toBeEnabled();
  expect(await view.changed()).toEqual(["agent.relaunch", "agent.relaunch"]);
  await again.click();
  await expect.poll(view.relaunches).toHaveLength(3);
  const [, second, third] = await view.relaunches();
  expect(second).toMatchObject({
    by_plan: true,
    expect_account_id: planned.id,
  });
  expect(third).toMatchObject({
    session: "new",
    by_plan: true,
    expect_account_id: own.id,
  });
});

for (const [refused, refusal, words] of [
  [
    "whose chosen account is refused",
    refusedChoice,
    texts.refused(chosen.label, texts.reasons.limitUntil(until)),
  ],
  [
    "whose account changed",
    accountChanged(own, planned),
    texts.changed(own.label, planned.label),
  ],
] as const) {
  test(
    `A stopped agent ${refused} did not start`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const view = await open(
        page,
        "ru",
        1440,
        { previews: byPlan, refusals: [refusal] },
        "terminals",
        false,
      );
      await page
        .getByRole("button", { name: view.role.start, exact: true })
        .click();
      await expect(page.locator(".launch-refusal")).toContainText(words);
      expect(await view.changed()).toEqual(["agent.relaunch"]);
    },
  );
}

test(
  "A first start whose account changed did not start an agent",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(
      page,
      "ru",
      1440,
      { previews: byPlan, refusals: [accountChanged(planned, own)] },
      "agents",
    );
    const { roleForm, roster } = catalogs.ru.team;
    await page.getByRole("button", { name: roster.add, exact: true }).click();
    const form = page.getByRole("form", { name: roleForm.title });
    await form
      .getByRole("radio", { name: roleForm.areas.design, exact: true })
      .check();
    await form
      .getByRole("button", { name: roster.live.startShort, exact: true })
      .click();
    // Another role's agent works in this project, and the words are about this one.
    await expect(page.getByRole("alert")).toContainText(
      view.words.changed(planned.label, own.label),
    );
    expect(await view.changed()).toEqual(["agent.start"]);
  },
);

test("The menu starts nothing until the core names the account", async ({
  page,
}) => {
  const view = await open(page, "ru", 1440, {
    previews: byPlan,
    naming: "hold",
  });
  await view.openMenu();
  const item = view.menu.getByRole("button", { name: view.role.newSession });
  const same = view.menu.getByRole("button", {
    name: view.role.restartSession,
  });
  await expect(item).toBeDisabled();
  await expect(same).toBeDisabled();
  await expect(
    view.menu.getByText(catalogs.ru.accounts.plan.checking),
  ).toHaveCount(2);
  await view.nameAccounts();
  await expect(
    view.menu.getByText(view.words.newByPlan(planned.label)),
  ).toBeVisible();
  await expect(same).toBeEnabled();
  await view.press(view.role.newSession);
  await expect.poll(view.relaunches).toHaveLength(1);
  expect((await view.relaunches())[0]).toMatchObject({
    expect_account_id: planned.id,
  });
});

test("A lookup after a failed one is waited for", async ({ page }) => {
  const view = await open(page, "ru", 1440, {
    previews: byPlan,
    naming: "refuse",
  });
  const item = view.menu.getByRole("button", { name: view.role.newSession });
  await view.openMenu();
  await expect(item).toBeEnabled();
  await view.openMenu();
  await expect(view.menu).toBeHidden();

  // The menu asks again when it opens, and the answer is on its way.
  await view.nameAccounts("hold");
  await view.openMenu();
  await expect(item).toBeDisabled();
  expect(await view.changed()).toEqual([]);
  await view.nameAccounts();
  await expect(
    view.menu.getByText(view.words.newByPlan(planned.label)),
  ).toBeVisible();
  await view.press(view.role.newSession);
  await expect.poll(view.relaunches).toHaveLength(1);
  expect((await view.relaunches())[0]).toMatchObject({
    expect_account_id: planned.id,
  });
});

test("A core that cannot name the account still starts the agent", async ({
  page,
}) => {
  const view = await open(page, "ru", 1440, {
    previews: byPlan,
    naming: "refuse",
  });
  await view.openMenu();
  await view.press(view.role.newSession);
  await expect.poll(view.relaunches).toHaveLength(1);
  const [sent] = await view.relaunches();
  expect(sent).toMatchObject({ session: "new" });
  expect(sent).not.toHaveProperty("expect_account_id");
  expect(sent).not.toHaveProperty("account_id");
});

test(
  "The replace form sends an account only when the person picked one",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(page, "ru", 1440, {
      previews: byChoice,
      // The first press is refused, so the form's next one can be read as well.
      refusals: [refusedChoice],
    });
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const field = page.getByRole("combobox", {
      name: view.handover.account,
      exact: true,
    });
    await expect(field).toContainText(chosen.label);
    const submit = page.getByRole("button", {
      name: view.handover.submit,
      exact: true,
    });
    const confirm = page.getByRole("button", {
      name: view.role.confirmYes(view.handover.submit),
      exact: true,
    });
    await submit.click();
    await confirm.click();
    await expect.poll(view.relaunches).toHaveLength(1);
    const [untouched] = await view.relaunches();
    expect(untouched).toMatchObject({
      session: "resume",
      expect_account_id: chosen.id,
    });
    expect(untouched).not.toHaveProperty("account_id");

    // The first item takes the role back to the plan.
    await field.click();
    await page
      .getByRole("option", { name: view.words.byPlan(own.label) })
      .click();
    await submit.click();
    await confirm.click();
    await expect.poll(view.relaunches).toHaveLength(2);
    const back = (await view.relaunches())[1];
    expect(back).toMatchObject({ by_plan: true, expect_account_id: own.id });
    expect(back).not.toHaveProperty("account_id");
  },
);

test(
  "The replace form sends the account the person picked",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(page, "ru", 1440, { previews: byPlan });
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const field = page.getByRole("combobox", {
      name: view.handover.account,
      exact: true,
    });
    await expect(field).toContainText(view.words.byPlan(own.label));
    await field.click();
    await page.getByRole("option", { name: chosen.label }).click();
    await page
      .getByRole("button", { name: view.handover.submit, exact: true })
      .click();
    await page
      .getByRole("button", {
        name: view.role.confirmYes(view.handover.submit),
        exact: true,
      })
      .click();
    await expect.poll(view.relaunches).toHaveLength(1);
    const [sent] = await view.relaunches();
    expect(sent).toMatchObject({ account_id: chosen.id });
    expect(sent).not.toHaveProperty("by_plan");
    expect(sent).not.toHaveProperty("expect_account_id");
  },
);

test(
  "A replacement of the model alone starts a new session on the plan's account",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(page, "ru", 1440, { previews: byPlan });
    await view.openMenu();
    await view.replaceModel("gpt-6.2-sol");
    await page
      .getByRole("radio", { name: view.handover.fresh, exact: true })
      .click();
    // The agent works on another account than the one the plan gives now.
    await expect(
      page.getByRole("combobox", { name: view.handover.account, exact: true }),
    ).toContainText(view.words.byPlan(planned.label));
    await view.submitReplacement();
    await expect.poll(view.relaunches).toHaveLength(1);
    const [sent] = await view.relaunches();
    expect(sent).toMatchObject({
      session: "new",
      model: "gpt-6.2-sol",
      expect_account_id: planned.id,
      handover: { note: "request" },
    });
    expect(sent).not.toHaveProperty("account_id");
    expect(sent).not.toHaveProperty("by_plan");
  },
);

test(
  "The role form names the account of a first start and sends it",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(
      page,
      "ru",
      1440,
      { previews: byPlan, naming: "hold" },
      "agents",
    );
    const { roleForm, roster } = catalogs.ru.team;
    await page.getByRole("button", { name: roster.add, exact: true }).click();
    const form = page.getByRole("form", { name: roleForm.title });
    await form
      .getByRole("radio", { name: roleForm.areas.design, exact: true })
      .check();
    const start = form.getByRole("button", {
      name: roster.live.startShort,
      exact: true,
    });
    await expect(start).toBeDisabled();
    await view.nameAccounts();
    await expect(
      form.getByRole("combobox", {
        name: catalogs.ru.terminal.single.account,
        exact: true,
      }),
    ).toContainText(view.words.byPlan(planned.label));
    await start.click();
    await expect.poll(view.changed).toEqual(["agent.start"]);
    const [sent] = await view.changes();
    expect(sent!.args).toMatchObject({
      role: { title: "Design" },
      expect_account_id: planned.id,
    });
    expect(sent!.args).not.toHaveProperty("account_id");
    expect(sent!.args).not.toHaveProperty("by_plan");
  },
);

// ADE-567: the plan gives another account while the start is pressed. The press
// asks for the account the form showed, the core refuses, the next one agrees.
for (const width of [390, 1440]) {
  test(`A new role pressed as the core answers asks for the account it showed, ${width}`, async ({
    page,
  }, info) => {
    await addLateAnswers(page);
    const view = await open(
      page,
      "ru",
      width,
      { previews: byPlan, refusals: [accountChanged(planned, own)] },
      "agents",
    );
    const { roleForm, roster } = catalogs.ru.team;
    await page.getByRole("button", { name: roster.add, exact: true }).click();
    const form = page.getByRole("form", { name: roleForm.title });
    await form
      .getByRole("radio", { name: roleForm.areas.design, exact: true })
      .check();
    const field = form.getByRole("combobox", {
      name: catalogs.ru.terminal.single.account,
      exact: true,
    });
    await expect(field).toContainText(view.words.byPlan(planned.label));
    const start = form.getByRole("button", {
      name: roster.live.startShort,
      exact: true,
    });

    const op = "account.plan.preview";
    await holdAnswers(page, op);
    await answerWith(page, op, preview(own, "start"));
    await publishEvent(page, "account.updated", 2, { account: chosen });
    await answerIsLate(page);
    const moved = await pressThroughAnswer(page, start, async () => {
      await expect(field).toContainText(view.words.byPlan(own.label));
      await shot(page, {
        path: info.outputPath(`ade-567-changed-pressed-ru-${width}.png`),
      });
    });
    await expect(page.getByRole("alert")).toContainText(
      view.words.changed(planned.label, own.label),
    );
    await shot(page, {
      path: info.outputPath(`ade-567-changed-released-ru-${width}.png`),
    });
    expect(moved).toBeLessThan(1);

    await start.click();
    await expect.poll(view.changed).toEqual(["agent.start", "agent.start"]);
    const asked = (await view.changes()).map(({ args }) => args);
    expect(asked).toMatchObject([
      { expect_account_id: planned.id },
      { expect_account_id: own.id },
    ]);
  });
}

/** Past the frames in which the app and a palette's arrival settle the focus. */
const settled = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((done) => {
        let frames = 20;
        const next = () =>
          frames-- > 0 ? requestAnimationFrame(next) : done();
        next();
      }),
  );

// The core's answer about the account comes after the page: the button the way leads to waits for
// it with the focus, and a press before it starts nothing.
for (const way of ["common list", "palette"] as const)
  for (const width of [390, 1440])
    test(`A waiting role opened from the ${way} has the focus before its account is named, ${width}`, async ({
      page,
    }) => {
      const lead: Common_AdapterRole = {
        ...roles.find((role) => role.id === leadRole)!,
        client: "codex",
        model: "gpt-5.6",
      };
      const view = await open(
        page,
        "ru",
        width,
        { previews: byPlan, naming: "hold", roles: [lead] },
        "common list",
      );
      const listed = page.locator(
        `.global-roster a.agent-row[href*="role=${leadRole}"]`,
      );
      await expect(listed).toBeVisible();
      if (way === "common list") await listed.click();
      else {
        await page.keyboard.press("Control+K");
        const palette = page.getByRole("dialog", {
          name: catalogs.ru.shell.palette.title,
        });
        await palette.getByRole("combobox").fill(lead.title);
        await palette
          .getByRole("option", { name: lead.title, exact: true })
          .click();
      }
      await expect(page).toHaveURL(/[?&]tab=agents(?:&|$)/);
      const row = page.locator('.agent-row-waiting[data-role-key="lead"]');
      const start = row.getByRole("button", {
        name: catalogs.ru.team.roster.live.start(lead.title),
        exact: true,
      });
      await expect(start).toBeFocused();
      await settled(page);
      await expect(start).toBeFocused();
      // The palette's arrival never scrolls the page (arrival.ts).
      if (way === "common list")
        await expect(start).toBeInViewport({ ratio: 1 });
      await expect(row).toContainText(catalogs.ru.accounts.plan.checking);
      await expect(start).toBeDisabled();
      await page.keyboard.press("Enter");
      await start.dispatchEvent("click");
      expect(await view.changed()).toEqual([]);

      await view.nameAccounts();
      await expect(row).toContainText(view.words.newByPlan(planned.label));
      await expect(start).toBeEnabled();
      await expect(start).toBeFocused();
      await page.keyboard.press("Enter");
      await expect.poll(view.changed).toEqual(["agent.start"]);
      expect((await view.changes())[0]!.args).toMatchObject({
        role: { key: lead.key },
        expect_account_id: planned.id,
      });
    });

// ADE-587 (pick.md, "A start that names a model"): the row sends the role's own model and effort,
// so the account it shows is the plan's for them. The one for the kind table would be refused.
for (const saved of ["no saved account", "a saved account without room"])
  test(
    `A waiting role with a model starts on the account the plan has for it, ${saved}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const model = "gpt-5.6";
      const effort = "low";
      const lead: Common_AdapterRole = {
        ...roles.find((role) => role.id === leadRole)!,
        client: "codex",
        model,
        effort,
      };
      const choice =
        saved === "no saved account" ? undefined : { applies: true };
      const view = await open(
        page,
        "ru",
        1440,
        {
          previews: { ...byPlan, new: preview(planned, "start", choice) },
          named: { model, effort, preview: preview(own, "start", choice) },
          refusals: choice && [
            {
              ...refusedChoice,
              details: { ...refusedChoice.details, role_id: leadRole },
            },
          ],
          roles: [lead],
        },
        "agents",
      );
      const row = page.locator('.agent-row-waiting[data-role-key="lead"]');
      await expect(row).toContainText(
        choice
          ? view.words.newChosen(chosen.label)
          : view.words.newByPlan(own.label),
      );
      await row
        .getByRole("button", {
          name: catalogs.ru.team.roster.live.start(lead.title),
          exact: true,
        })
        .click();
      if (choice)
        await page
          .locator(".launch-refusal")
          .getByRole("button", { name: view.words.startByPlan(own.label) })
          .click();
      await expect.poll(view.changed).toHaveLength(choice ? 2 : 1);
      expect((await view.changes()).at(-1)).toMatchObject({
        op: "agent.start",
        args: {
          role: { key: lead.key },
          model,
          effort,
          expect_account_id: own.id,
          ...(choice ? { by_plan: true } : {}),
        },
      });
    },
  );

// ADE-587 (accounts.md 3.4): the list says what to do about the refusal, as the other places do.
for (const width of [390, 1024, 1200, 1440])
  test(`A refused start of a waiting role offers the plan in the list, ${width}`, async ({
    page,
  }, info) => {
    const lead: Common_AdapterRole = {
      ...roles.find((role) => role.id === leadRole)!,
      client: "codex",
      model: "gpt-5.6",
    };
    const view = await open(
      page,
      "ru",
      width,
      {
        previews: byChoice,
        refusals: [
          {
            ...refusedChoice,
            details: { ...refusedChoice.details, role_id: leadRole },
          },
        ],
        roles: [lead],
      },
      "agents",
    );
    await page
      .locator('.agent-row-waiting[data-role-key="lead"]')
      .getByRole("button", {
        name: catalogs.ru.team.roster.live.start(lead.title),
        exact: true,
      })
      .click();
    // The hidden terminals tab holds the same refusal; the role finds the one on the screen.
    const refusal = page.getByRole("alert");
    await expect(refusal).toContainText(
      texts.refused(chosen.label, texts.reasons.limitUntil(until)),
    );
    await expect(
      refusal.getByRole("button", { name: texts.startByPlan(planned.label) }),
    ).toBeVisible();
    await refusal.scrollIntoViewIfNeeded();
    await expectOwnHeight(refusal);
    await shot(page, {
      path: info.outputPath(`ade-587-refused-row-ru-${width}.png`),
    });
    expect(await view.changed()).toEqual(["agent.start"]);
  });

test("The start form in the common list has the focus before its account is named", async ({
  page,
}) => {
  const view = await open(
    page,
    "ru",
    1440,
    {
      previews: byPlan,
      naming: "hold",
      project: { ...teamProject, agent_mode: "single" },
      accounts: [accounts[0]!, own, planned],
      roles: [],
      // Another project's tab: this one has no agent yet.
      terminal: terminals[1]!,
    },
    "common list",
  );
  await page
    .getByRole("button", {
      name: catalogs.ru.projectRun.startAgent,
      exact: true,
    })
    .click();
  const start = page.locator('.single-agent-start button[type="submit"]');
  await expect(start).toBeFocused();
  await expect(start).toBeDisabled();
  await page.keyboard.press("Enter");
  expect(await view.changed()).toEqual([]);

  await view.nameAccounts();
  await expect(start).toBeEnabled();
  await expect(start).toBeFocused();
  await page.keyboard.press("Enter");
  await expect.poll(view.changed).toEqual(["agent.start"]);
  expect((await view.changes())[0]!.args).toMatchObject({
    expect_account_id: planned.id,
  });
});

// ADE-565: only the person starts an agent in a paused project, and reads of the pause before the
// press: with the account they chose, with the session's own, or with none by the plan.
const onPause = (shown: Preview): Preview => ({
  ...shown,
  reason: "project_paused",
});
const paused: Previews = {
  new: onPause(preview(null, "start")),
  resume: onPause(preview(own, "resume")),
};
const pausedChoice: Previews = {
  new: onPause(preview(null, "start", { applies: true })),
  resume: onPause(preview(own, "resume", { applies: true })),
};

for (const width of [390, 1440])
  test(`A paused project says so before a start, ${width}`, async ({
    page,
  }, info) => {
    const words = catalogs.ru.core.paused;
    const picture = (name: string) =>
      info.outputPath(`ade-565-${name}-ru-${width}.png`);

    const view = await open(page, "ru", width, { previews: paused });
    await view.openMenu();
    await expect(
      view.menu.getByText(words.starts(view.words.same(own.label))),
    ).toBeVisible();
    await expect(view.menu.getByText(words.noPlan)).toBeVisible();
    await shot(page, { path: picture("menu") });

    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const field = page.getByRole("combobox", {
      name: view.handover.account,
      exact: true,
    });
    await expect(field).toContainText(view.words.byPlan(own.label));
    const why = page.locator(".handover-why", {
      hasText: catalogs.ru.accounts.plan.paused,
    });
    await expect(why).toHaveText(words.starts(view.words.same(own.label)));
    await why.scrollIntoViewIfNeeded();
    await shot(page, { path: picture("replace-resume") });
    await page
      .getByRole("radio", { name: view.handover.fresh, exact: true })
      .click();
    await expect(field).toContainText(words.planItem);
    await expect(why).toHaveText(words.noPlan);
    await why.scrollIntoViewIfNeeded();
    await shot(page, { path: picture("replace-new") });
    // The pause stays in sight whatever account is picked, and by the plan again.
    await field.click();
    await page.getByRole("option", { name: chosen.label }).click();
    await expect(field).toContainText(chosen.label);
    await expect(why).toHaveText(catalogs.ru.accounts.plan.paused);
    await expect(why).toBeVisible();
    await why.scrollIntoViewIfNeeded();
    await shot(page, { path: picture("replace-picked") });
    await field.click();
    await page.getByRole("option", { name: words.planItem }).click();
    await expect(why).toHaveText(words.noPlan);
    expect(await view.changed()).toEqual([]);
  });

for (const [scene, previews] of [
  ["by-plan", paused],
  ["chosen", pausedChoice],
] as const)
  test(
    `A waiting role's row says that the project is paused, ${scene} 390`,
    { tag: "@nightly-webkit" },
    async ({ page }, info) => {
      const lead: Common_AdapterRole = {
        ...roles.find((role) => role.id === leadRole)!,
        client: "codex",
        model: "gpt-5.6",
      };
      const view = await open(
        page,
        "ru",
        390,
        { previews, roles: [lead] },
        "agents",
      );
      const words = catalogs.ru.core.paused;
      const line =
        scene === "chosen"
          ? words.starts(view.words.newChosen(chosen.label))
          : words.noPlanHere;
      const row = page.locator('.agent-row-waiting[data-role-key="lead"]');
      const account = row.getByText(line, { exact: true });
      await expect(account).toBeVisible();
      await row.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`ade-565-row-${scene}-ru-390.png`),
      });
      // The person's press goes to the core all the same, which weighs it.
      await row
        .getByRole("button", {
          name: catalogs.ru.team.roster.live.start(lead.title),
          exact: true,
        })
        .click();
      await expect.poll(view.changed).toEqual(["agent.start"]);
    },
  );

test("Both pause lines go across the whole row under the role, 1440", async ({
  page,
}, info) => {
  const byPlanRole: Common_AdapterRole = {
    ...roles.find((role) => role.id === leadRole)!,
    client: "codex",
    model: "gpt-5.6",
  };
  const chosenRole: Common_AdapterRole = {
    ...byPlanRole,
    id: "01a254bc-f780-7003-8003-5eed00000565",
    key: "reviewer",
    title: "Ревьюер",
  };
  const view = await open(
    page,
    "ru",
    1440,
    {
      previews: paused,
      byRole: { [chosenRole.id]: pausedChoice.new },
      roles: [byPlanRole, chosenRole],
    },
    "agents",
  );
  const words = catalogs.ru.core.paused;
  for (const [key, line] of [
    [byPlanRole.key, words.noPlanHere],
    [chosenRole.key, words.starts(view.words.newChosen(chosen.label))],
  ] as const) {
    const row = page.locator(`.agent-row-waiting[data-role-key="${key}"]`);
    const account = row.getByText(line, { exact: true });
    await expect(account).toBeVisible();
    const [whole, mark, state, said] = await Promise.all(
      [
        row,
        row.locator(".agent-mark"),
        row.locator(".agent-row-state"),
        account,
      ].map(async (part) => (await part.boundingBox())!),
    );
    expect(said!.width).toBeGreaterThan(whole!.width * 0.9);
    expect(said!.y).toBeGreaterThanOrEqual(mark!.y + mark!.height);
    // One line of text, and the state stays beside the role.
    expect(said!.height).toBeLessThan(30);
    expect(state!.y).toBeLessThan(mark!.y + mark!.height);
  }
  await shot(page, { path: info.outputPath("ade-565-rows-ru-1440.png") });
});

for (const width of [390, 1440])
  test(`A new role's form keeps the pause in sight when an account is picked, ${width}`, async ({
    page,
  }, info) => {
    const claude: Common_Account = {
      ...account("Claude 1", 6),
      client: "claude_code",
    };
    const view = await open(
      page,
      "ru",
      width,
      {
        previews: paused,
        accounts: [own, planned, chosen, claude],
        control: width === 1440 || undefined,
      },
      "agents",
    );
    const { roleForm, roster } = catalogs.ru.team;
    await page.getByRole("button", { name: roster.add, exact: true }).click();
    const form = page.getByRole("form", { name: roleForm.title });
    if (width === 1440) {
      await form.locator(".team-role-field").getByRole("combobox").click();
      await page.getByRole("option", { name: "PM", exact: true }).click();
    }
    const field = form.getByRole("combobox", {
      name: catalogs.ru.terminal.single.account,
      exact: true,
    });
    await expect(field).toContainText(catalogs.ru.core.paused.planItem);
    await field.click();
    await page.getByRole("option", { name: claude.label }).click();
    await expect(field).toContainText(claude.label);
    const pause = form.getByText(catalogs.ru.accounts.plan.paused, {
      exact: true,
    });
    await expect(pause).toBeVisible();
    await pause.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-565-new-role-picked-ru-${width}.png`),
    });
    if (width === 1440) {
      // The list of accounts has just closed: the fields below stay side by side.
      const { answerLanguage, rolePermission, worktreeSandbox } = catalogs.ru;
      const boxes = await Promise.all(
        [worktreeSandbox.label, answerLanguage.label, rolePermission.label].map(
          async (name) =>
            (await form
              .getByRole("combobox", { name, exact: true })
              .boundingBox())!,
        ),
      );
      const dialogue = (await form
        .getByText(catalogs.ru.terminal.dialogue.composer.enable, {
          exact: true,
        })
        .boundingBox())!;
      for (const [index, box] of boxes.entries()) {
        const before = boxes[index - 1];
        if (before) {
          expect(Math.abs(box.y - before.y)).toBeLessThan(2);
          expect(box.x).toBeGreaterThanOrEqual(before.x + before.width);
        }
        expect(box.y + box.height).toBeLessThanOrEqual(dialogue.y);
      }
    }
    expect(await view.changed()).toEqual([]);
  });

// ADE-567: a person may start in a paused project on the account they picked, so
// a pause that comes during the press has to stop that press and be seen first.
for (const width of [390, 1440]) {
  test(`A new role pressed as the core answers sends nothing before the pause is seen, ${width}`, async ({
    page,
  }, info) => {
    const claude: Common_Account = {
      ...account("Claude 1", 6),
      client: "claude_code",
    };
    await addLateAnswers(page);
    const view = await open(
      page,
      "ru",
      width,
      { previews: byPlan, accounts: [own, planned, chosen, claude] },
      "agents",
    );
    const { roleForm, roster } = catalogs.ru.team;
    await page.getByRole("button", { name: roster.add, exact: true }).click();
    const form = page.getByRole("form", { name: roleForm.title });
    await form
      .getByRole("radio", { name: roleForm.areas.design, exact: true })
      .check();
    const field = form.getByRole("combobox", {
      name: catalogs.ru.terminal.single.account,
      exact: true,
    });
    await expect(field).toContainText(view.words.byPlan(planned.label));
    await field.click();
    await page.getByRole("option", { name: claude.label }).click();
    await expect(field).toContainText(claude.label);
    await pressAsPaused(
      page,
      view,
      form.getByRole("button", { name: roster.live.startShort, exact: true }),
      form.getByText(catalogs.ru.accounts.plan.paused, { exact: true }),
      paused.new,
      (name) => info.outputPath(`ade-567-paused-role-${name}-ru-${width}.png`),
    );
    expect(await view.changes()).toMatchObject([
      { op: "agent.start", args: { account_id: claude.id } },
    ]);
  });

  // A running agent gets a question first; a stopped one is replaced at once.
  test(`A replacement pressed as the core answers sends nothing before the pause is seen, ${width}`, async ({
    page,
  }, info) => {
    await addLateAnswers(page);
    const view = await open(
      page,
      "ru",
      width,
      { previews: byPlan },
      "terminals",
      false,
    );
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const field = page.getByRole("combobox", {
      name: view.handover.account,
      exact: true,
    });
    await expect(field).toContainText(view.words.byPlan(own.label));
    await field.click();
    await page.getByRole("option", { name: chosen.label }).click();
    await expect(field).toContainText(chosen.label);
    await pressAsPaused(
      page,
      view,
      page.getByRole("button", { name: view.handover.submit, exact: true }),
      page.locator(".handover-why", {
        hasText: catalogs.ru.accounts.plan.paused,
      }),
      paused.resume,
      (name) =>
        info.outputPath(`ade-567-paused-replace-${name}-ru-${width}.png`),
    );
    expect(await view.changes()).toMatchObject([
      { op: "agent.relaunch", args: { account_id: chosen.id } },
    ]);
  });
}

/** The project is paused as the button is down; the next press goes through. */
async function pressAsPaused(
  page: Page,
  view: Awaited<ReturnType<typeof open>>,
  button: Locator,
  pause: Locator,
  late: Preview,
  picture: (name: string) => string,
) {
  const op = "account.plan.preview";
  await holdAnswers(page, op);
  await answerWith(page, op, late);
  await publishEvent(page, "account.updated", 2, { account: planned });
  await answerIsLate(page);
  await expect(pause).toHaveCount(0);
  const moved = await pressThroughAnswer(page, button, () =>
    shot(page, { path: picture("pressed") }).then(() => undefined),
  );
  await expect(pause).toBeVisible();
  await shot(page, { path: picture("released") });
  expect(await view.changed()).toEqual([]);
  expect(moved).toBeLessThan(1);
  await button.click();
  await expect.poll(view.changed).toHaveLength(1);
}

// ADE-567: the plan sets the client and the model as well as the account, so the form names them,
// locks its own model and effort, and its other fields follow the client that starts. An account
// picked by name gives the form's own client back.
const claude: Common_Account = {
  ...account("Claude 1", 6),
  client: "claude_code",
};
const claudeByPlan: Preview = {
  ...preview(claude, "start"),
  next: { ...preview(claude, "start").next!, model: "claude-opus-5-6" },
};
const planOp = "account.plan.preview";

/** The model list of one account. */
function modelsOf(
  of: Common_Account,
  ...models: { id: string; display_name?: string }[]
): Result<"account.model_options"> {
  const efforts = ["low", "high"];
  return {
    default_model: models[0]!.id,
    models: models.map((model) => ({
      ...model,
      output_micros_per_mtok: null,
      efforts,
    })),
    efforts,
    catalog: {
      account_id: of.id,
      account_kind: "subscription",
      source: "vendor_api",
      fetched_at: new Date().toISOString(),
      stale_at: null,
      published_on: null,
      refreshable: false,
      status: "ready",
      error: null,
    },
  };
}
const models = {
  [planned.id]: modelsOf(planned, { id: "gpt-5.6" }),
  [claude.id]: modelsOf(
    claude,
    { id: "claude-sonnet-5-6" },
    { id: "claude-haiku-5-5" },
    // The list's own name for it, which the id does not give.
    { id: "claude-opus-5-6", display_name: "Opus 5.6" },
  ),
};

/** A form whose account list has the plan's item, opened on Claude Code. */
async function openPlanForm(
  page: Page,
  kind: "new role" | "project agent",
  language: Language,
  scene: Pick<Setup, "previews" | "refusals" | "naming" | "secondPlanRead"> &
    Pick<Setup, "unplanned" | "resolveAntigravity"> &
    Pick<Setup, "byClient" | "past" | "planOf" | "planStays" | "models"> & {
      /** An account beside the ones that every such form has. */
      also?: Common_Account;
    },
  width = 390,
) {
  const words = catalogs[language];
  const single = kind === "project agent";
  await addLateAnswers(page);
  const { also, ...setup } = scene;
  const view = await open(
    page,
    language,
    width,
    {
      models,
      ...setup,
      accounts: [own, planned, chosen, claude, ...(also ? [also] : [])],
      ...(single
        ? {
            project: { ...teamProject, agent_mode: "single" as const },
            roles: [],
            terminal: terminals[1]!,
          }
        : {}),
    },
    single ? "common list" : "agents",
  );
  let form = page.locator(".single-agent-start");
  if (single)
    await page
      .getByRole("button", { name: words.projectRun.startAgent, exact: true })
      .click();
  else {
    const { roleForm, roster } = words.team;
    await page.getByRole("button", { name: roster.add, exact: true }).click();
    form = page.getByRole("form", { name: roleForm.title });
    await form
      .getByRole("radio", { name: roleForm.areas.design, exact: true })
      .check();
  }
  const list = (name: string) =>
    form.getByRole("combobox", { name, exact: true });
  async function pick(field: Locator, option: string) {
    await field.click();
    await page.getByRole("option", { name: option }).click();
  }
  const access = list(words.rolePermission.label);
  return {
    view,
    pick,
    client: list(words.terminal.single.client),
    account: list(words.terminal.single.account),
    model: list(words.modelPicker.model),
    effort: list(words.modelPicker.effort),
    /** Of what time the model list is, under the model. */
    listTime: form.locator(".model-catalog-footer"),
    line: (client: string, model: string) =>
      form.getByText(words.core.launchAccount.planPick(client, model), {
        exact: true,
      }),
    lines: form.locator(".handover-why"),
    /** Said below the button of a press that started nothing. */
    note: (words: string) =>
      page.getByRole("status").filter({ hasText: words }),
    warning: form.locator(".role-permission-warning"),
    chooseFullAccess: () => pick(access, words.rolePermission.full),
    dialogue: form.getByRole("switch", {
      name: words.terminal.dialogue.composer.enable,
    }),
    start: single
      ? form.locator('button[type="submit"]')
      : form.getByRole("button", {
          name: words.team.roster.live.startShort,
          exact: true,
        }),
    /** What the starts sent so far asked for. */
    asked: async () => (await view.changes()).map(({ args }) => args),
  };
}

/** The first press is refused, so the form's next one can be read as well. */
const refusedOnce: Refusal[] = [{ code: "conflict", details: {} }];
const { fullNote, codexNote } = ru.rolePermission;

for (const kind of ["new role", "project agent"] as const) {
  const file = kind.replace(" ", "-");
  for (const language of ["ru", "en"] as const)
    test(
      `The plan's item names the client and the model that start and locks the form's own, ${kind} ${language}`,
      { tag: "@nightly-webkit" },
      async ({ page }, info) => {
        const form = await openPlanForm(page, kind, language, {
          previews: byPlan,
          refusals: refusedOnce,
        });
        const { view, account, model, effort } = form;
        const byDefault = catalogs[language].modelPicker.default;
        const line = form.line("Codex", "GPT-5.6");
        await expect(form.client).toHaveText(
          catalogs[language].terminal.single.clientByPlan,
        );
        await expect(account).toContainText(view.words.byPlan(planned.label));
        await expect(line).toBeVisible();
        await expect(model).toBeDisabled();
        await expect(effort).toBeDisabled();
        await expect(form.listTime).toHaveCount(0);
        await expect(model).toHaveText(byDefault);
        if (language === "ru") {
          await line.scrollIntoViewIfNeeded();
          await shot(page, {
            path: info.outputPath(`ade-567-plan-pick-${file}-ru-390.png`),
          });
        }

        await form.pick(account, claude.label);
        await expect(form.lines).toHaveCount(0);
        await expect(form.client).toContainText("Claude Code");
        await expect(model).toBeEnabled();
        await expect(effort).toBeEnabled();
        await expect(form.listTime).toBeVisible();
        await form.pick(model, "Claude Haiku 5.5");
        await form.start.click();
        await expect.poll(view.changed).toHaveLength(1);
        expect((await form.asked())[0]).toMatchObject({
          client: "claude_code",
          account_id: claude.id,
          model: "claude-haiku-5-5",
        });

        // Back on the plan's item the picked model is neither shown nor sent.
        await form.pick(account, view.words.byPlan(planned.label));
        await expect(line).toBeVisible();
        await expect(model).toBeDisabled();
        await expect(model).toHaveText(byDefault);
        await form.start.click();
        await expect.poll(view.changed).toHaveLength(2);
        const byItem = (await form.asked())[1];
        expect(byItem).toMatchObject({
          client: "codex",
          expect_account_id: planned.id,
        });
        expect(byItem).not.toHaveProperty("account_id");
        expect(byItem).not.toHaveProperty("model");
        expect(byItem).not.toHaveProperty("effort");
      },
    );

  test(
    `Full access and the dialogue follow the client the plan starts, ${kind}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const form = await openPlanForm(page, kind, "ru", {
        previews: byPlan,
        refusals: refusedOnce,
      });
      await expect(form.line("Codex", "GPT-5.6")).toBeVisible();
      await expect(form.dialogue).toHaveCount(0);
      await form.chooseFullAccess();
      await expect(form.warning).toContainText(fullNote("Codex"));
      await expect(form.warning).toContainText(codexNote);
      await form.start.click();
      await expect.poll(form.view.changed).toHaveLength(1);
      const byItem = (await form.asked())[0];
      expect(byItem).toMatchObject({
        client: "codex",
        expect_account_id: planned.id,
        profile: { permission: "full" },
      });
      expect(byItem).not.toHaveProperty("managed");

      // An account picked by name brings the field's client back.
      await form.pick(form.account, claude.label);
      await expect(form.warning).toContainText(fullNote("Claude Code"));
      await expect(form.warning).not.toContainText(codexNote);
      await form.dialogue.click();
      await expect(form.dialogue).toBeChecked();
      await form.start.click();
      await expect.poll(form.view.changed).toHaveLength(2);
      expect((await form.asked())[1]).toMatchObject({
        client: "claude_code",
        account_id: claude.id,
        profile: { permission: "full" },
        managed: true,
      });
    },
  );

  test(
    `The dialogue is offered when the plan starts Claude Code, ${kind}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const form = await openPlanForm(page, kind, "ru", {
        previews: { ...byPlan, new: claudeByPlan },
      });
      await expect(form.line("Claude Code", "Opus 5.6")).toBeVisible();
      await form.dialogue.click();
      await expect(form.dialogue).toBeChecked();
      await form.start.click();
      await expect.poll(form.view.changed).toHaveLength(1);
      // The core weighs the dialogue against the client of the request.
      expect((await form.asked())[0]).toMatchObject({
        client: "claude_code",
        expect_account_id: claude.id,
        managed: true,
      });
    },
  );

  test(`Full access asks again when the plan changes the client under the press, ${kind}`, async ({
    page,
  }) => {
    const form = await openPlanForm(page, kind, "ru", {
      previews: byPlan,
      refusals: [accountChanged(planned, claude)],
    });
    const { view, start, warning } = form;
    const before = form.line("Codex", "GPT-5.6");
    const after = form.line("Claude Code", "Opus 5.6");
    await expect(before).toBeVisible();
    await form.chooseFullAccess();
    await expect(warning).toContainText(codexNote);

    await holdAnswers(page, planOp);
    await answerWith(page, planOp, claudeByPlan);
    await publishEvent(page, "account.updated", 2, { account: chosen });
    await answerIsLate(page);
    const moved = await pressThroughAnswer(page, start, async () => {
      await expect(before).toBeVisible();
      await expect(warning).toContainText(codexNote);
    });
    expect(moved).toBeLessThan(1);
    // Refused for the account it showed; now the form shows the other client.
    await expect(form.account).toContainText(view.words.byPlan(claude.label));
    await expect(after).toBeVisible();
    await expect(before).toHaveCount(0);
    await expect(warning).toContainText(fullNote("Claude Code"));
    await expect(warning).not.toContainText(codexNote);

    await start.click();
    await expect.poll(view.changed).toHaveLength(2);
    const profile = { permission: "full" };
    expect(await form.asked()).toMatchObject([
      { client: "codex", expect_account_id: planned.id, profile },
      { client: "claude_code", expect_account_id: claude.id, profile },
    ]);
  });

  for (const unseen of ["no room", "a failed answer"] as const)
    test(`Full access starts nothing on an account nobody saw after ${unseen}, ${kind}`, async ({
      page,
    }, info) => {
      const noRoom = unseen === "no room";
      const form = await openPlanForm(page, kind, "ru", {
        previews: noRoom ? { ...byPlan, new: preview(null, "start") } : byPlan,
        naming: noRoom ? undefined : "refuse",
      });
      const { view, start } = form;
      await form.chooseFullAccess();
      await expect.soft(form.model).toBeDisabled();
      await expect(form.lines).toHaveCount(0);
      await expect(form.warning).not.toContainText(codexNote);
      await expect(start).toBeEnabled();

      // Still no account: the press is not silent, it says why where it was made.
      const none = view.words.byPlanNone;
      const note = form.note(noRoom ? none : ru.terminal.single.limitsNoAnswer);
      await expect(note).toHaveCount(0);
      await start.click();
      await expect(note).toBeInViewport();
      expect(await view.changed()).toEqual([]);
      const state = unseen.replaceAll(" ", "-");
      await shot(page, {
        path: info.outputPath(`ade-567-${state}-${file}-ru-390.png`),
      });
      if (noRoom) {
        // Another account answers it, and the way back to the plan is no press.
        await form.pick(form.account, claude.label);
        await expect(note).toHaveCount(0);
        await form.pick(form.account, none);
        await expect(form.model).toBeDisabled();
        await expect(note).toHaveCount(0);
        await start.click();
        await expect(note).toBeInViewport();
      }

      // The plan can name an account by now, and nothing has told the form.
      if (noRoom) await answerWith(page, planOp, byPlan.new);
      else await view.nameAccounts();
      await start.click();
      expect(await view.changed()).toEqual([]);
      await expect(form.line("Codex", "GPT-5.6")).toBeVisible();
      await expect(note).toHaveCount(0);
      await expect(form.warning).toContainText(codexNote);
      expect(await view.changed()).toEqual([]);

      await start.click();
      await expect.poll(view.changed).toHaveLength(1);
      expect((await form.asked())[0]).toMatchObject({
        client: "codex",
        expect_account_id: planned.id,
        profile: { permission: "full" },
      });
    });
}

test(
  "Full access waits for a press after the plan mode answers late, new role",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const form = await openPlanForm(page, "new role", "ru", {
      previews: byPlan,
      naming: "refuse",
    });
    const { start, view } = form;
    const note = form.note(ru.terminal.single.limitsNoAnswer);
    await form.chooseFullAccess();
    await expect(form.model).toBeDisabled();
    await expect(form.lines).toHaveCount(0);
    await expect(form.warning).not.toContainText(codexNote);
    await expect(start).toBeEnabled();

    await holdAnswers(page, "account.plan.get");
    await start.click();
    await expect(note).toBeInViewport();
    expect(await view.changed()).toEqual([]);
    await answerIsLate(page);

    // The preview has already refused. The delayed mode read still says managed.
    await view.nameAccounts();
    await releaseAnswers(page);
    await page.evaluate(async () => {
      for (let frame = 0; frame < 10; frame++)
        await new Promise((done) => requestAnimationFrame(done));
    });

    await start.click();
    expect(await view.changed(), "the second press only asks").toEqual([]);
    await expect(form.line("Codex", "GPT-5.6")).toBeVisible();
    await expect(form.warning).toContainText(codexNote);
    await expect(note).toHaveCount(0);

    await start.click();
    await expect.poll(view.changed).toEqual(["agent.start"]);
    expect(await form.asked()).toMatchObject([
      {
        client: "codex",
        expect_account_id: planned.id,
        profile: { permission: "full" },
      },
    ]);
  },
);

// ADE-567: the agent's form reads the plan twice, for the account it names and for whether the plan
// picks. With the second read lost it still starts what its account field names.
test(
  "The agent form follows the account it names when its other read of the plan fails",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const form = await openPlanForm(page, "project agent", "ru", {
      previews: byPlan,
      secondPlanRead: "refuse",
    });
    const { view } = form;
    await expect(form.client).toHaveText(ru.terminal.single.clientByPlan);
    await expect(form.account).toContainText(view.words.byPlan(planned.label));
    await expect.soft(form.line("Codex", "GPT-5.6")).toBeVisible();
    await expect.soft(form.model).toBeDisabled();
    await form.chooseFullAccess();
    await expect(form.warning).toContainText(fullNote("Codex"));
    await expect.soft(form.warning).toContainText(codexNote);
    await form.start.click();
    await expect.poll(view.changed).toHaveLength(1);
    expect((await form.asked())[0]).toMatchObject({
      client: "codex",
      expect_account_id: planned.id,
      profile: { permission: "full" },
    });
  },
);

// ADE-567: the same for a replacement, whose form opens on the plan's item when the role has no
// choice of its own.
for (const unseen of ["no room", "a failed answer"] as const)
  test(`A replacement starts nothing on an account nobody saw after ${unseen}`, async ({
    page,
  }, info) => {
    const noRoom = unseen === "no room";
    await addLateAnswers(page);
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: noRoom
          ? { new: preview(null, "start"), resume: preview(null, "resume") }
          : byPlan,
        naming: noRoom ? undefined : "refuse",
      },
      "terminals",
      false,
    );
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const field = page.getByRole("combobox", {
      name: view.handover.account,
      exact: true,
    });
    const submit = page.getByRole("button", {
      name: view.handover.submit,
      exact: true,
    });
    const none = view.words.byPlanNone;
    const note = page.getByRole("status").filter({
      hasText: noRoom ? none : ru.terminal.single.limitsNoAnswer,
    });
    await expect(field).toContainText(noRoom ? none : ru.accounts.plan.title);
    if (noRoom) {
      // ADE-643: the plan has answered, so the button is off and says why.
      await expect(submit).toBeDisabled();
    } else {
      await expect(note).toHaveCount(0);
      await submit.click();
    }
    await expect(note).toBeInViewport();
    expect(await view.changed()).toEqual([]);
    await shot(page, {
      path: info.outputPath(
        `ade-567-replace-${unseen.replaceAll(" ", "-")}-ru-390.png`,
      ),
    });

    if (noRoom) {
      // An account picked by name answers it. Back on the plan's item it is the same again.
      await field.click();
      await page.getByRole("option", { name: chosen.label }).click();
      await expect(note).toHaveCount(0);
      await expect(submit).toBeEnabled();
      await field.click();
      await page.getByRole("option", { name: none }).click();
      await expect(field).toContainText(none);
      await expect(submit).toBeDisabled();
      await expect(note).toBeInViewport();

      // The plan names an account while a finger is down on the button that is off: the button
      // comes on after it, and the finger starts nothing.
      await holdAnswers(page, planOp);
      await answerWith(page, planOp, byPlan.resume);
      await publishEvent(page, "account.updated", 2, { account: planned });
      await answerIsLate(page);
      const before = (await submit.boundingBox())!;
      await page.mouse.move(
        before.x + before.width / 2,
        before.y + before.height / 2,
      );
      await page.mouse.down();
      await releaseAnswers(page);
      await expect(field).toContainText(view.words.byPlan(own.label));
      await expect(submit).toBeDisabled();
      const after = (await submit.boundingBox())!;
      expect(Math.hypot(after.x - before.x, after.y - before.y)).toBeLessThan(
        1,
      );
      await page.mouse.up();
      await expect(submit).toBeEnabled();
    } else {
      await view.nameAccounts();
      await publishEvent(page, "account.updated", 2, { account: planned });
    }
    await expect(field).toContainText(view.words.byPlan(own.label));
    await expect(note).toHaveCount(0);
    expect(await view.changed()).toEqual([]);

    await submit.click();
    await expect.poll(view.changed).toHaveLength(1);
    const [sent] = await view.relaunches();
    expect(sent).toMatchObject({
      session: "resume",
      expect_account_id: own.id,
      ...(noRoom ? { by_plan: true } : {}),
    });
    expect(sent).not.toHaveProperty("account_id");
  });

// ADE-593: with its read of the plan lost the form still shows an account that nobody chose. The
// core may start that one alone, and it is no choice of the person's.
for (const shown of ["the role's own", "another client's"] as const)
  test(
    `A replacement with the plan unread starts only the account it shows, ${shown}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const other = shown === "another client's";
      const view = await open(
        page,
        "ru",
        390,
        {
          previews: {
            new: preview(planned, "start"),
            resume: preview(planned, "resume"),
          },
          accounts: [own, planned, claude],
          resolves: true,
          refusals: [accountChanged(other ? claude : own, planned)],
        },
        "terminals",
        false,
      );
      await view.openMenu();
      await view.refusePlan(true);
      await view.menu
        .getByRole("button", { name: view.handover.menu, exact: true })
        .click();
      const list = (name: string) =>
        page.getByRole("combobox", { name, exact: true });
      const field = list(view.handover.account);
      const submit = page.getByRole("button", {
        name: view.handover.submit,
        exact: true,
      });
      if (other) {
        await list(view.handover.client).click();
        await page.getByRole("option", { name: "Claude Code" }).click();
        await page
          .getByRole("radio", { name: view.handover.fresh, exact: true })
          .click();
      }
      await expect(field).toContainText(
        other ? view.handover.defaultAccount(claude.label) : own.label,
      );
      await view.refusePlan(false);
      await submit.click();
      await expect.poll(view.relaunches).toHaveLength(1);
      const [sent] = await view.relaunches();
      expect(sent).toMatchObject(
        other
          ? {
              session: "new",
              client: "claude_code",
              expect_account_id: claude.id,
            }
          : { session: "resume", expect_account_id: own.id },
      );
      expect(sent).not.toHaveProperty("account_id");
      expect(sent).not.toHaveProperty("by_plan");

      // Refused, for the plan gives another one. The form reads the plan again and names it.
      await expect(
        page.getByText(
          view.words.changed(other ? claude.label : own.label, planned.label),
        ),
      ).toBeVisible();
      if (other) return;
      await expect(field).toContainText(view.words.byPlan(planned.label));
      await submit.click();
      await expect.poll(view.relaunches).toHaveLength(2);
      expect((await view.relaunches())[1]).toMatchObject({
        session: "resume",
        expect_account_id: planned.id,
      });
    },
  );

// The plan's account for another client was asked by whether the session can go on, and that by the
// account, without an end: the whole page gave way to «Не удалось загрузить проекты.».
test(
  "Another client picked in a replacement is asked of the plan and the page stays, 390",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: { ...byPlan, new: claudeByPlan },
        accounts: [own, planned, claude],
        resolves: true,
      },
      "terminals",
      false,
    );
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const list = (name: string) =>
      page.getByRole("combobox", { name, exact: true });
    const field = list(view.handover.account);
    // The plan has answered for the agent's own client.
    await expect(field).toContainText(view.words.byPlan(own.label));
    await list(view.handover.client).click();
    await page.getByRole("option", { name: "Claude Code" }).click();

    await expect(field).toContainText(view.words.byPlan(claude.label));
    await expect(list(view.handover.client)).toHaveText("Claude Code");
    // No client continues another one's session.
    await expect(
      page.getByRole("radio", { name: view.handover.fresh, exact: true }),
    ).toBeChecked();
    await expect(page.locator("#project-title")).toBeVisible();
    await expect(page.getByText(ru.projects.loadFailed)).toHaveCount(0);

    await list(view.handover.client).click();
    await page.getByRole("option", { name: "Codex" }).click();
    await expect(field).toContainText(view.words.byPlan(own.label));
    expect(await view.changed()).toEqual([]);
  },
);

// ADE-567: the release of a press can go to another window, so the form does not wait for it.
test("A form shows a late answer when the window loses the focus during a press", async ({
  page,
}) => {
  const form = await openPlanForm(page, "new role", "ru", {
    previews: byPlan,
  });
  const before = form.line("Codex", "GPT-5.6");
  await expect(before).toBeVisible();
  await holdAnswers(page, planOp);
  await answerWith(page, planOp, claudeByPlan);
  await publishEvent(page, "account.updated", 2, { account: chosen });
  await answerIsLate(page);
  await pressThroughAnswer(page, form.start, async () => {
    await expect(before).toBeVisible();
    await page.evaluate(() => window.dispatchEvent(new Event("blur")));
    await expect(form.line("Claude Code", "Opus 5.6")).toBeVisible();
    await expect(before).toHaveCount(0);
  });
});

// ADE-582: a person sees the client and the model that a press by the plan starts, wherever the
// press is, and only the row they pressed starts, with what it showed.
const upperRole: Common_AdapterRole = {
  ...roles.find((role) => role.id === leadRole)!,
  client: "claude_code",
  model: null,
  effort: null,
};
const lowerRole: Common_AdapterRole = {
  ...upperRole,
  id: "01a254bc-f780-7003-8003-5eed00000582",
  key: "interface",
  title: "Разработчик интерфейса для телефонов и больших экранов",
  client: "codex",
};
const everyAccount = [own, planned, chosen, claude];
const rowSizes: [Language, number][] = [
  ["ru", 390],
  ["ru", 1024],
  ["ru", 1200],
  ["ru", 1440],
  ["en", 390],
];

/** The parts of a waiting role in the project's list. */
function waitingRow(page: Page, language: Language, role: Common_AdapterRole) {
  const row = page.locator(`.agent-row-waiting[data-role-key="${role.key}"]`);
  return {
    row,
    /** The row with what stands under it. */
    item: page.locator(".roster-item", { has: row }),
    model: row.locator(".agent-row-model"),
    start: row.getByRole("button", {
      name: catalogs[language].team.roster.live.start(role.title),
      exact: true,
    }),
  };
}

for (const [language, width] of rowSizes) {
  test(`A waiting role's row names the client and the model the plan starts, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(
      page,
      language,
      width,
      {
        previews: byPlan,
        byRole: { [lowerRole.id]: claudeByPlan },
        accounts: everyAccount,
        roles: [upperRole, lowerRole],
      },
      "agents",
    );
    // Each of the two was made for the client that the plan gives to the other.
    const upper = waitingRow(page, language, upperRole);
    const lower = waitingRow(page, language, lowerRole);
    await expect(upper.model).toHaveText("Codex · GPT-5.6");
    await expect(upper.row).toContainText(view.words.newByPlan(planned.label));
    await expect(lower.model).toHaveText("Claude Opus 5.6");
    await expect(lower.row).toContainText(view.words.newByPlan(claude.label));
    await lower.row.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-582-rows-${language}-${width}.png`),
    });
    await lower.start.click();
    await expect.poll(view.changed).toEqual(["agent.start"]);
    expect((await view.changes())[0]!.args).toMatchObject({
      role: { key: lowerRole.key },
      expect_account_id: claude.id,
    });
  });

  test(`The refusal of a start stands under the row of its role, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(
      page,
      language,
      width,
      {
        previews: byChoice,
        byRole: { [lowerRole.id]: claudeByPlan },
        accounts: everyAccount,
        refusals: [
          {
            ...refusedChoice,
            details: { ...refusedChoice.details, role_id: upperRole.id },
          },
        ],
        roles: [upperRole, lowerRole],
      },
      "agents",
    );
    const upper = waitingRow(page, language, upperRole);
    const lower = waitingRow(page, language, lowerRole);
    // The person's account is of a client on which the role has no model of its own.
    await expect(upper.model).toHaveText(`Codex · ${view.role.default}`);
    await upper.start.click();
    const refusal = upper.item.getByRole("alert");
    await expect(refusal).toContainText(
      view.words.refused(chosen.label, view.words.reasons.limitUntil(until)),
    );
    // The hidden terminals tab holds the same refusal; the role finds the one on the screen.
    await expect(page.getByRole("alert")).toHaveCount(1);
    const byPlanButton = refusal.getByRole("button", {
      name: view.words.startByPlan(planned.label),
    });
    await expect(byPlanButton).toBeVisible();
    await expectOwnHeight(refusal);
    const [above, said, below] = await Promise.all(
      [upper.row, refusal, lower.row].map(
        async (part) => (await part.boundingBox())!,
      ),
    );
    expect(said!.y).toBeGreaterThanOrEqual(above!.y + above!.height);
    expect(below!.y).toBeGreaterThanOrEqual(said!.y + said!.height);
    await refusal.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-582-refusal-${language}-${width}.png`),
    });
    await byPlanButton.click();
    await expect.poll(view.changed).toEqual(["agent.start", "agent.start"]);
    expect((await view.changes())[1]!.args).toMatchObject({
      role: { key: upperRole.key },
      by_plan: true,
      expect_account_id: planned.id,
    });
  });

  test(`The menu names the client and the model of a new session, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, {
      previews: { ...byPlan, new: claudeByPlan },
      accounts: everyAccount,
    });
    await view.openMenu();
    const { newByPlan, newPair, same } = view.words;
    const line = `${newByPlan(claude.label)}. ${newPair("Claude Opus 5.6")}`;
    await expect(view.menu.getByText(line, { exact: true })).toBeVisible();
    // The same session goes on with what it has, so only its account is said.
    await expect(
      view.menu.getByText(same(own.label), { exact: true }),
    ).toBeVisible();
    await shot(page, {
      path: info.outputPath(`ade-582-menu-${language}-${width}.png`),
    });
    await view.menu.getByRole("button", { name: view.role.newSession }).click();
    await expect(page.locator(".core-confirm")).toContainText(line);
    await page
      .getByRole("button", {
        name: view.role.confirmYes(view.role.newSession),
        exact: true,
      })
      .click();
    await expect.poll(view.relaunches).toHaveLength(1);
    expect((await view.relaunches())[0]).toMatchObject({
      session: "new",
      expect_account_id: claude.id,
    });
  });
}

test(
  "The refusal of a waiting role stays under its row while the form of a new role is open",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(
      page,
      "ru",
      1440,
      {
        previews: byPlan,
        refusals: [accountChanged(planned, own)],
        roles: [upperRole, lowerRole],
      },
      "agents",
    );
    const { roleForm, roster } = catalogs.ru.team;
    await page.getByRole("button", { name: roster.add, exact: true }).click();
    await expect(
      page.getByRole("form", { name: roleForm.title }),
    ).toBeVisible();
    const upper = waitingRow(page, "ru", upperRole);
    await upper.start.click();
    await expect(upper.item.getByRole("alert")).toContainText(
      view.words.changed(planned.label, own.label),
    );
    await expect(page.getByRole("alert")).toHaveCount(1);
  },
);

test(
  "The menu names the model of a new session on the account the person chose",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(page, "ru", 1440, { previews: byChoice });
    await view.openMenu();
    const { newChosen, newPair } = view.words;
    await expect(
      view.menu.getByText(
        `${newChosen(chosen.label)}. ${newPair("Codex · GPT-5.6")}`,
        { exact: true },
      ),
    ).toBeVisible();
  },
);

test(
  "A waiting role names no client before the core does",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(
      page,
      "ru",
      1440,
      { previews: byPlan, naming: "hold", roles: [upperRole] },
      "agents",
    );
    const { row, model } = waitingRow(page, "ru", upperRole);
    await expect(row).toContainText(catalogs.ru.accounts.plan.checking);
    await expect(model).toHaveText(
      catalogs.ru.team.roster.live.accountAtLaunch,
    );
    await view.nameAccounts();
    await expect(model).toHaveText("Codex · GPT-5.6");
  },
);

for (const unseen of ["no room", "a failed answer"] as const)
  test(
    `A waiting role starts nothing on an account nobody saw after ${unseen}`,
    { tag: "@nightly-webkit" },
    async ({ page }, info) => {
      const failed = unseen === "a failed answer";
      /** Its model was picked for it, so the plan changes neither the model nor the client. */
      const named: Common_AdapterRole = {
        ...lowerRole,
        client: "claude_code",
        model: "claude-opus-5-6",
      };
      await addLateAnswers(page);
      const view = await open(
        page,
        "ru",
        390,
        {
          previews: { ...byPlan, new: preview(null, "start") },
          ...(failed ? { naming: "refuse" as const } : {}),
          roles: [upperRole, named],
        },
        "agents",
      );
      const { row, item, model, start } = waitingRow(page, "ru", upperRole);
      const why = failed
        ? catalogs.ru.terminal.single.limitsNoAnswer
        : view.words.byPlanNone;
      await expect(row).toContainText(why);
      await expect(model).toHaveText(
        failed
          ? catalogs.ru.team.roster.live.accountAtLaunch
          : view.words.planPicks,
      );
      await expect(waitingRow(page, "ru", named).model).toHaveText(
        "Claude Opus 5.6",
      );
      const note = item.getByRole("status").filter({ hasText: why });
      await expect(note).toHaveCount(0);
      await start.click();
      await expect(note).toBeVisible();
      await shot(page, {
        path: info.outputPath(
          `ade-582-${unseen.replaceAll(" ", "-")}-ru-390.png`,
        ),
      });

      // The next press asks again. The account that comes with it was on no screen as it was made.
      await answerWith(page, planOp, preview(planned, "start"));
      await view.nameAccounts();
      await start.click();
      await expect(model).toHaveText("Codex · GPT-5.6");
      await expect(row).toContainText(view.words.newByPlan(planned.label));
      await expect(note).toHaveCount(0);
      expect(await view.changed()).toEqual([]);
      await start.click();
      await expect.poll(view.changed).toEqual(["agent.start"]);
      expect((await view.changes())[0]!.args).toMatchObject({
        role: { key: upperRole.key },
        expect_account_id: planned.id,
      });
    },
  );

// ADE-809: under a plan a row asks for an account only while the plan has nobody for it.
for (const panel of ["closed", "open"] as const)
  test(
    `A waiting role that asked for an account goes back once the plan has one, its panel ${panel}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await addLateAnswers(page);
      const view = await open(
        page,
        "ru",
        390,
        {
          previews: {
            new: { ...preview(null, "start"), reason: "no_eligible_option" },
            resume: preview(own, "resume"),
          },
          accounts: [],
          roles: [upperRole],
          unusable: { claude_code: { code: "no_account", details: {} } },
        },
        "agents",
      );
      const { row, model, start } = waitingRow(page, "ru", upperRole);
      const card = row.locator(".saved-role-start");
      const add = card.getByRole("button", {
        name: catalogs.ru.wizard.core.setup.add,
        exact: true,
      });
      await expect(add).toBeVisible();
      await expect(start).toHaveCount(0);

      // The plan gets a Codex account. In the open panel nobody is signed in to it yet.
      const added: Common_Account =
        panel === "closed"
          ? planned
          : {
              ...planned,
              sign_in: { ...planned.sign_in, state: "unknown" },
            };
      const setup = card.locator(".wizard-setup");
      if (panel === "open") {
        await add.click();
        await expect(setup).toBeVisible();
      } else await card.focus();
      await answerWith(page, planOp, preview(added, "start"));
      await publishEvent(page, "account.added", 2, { account: added });
      if (panel === "open") {
        // The new answer is in, and what the person is doing in the card stays.
        await expect(card).toContainText(added.label);
        await expect(setup).toBeVisible();
        await setup
          .getByRole("button", {
            name: catalogs.ru.accounts.installClient.close,
            exact: true,
          })
          .click();
      }
      await expect(card).toHaveCount(0);
      await expect(start).toBeFocused();
      await expect(model).toHaveText("Codex · GPT-5.6");
      // A row that asked by itself is asked about without a client, or it sees no other one.
      const previewed = await page.evaluate(() =>
        (
          window as unknown as { ADE_PREVIEWED: () => object[] }
        ).ADE_PREVIEWED(),
      );
      expect(previewed.filter((args) => "client" in args)).toEqual([]);

      await start.click();
      await expect.poll(view.changed).toEqual(["agent.start"]);
      const [started] = await view.changes();
      expect(started!.args).toMatchObject({
        role: { key: upperRole.key },
        expect_account_id: added.id,
      });
      expect(started!.args).not.toHaveProperty("client_chosen");
    },
  );

test(
  "A waiting role of a plan with nobody asks from the first and starts the account picked in its card",
  { tag: "@nightly-webkit" },
  async ({ page }, info) => {
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: {
          new: { ...preview(null, "start"), reason: "no_eligible_option" },
          resume: preview(own, "resume"),
        },
        // Of the role's client, usable, and not in the plan.
        accounts: [own, claude],
        roles: [upperRole],
        resolves: true,
      },
      "agents",
    );
    const { row, start } = waitingRow(page, "ru", upperRole);
    const card = row.locator(".saved-role-start");
    const choice = card.getByRole("combobox", {
      name: catalogs.ru.wizard.core.pickAccount,
      exact: true,
    });
    await expect(choice).toBeVisible();
    await expect(start).toHaveCount(0);
    await expect(card).toContainText("среди аккаунтов проекта нет доступного");
    await card.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath("ade-809-outside-plan-ru-390.png"),
    });
    await choice.click();
    await card.getByRole("option", { name: claude.label, exact: true }).click();
    await start.click();
    await expect.poll(view.changed).toEqual(["agent.start"]);
    const [started] = await view.changes();
    expect(started!.args).toMatchObject({
      role: { key: upperRole.key },
      account_id: claude.id,
      client_chosen: true,
    });
    expect(started!.args).not.toHaveProperty("expect_account_id");
  },
);

// ADE-809: the answers come after the role is shown, and both rows grow into cards.
for (const [way, person] of [
  ["common list", "waits"],
  ["common list", "scrolls"],
  // The project's own way to a role, when its page is open already.
  ["palette", "waits"],
] as const)
  test(`A role opened from the ${way} as its rows grow, the person ${person}`, async ({
    page,
  }) => {
    await addLateAnswers(page, planOp);
    const none = { code: "no_account", details: {} };
    await open(
      page,
      "ru",
      800,
      {
        previews: {
          new: { ...preview(null, "start"), reason: "no_eligible_option" },
          resume: preview(own, "resume"),
        },
        accounts: [],
        roles: [upperRole, lowerRole],
        unusable: { claude_code: none, codex: none },
      },
      way === "palette" ? "agents" : way,
    );
    await page.setViewportSize({ width: 800, height: 600 });
    const upper = waitingRow(page, "ru", upperRole);
    const lower = waitingRow(page, "ru", lowerRole);
    if (way === "palette") {
      await expect(lower.start).toBeVisible();
      await page.keyboard.press("Control+K");
      await page.keyboard.type(lowerRole.title);
      await page
        .getByRole("option", { name: new RegExp(`^${lowerRole.title}`) })
        .click();
    } else
      await page
        .locator(`.global-roster a.agent-row[href*="role=${lowerRole.id}"]`)
        .click();
    await expect(lower.start).toBeFocused();
    // Not 1: a scroll to the nearest edge can end a fraction of a pixel short.
    await expect(lower.start).toBeInViewport({ ratio: 0.99 });
    if (person === "scrolls") {
      await page.mouse.move(600, 300);
      await page.mouse.wheel(0, -2000);
    }
    // Nothing above the upper row grows, so its place says whether the page moved.
    const place = async () => Math.round((await upper.row.boundingBox())!.y);
    await expect.poll(async () => (await place()) - (await place())).toBe(0);
    const before = await place();
    // The page keeps the role in view while rows still await their answers, unless told to stop.
    const keeping = page.locator(".roster[data-keeping]");
    await expect.soft(keeping).toHaveCount(person === "waits" ? 1 : 0);

    // The plans answer first, and the cards' own look for an account after them: a row grows
    // once more, below a card that already has the focus.
    await page.evaluate(() => {
      const late = (
        window as unknown as {
          ADE_LATE_ANSWERS: { answer(): void; hold(op: string): void };
        }
      ).ADE_LATE_ANSWERS;
      late.answer();
      late.hold("account.resolve");
    });
    const card = lower.row.locator(".saved-role-start");
    await expect(card).toBeVisible();
    if (person === "waits") await expect(card).toBeFocused();
    await expect.poll(async () => (await place()) - (await place())).toBe(0);
    await releaseAnswers(page);
    const add = (row: Locator) =>
      row.getByRole("button", {
        name: catalogs.ru.wizard.core.setup.add,
        exact: true,
      });
    await expect(add(upper.row)).toBeVisible();
    await expect(add(lower.row)).toBeVisible();
    if (person === "waits") {
      await expect(add(lower.row)).toBeInViewport({ ratio: 1 });
      await expect(lower.row.locator(".saved-role-start")).toBeFocused();
      // And it stops by itself once they have settled.
      await expect(keeping).toHaveCount(0);
    } else {
      // The role went off the screen, and the page was left to the person.
      await expect(add(lower.row)).not.toBeInViewport({ ratio: 1 });
      expect(await place()).toBe(before);
    }
  });

test(
  "A waiting role's card with a list to pick from says there is no room while the plan has somebody",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    // The PM's row asks whatever the plan answers.
    const pm: Common_AdapterRole = { ...upperRole, key: "pm" };
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: {
          new: preview(null, "start"),
          resume: preview(own, "resume"),
        },
        accounts: [own, claude],
        roles: [pm],
        resolves: true,
      },
      "agents",
    );
    const card = waitingRow(page, "ru", pm).row.locator(".saved-role-start");
    await expect(
      card.getByRole("combobox", {
        name: catalogs.ru.wizard.core.pickAccount,
        exact: true,
      }),
    ).toBeVisible();
    await expect(card).toContainText(
      "не запущен: лимит аккаунтов проекта закончился.",
    );
    await expect(card).not.toContainText(view.words.byPlanNone);
    await expect(card).not.toContainText(
      "среди аккаунтов проекта нет доступного",
    );
  },
);

// ADE-946: a press would start nobody before the reset, so it is off, as in the PM's card.
test.describe("a waiting role while every limit is used up", () => {
  test.use({ timezoneId: "UTC" });

  test("@chromium Its start is off until the reset and comes on by itself", async ({
    page,
  }, info) => {
    await page.clock.install({ time: today.now });
    await addLateAnswers(page);
    const view = await open(
      page,
      "ru",
      1440,
      {
        previews: {
          ...byPlan,
          new: { ...preview(null, "start"), retry_at: today.next },
        },
        roles: [upperRole],
      },
      "agents",
    );
    const { row, model, start } = waitingRow(page, "ru", upperRole);
    const why = `В проекте сейчас нет аккаунта с запасом.${startable.ru}`;
    await expect(row).toContainText(why);
    await expect(start).toBeDisabled();
    await expect(start).toHaveAccessibleDescription(why);
    // The button keeps the focus, and a key starts nothing either.
    await start.focus();
    await page.keyboard.press("Enter");
    await expect(row).toContainText(why);
    await shot(page, { path: info.outputPath("ade-946-row-off-ru-1440.png") });

    await answerWith(page, planOp, preview(planned, "start"));
    await page.clock.fastForward(
      Date.parse(today.next) - today.now.getTime() + 60_000,
    );
    await expect(row).toContainText(view.words.newByPlan(planned.label));
    await expect(model).toHaveText("Codex · GPT-5.6");
    await expect(start).toBeEnabled();
    await expect(start).toBeFocused();
    expect(await view.changed()).toEqual([]);
    await start.click();
    await expect.poll(view.changed).toEqual(["agent.start"]);
    expect((await view.changes())[0]!.args).toMatchObject({
      role: { key: upperRole.key },
      expect_account_id: planned.id,
    });
  });
});

for (const width of [390, 1440]) {
  test(`A waiting role pressed as the question of the row above comes starts alone, ${width}`, async ({
    page,
  }, info) => {
    const op = "account.model_options";
    // Only the upper one starts Codex, which has the question.
    const asks: Common_AdapterRole = { ...upperRole, client: "codex" };
    const pressed: Common_AdapterRole = { ...lowerRole, client: "claude_code" };
    await addLateAnswers(page, op);
    const view = await open(
      page,
      "ru",
      width,
      {
        previews: byPlan,
        byRole: { [pressed.id]: claudeByPlan },
        models,
        accounts: everyAccount,
        roles: [asks, pressed],
      },
      "agents",
    );
    await answerWith(page, op, {
      ...models[planned.id]!,
      codex_hooks_question: true,
    });
    const upper = waitingRow(page, "ru", asks);
    const lower = waitingRow(page, "ru", pressed);
    await expect(upper.row).toContainText(view.words.newByPlan(planned.label));
    await expect(lower.row).toContainText(view.words.newByPlan(claude.label));
    await answerIsLate(page);
    const moved = await pressThroughAnswer(page, lower.start, async () => {
      await shot(page, {
        path: info.outputPath(`ade-582-late-question-pressed-ru-${width}.png`),
      });
    });
    expect(moved).toBeLessThan(1);
    await expect(upper.item.locator(".hooks-question")).toBeVisible();
    await expect(page.locator(".hooks-question")).toHaveCount(1);
    await shot(page, {
      path: info.outputPath(`ade-582-late-question-released-ru-${width}.png`),
    });
    await expect.poll(view.changed).toEqual(["agent.start"]);
    expect((await view.changes())[0]!.args).toMatchObject({
      role: { key: pressed.key },
      expect_account_id: claude.id,
    });
  });

  test(`A waiting role pressed as the plan changes asks for what its row showed, ${width}`, async ({
    page,
  }) => {
    await addLateAnswers(page);
    const view = await open(
      page,
      "ru",
      width,
      {
        previews: byPlan,
        accounts: everyAccount,
        refusals: [accountChanged(planned, claude)],
        roles: [upperRole, lowerRole],
      },
      "agents",
    );
    const { row, item, model, start } = waitingRow(page, "ru", lowerRole);
    await expect(row).toContainText(view.words.newByPlan(planned.label));
    await holdAnswers(page, planOp);
    await answerWith(page, planOp, claudeByPlan);
    await publishEvent(page, "account.updated", 2, { account: chosen });
    await answerIsLate(page);
    const moved = await pressThroughAnswer(page, start, async () => {
      await expect(model).toHaveText("Codex · GPT-5.6");
    });
    expect(moved).toBeLessThan(1);
    await expect(item.getByRole("alert")).toContainText(
      view.words.changed(planned.label, claude.label),
    );
    await expect(model).toHaveText("Claude Opus 5.6");
    await start.click();
    await expect.poll(view.changed).toEqual(["agent.start", "agent.start"]);
    expect((await view.changes()).map(({ args }) => args)).toMatchObject([
      { role: { key: lowerRole.key }, expect_account_id: planned.id },
      { role: { key: lowerRole.key }, expect_account_id: claude.id },
    ]);
  });

  test(`A waiting role pressed as the core answers starts nothing before the pause is seen, ${width}`, async ({
    page,
  }, info) => {
    await addLateAnswers(page);
    const view = await open(
      page,
      "ru",
      width,
      { previews: byPlan, roles: [upperRole, lowerRole] },
      "agents",
    );
    const { row, start } = waitingRow(page, "ru", lowerRole);
    await expect(row).toContainText(view.words.newByPlan(planned.label));
    await pressAsPaused(
      page,
      view,
      start,
      row.getByText(catalogs.ru.core.paused.noPlanHere, { exact: true }),
      onPause(preview(null, "start")),
      (name) => info.outputPath(`ade-582-paused-${name}-ru-${width}.png`),
    );
  });

  test(
    `A replacement names the model the plan gives and sends its effort, ${width}`,
    { tag: "@nightly-webkit" },
    async ({ page }, info) => {
      const words = catalogs.ru;
      // The client's own default is another model than the plan's.
      const listed = (of: Common_Account) =>
        modelsOf(of, { id: "gpt-5.5" }, { id: "gpt-5.6" });
      const view = await open(page, "ru", width, {
        previews: byPlan,
        models: { [own.id]: listed(own), [planned.id]: listed(planned) },
      });
      await view.openMenu();
      await view.menu
        .getByRole("button", { name: view.handover.menu, exact: true })
        .click();
      await page
        .getByRole("radio", { name: view.handover.fresh, exact: true })
        .click();
      const list = (name: string) =>
        page.getByRole("combobox", { name, exact: true });
      const account = list(view.handover.account);
      const model = list(words.modelPicker.model);
      const line = page
        .locator(".handover-model")
        .getByText(view.words.planModel("GPT-5.6"), { exact: true });
      await expect(account).toContainText(view.words.byPlan(planned.label));
      // The agent's own model stands in the field, and it is what the press sends.
      await expect(line).toHaveCount(0);
      await model.click();
      await page.getByRole("option").first().click();
      await expect(line).toBeVisible();
      await expect(model).toHaveText(words.modelPicker.default);
      await line.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`ade-582-replacement-ru-${width}.png`),
      });

      // On an account picked by name the client's own default starts.
      await account.click();
      await page.getByRole("option", { name: chosen.label }).click();
      await expect(line).toHaveCount(0);
      await account.click();
      await page
        .getByRole("option", { name: view.words.byPlan(planned.label) })
        .click();
      await expect(line).toBeVisible();
      await list(words.modelPicker.effort).click();
      await page.getByRole("option").nth(1).click();
      await view.submitReplacement();
      await expect.poll(view.relaunches).toHaveLength(1);
      expect((await view.relaunches())[0]).toMatchObject({
        session: "new",
        by_plan: true,
        expect_account_id: planned.id,
        model: null,
        effort: "low",
      });
    },
  );

  // What no width changes runs at one width.
  if (width === 390)
    test(
      `The common list names the client and the model of the project's list, ${width}`,
      { tag: "@nightly-webkit" },
      async ({ page }, info) => {
        const view = await open(
          page,
          "ru",
          width,
          {
            previews: byPlan,
            byRole: { [lowerRole.id]: preview(null, "start") },
            roles: [upperRole, lowerRole],
          },
          "common list",
        );
        const listed = (role: Common_AdapterRole) =>
          page.locator(`.global-roster a.agent-row[data-role="${role.id}"]`);
        const said = [
          [upperRole, "Codex · GPT-5.6"],
          [lowerRole, view.words.planPicks],
        ] as const;
        for (const [role, words] of said)
          await expect(listed(role).locator(".agent-row-model")).toHaveText(
            words,
          );
        await shot(page, {
          path: info.outputPath(`ade-582-common-list-ru-${width}.png`),
        });
        await listed(upperRole).click();
        for (const [role, words] of said)
          await expect(waitingRow(page, "ru", role).model).toHaveText(words);
      },
    );
}

// ADE-605: the line of the next account names the model as the menu under it does. An id without a
// name of its own stays an id.
for (const [id, name] of [
  ["claude-opus-5-6", "Claude Opus 5.6"],
  ["claude-private-1", "claude-private-1"],
] as const)
  test(
    `The next account's line names the model ${id} as the menu does`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const gives = {
        ...claudeByPlan,
        next: { ...claudeByPlan.next!, model: id },
      };
      const view = await open(page, "ru", 1440, {
        previews: { ...byPlan, new: gives },
        accounts: everyAccount,
      });
      const line = page.locator(".account-plan-status p", {
        hasText: catalogs.ru.accounts.plan.next,
      });
      await expect(line).toContainText(`${claude.label} · ${name} · `);
      await expect(line.getByTitle(id, { exact: true })).toHaveText(name);
      await view.openMenu();
      await expect(view.menu.getByText(`${name}.`)).toBeVisible();
    },
  );

// ADE-605: a card of the common list has no column names, so it says in one line what nobody has
// chosen yet. The table says it under the column's name.
const listSizes: [Language, number][] = [
  ["ru", 390],
  ["en", 390],
  ["ru", 1440],
];
for (const [language, width] of listSizes) {
  const live = catalogs[language].team.roster.live;
  const words = catalogs[language].core.launchAccount;
  /** What stands on the screen, and not what the other layout keeps hidden. */
  const onScreen = { useInnerText: true };
  const cells = (page: Page, role: Common_AdapterRole) => {
    const row = page.locator(`.global-roster a[data-role="${role.id}"]`);
    return {
      model: row.locator(".agent-row-model"),
      account: row.locator(".agent-row-account"),
    };
  };
  const expectWhole = async (cell: Locator) =>
    expect(
      await cell.evaluate((node) => node.scrollWidth - node.clientWidth),
    ).toBeLessThanOrEqual(0);

  test(`The common list says once what the plan picks, ${language} ${width}`, async ({
    page,
  }, info) => {
    const chose: Common_AdapterRole = {
      ...upperRole,
      id: "01a254bc-f780-7003-8003-5eed00000605",
      key: "chosen",
      title: "Аналитик",
    };
    await open(
      page,
      language,
      width,
      {
        previews: byPlan,
        byRole: {
          [lowerRole.id]: preview(null, "start"),
          [chose.id]: byChoice.new,
        },
        roles: [upperRole, lowerRole, chose],
      },
      "common list",
    );
    const table = width === 1440;
    // The plan has given the client and the model, and the account is still its to pick.
    const known = cells(page, upperRole);
    await expect(known.model).toHaveText("Codex · GPT-5.6", onScreen);
    await expect(known.account).toHaveText(
      table ? words.planPicks : words.planPicksAccount,
      onScreen,
    );
    // It has given nothing.
    const unpicked = cells(page, lowerRole);
    if (table)
      await expect(unpicked.model).toHaveText(words.planPicks, onScreen);
    else await expect(unpicked.model).toBeHidden();
    await expect(unpicked.account).toHaveText(
      table ? words.planPicks : words.planPicksAll,
      onScreen,
    );
    // The person has chosen this one's account, so the plan does not.
    await expect(cells(page, chose).account).toHaveText(chosen.label, onScreen);
    for (const { account } of [known, unpicked]) await expectWhole(account);
    await shot(page, {
      path: info.outputPath(`ade-605-common-list-${language}-${width}.png`),
    });
  });

  test(`The common list says once that the launch decides after a failed answer, ${language} ${width}`, async ({
    page,
  }) => {
    await open(
      page,
      language,
      width,
      { previews: byPlan, naming: "refuse", roles: [upperRole] },
      "common list",
    );
    const { model, account } = cells(page, upperRole);
    await expect(account).toHaveText(live.accountAtLaunch, onScreen);
    if (width === 1440)
      await expect(model).toHaveText(live.accountAtLaunch, onScreen);
    else await expect(model).toBeHidden();
  });
}

// ADE-946 (accounts.md 3.4): the plan refuses, and one account starts once the person chooses it.
for (const language of ["ru", "en"] as const)
  for (const width of [390, 1200])
    test(
      `A refused start names the account to choose by hand, ${language} ${width}`,
      {
        tag: "@webkit",
        annotation: [
          {
            type: "why-widths",
            description: "the sentence wraps on the phone and is a line beside",
          },
          {
            type: "why-languages",
            description: "the PM reads the frames of both",
          },
        ],
      },
      async ({ page }, info) => {
        const refused = (by_hand: string): Refusal => ({
          code: "no_account",
          details: {
            reason: "no_eligible_option",
            client: "codex",
            retry_at: null,
            by_hand,
            candidates: [
              {
                account_id: planned.id,
                client: "codex",
                reasons: ["vendor_limit_reached"],
              },
            ],
          },
        });
        const unknown = "01a254bc-f780-7999-8000-946000000000";
        await open(
          page,
          language,
          width,
          {
            previews: byPlan,
            refusals: [refused(chosen.id), refused(unknown)],
          },
          "agents",
        );
        const words = catalogs[language];
        const { roleForm, roster } = words.team;
        await page
          .getByRole("button", { name: roster.add, exact: true })
          .click();
        const form = page.getByRole("form", { name: roleForm.title });
        await form
          .getByRole("radio", { name: roleForm.areas.design, exact: true })
          .check();
        const start = form.getByRole("button", {
          name: roster.live.startShort,
          exact: true,
        });
        await start.click();
        const lines = page.getByRole("alert").locator("p");
        const line = words.core.startByHand(chosen.label);
        const none = words.core.launchAccount.chosenClient.noRoom("Codex");
        await expect(lines.first()).toHaveText(none);
        await expect(lines.nth(1)).toHaveText(line);
        await lines.nth(1).scrollIntoViewIfNeeded();
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(`ade-946-by-hand-${language}-${width}.png`),
        });
        // The window does not know the account of the next refusal.
        await start.click();
        await expect(page.getByText(line)).toHaveCount(0);
        await expect(lines.first()).toHaveText(none);
      },
    );

// ADE-560 (pick.md, "An overloaded model"): the provider has no capacity for the model. Each place
// says so with the time of the next try, and none blames an account, its room or its limit.
const sol = "gpt-6.2-sol";
const tryAgain = {
  ru: (day: typeof today) => ` Попробуйте снова ${day.ru}.`,
  en: (day: typeof today) => ` Try again ${day.en}.`,
};

/** `next`: the person named the model, and the press starts it all the same. */
function overloadedPreview(
  next: Common_Account | null,
  choice?: { applies: boolean; reason?: string },
): Preview {
  const shown = preview(next, "start", choice);
  return {
    ...shown,
    next: shown.next && { ...shown.next, model: sol },
    reason: "capacity_block",
    retry_at: today.next,
  };
}
const overloaded: Previews = {
  new: overloadedPreview(null),
  resume: preview(own, "resume"),
};
const refusedModel = ({ next }: typeof today): Refusal => ({
  code: "no_account",
  details: {
    candidates: [own, planned].map(({ id }) => ({
      account_id: id,
      client: "codex",
      model: sol,
      effort: "high",
      reasons: ["capacity_block"],
      until: next,
    })),
    retry_at: next,
  },
});

test.describe("a model without capacity", () => {
  test.use({ timezoneId: "UTC" });
  test.beforeEach(({ page }) => page.clock.setFixedTime(today.now));

  for (const language of ["ru", "en"] as const)
    for (const width of [390, 1440]) {
      const overloadFrame = (info: TestInfo, name: string) =>
        info.outputPath(`ade-560-${name}-${language}-${width}.png`);
      const words = catalogs[language];
      const fits = async (page: Page) =>
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);

      test(`A first start with every model overloaded says when to try again, ${language} ${width}`, async ({
        page,
      }, info) => {
        const view = await open(
          page,
          language,
          width,
          {
            previews: byPlan,
            refusals: [refusedModel(today)],
            after: overloaded,
          },
          "agents",
        );
        const { roleForm, roster } = words.team;
        await page
          .getByRole("button", { name: roster.add, exact: true })
          .click();
        const form = page.getByRole("form", { name: roleForm.title });
        await form
          .getByRole("radio", { name: roleForm.areas.design, exact: true })
          .check();
        const account = form.getByRole("combobox", {
          name: words.terminal.single.account,
          exact: true,
        });
        await expect(account).toContainText(view.words.byPlan(planned.label));
        const start = form.getByRole("button", {
          name: roster.live.startShort,
          exact: true,
        });
        await start.click();
        const refusal = page.getByRole("alert");
        await expect(refusal.locator("p").first()).toHaveText(
          words.core.overloaded.noneFree("GPT-6.2 Sol") +
            tryAgain[language](today),
        );
        // Only a hold is there to be lifted.
        await expect(refusal.getByRole("link")).toHaveCount(0);
        await expect(account).toContainText(view.words.byPlanOverloaded);
        await fits(page);
        await refusal.scrollIntoViewIfNeeded();
        await shot(page, { path: overloadFrame(info, "start-refused") });
        // The field cuts the sentence, and the list has it whole.
        await account.click();
        const item = page.getByRole("option", {
          name: view.words.byPlanOverloaded,
        });
        await expect(item).toBeVisible();
        await shot(page, { path: overloadFrame(info, "plan-item") });
        await item.click();
        // What the plan was asked for a new agent so far, each time it was asked.
        const asked = () =>
          page.evaluate(
            () =>
              (
                window as unknown as {
                  ADE_PREVIEWED: () => { target?: string }[];
                }
              )
                .ADE_PREVIEWED()
                .filter(({ target }) => target === "new_agent").length,
          );
        const before = await asked();
        // Another press asks the plan again and starts nothing. It says why below its button, which
        // is outside the form.
        await start.click();
        // The press also reads the plan's mode again, and that answer asks once more.
        await expect.poll(asked).toBeGreaterThan(before);
        await expect(
          page.getByRole("status").filter({
            hasText:
              view.words.byPlanOverloadedLine() + tryAgain[language](today),
          }),
        ).toBeInViewport();
        expect(await view.changed()).toEqual(["agent.start"]);
      });

      test(`A waiting role with an overloaded model says so before the press, ${language} ${width}`, async ({
        page,
      }, info) => {
        const lead: Common_AdapterRole = {
          ...roles.find((role) => role.id === leadRole)!,
          client: "codex",
          model: sol,
          effort: "high",
        };
        const named = {
          model: sol,
          effort: "high",
          preview: overloadedPreview(planned),
        };
        const view = await open(
          page,
          language,
          width,
          { previews: byPlan, named, roles: [lead] },
          "agents",
        );
        const row = page.locator('.agent-row-waiting[data-role-key="lead"]');
        const said = row.getByText(
          `${words.core.overloaded.named("GPT-6.2 Sol")} ${view.words.newByPlan(planned.label)}`,
          { exact: true },
        );
        await expect(said).toBeVisible();
        expect(
          await said.evaluate(
            (line) =>
              line.scrollWidth <= line.clientWidth + 1 &&
              line.scrollHeight <= line.clientHeight + 1,
          ),
        ).toBe(true);
        await fits(page);
        await row.scrollIntoViewIfNeeded();
        await shot(page, { path: overloadFrame(info, "named-model") });
        await row
          .getByRole("button", {
            name: words.team.roster.live.start(lead.title),
            exact: true,
          })
          .click();
        await expect.poll(view.changed).toEqual(["agent.start"]);
        // The press starts what the row named, on the account it named.
        expect((await view.changes())[0]!.args).toMatchObject({
          role: { key: lead.key },
          client: "codex",
          model: sol,
          effort: "high",
          expect_account_id: planned.id,
        });
      });
    }

  for (const language of ["ru", "en"] as const) {
    const words = catalogs[language];

    test(`A restart with every model overloaded leaves the agent running, ${language}`, async ({
      page,
    }) => {
      const view = await open(page, language, 1440, {
        previews: byPlan,
        refusals: [refusedModel(today)],
      });
      await view.openMenu();
      await view.press(view.role.newSession);
      await expect(page.getByRole("alert").locator("p").first()).toHaveText(
        words.core.overloaded.noneFreeRunning("GPT-6.2 Sol") +
          tryAgain[language](today),
      );
    });

    test(`A next try after midnight has its day, ${language}`, async ({
      page,
    }) => {
      await page.clock.setFixedTime(overMidnight.now);
      const view = await open(page, language, 1440, {
        previews: byPlan,
        refusals: [refusedModel(overMidnight)],
      });
      await view.openMenu();
      await view.press(view.role.newSession);
      await expect(page.getByRole("alert").locator("p").first()).toHaveText(
        words.core.overloaded.noneFreeRunning("GPT-6.2 Sol") +
          tryAgain[language](overMidnight),
      );
    });

    test(`A refused choice says that the plan's model is overloaded, ${language}`, async ({
      page,
    }) => {
      const view = await open(page, language, 1440, {
        previews: {
          ...overloaded,
          new: overloadedPreview(null, { applies: true }),
        },
        refusals: [refusedChoice],
      });
      await view.openMenu();
      await view.press(view.role.newSession);
      await expect(
        page
          .locator(".launch-refusal")
          .getByText(view.words.planOverloaded() + tryAgain[language](today), {
            exact: true,
          }),
      ).toBeVisible();
    });

    test(
      `The plan of a stopped agent names its overloaded model and no reset, ${language}`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        const view = await open(
          page,
          language,
          1440,
          { previews: overloaded },
          "terminals",
          false,
        );
        const status = page
          .locator(".account-plan-status")
          .getByRole("status")
          .filter({ hasText: words.accounts.plan.overloaded });
        await expect(status).toBeVisible();
        await expect(status).not.toContainText(/Сброс|Reset/);
        await view.openMenu();
        await expect(
          view.menu.getByText(
            view.words.byPlanOverloadedLine() + tryAgain[language](today),
          ),
        ).toBeVisible();
      },
    );
  }
});

// ADE-519 (usage.md 2.8): every account of the plan is near its limit, so a start waits for a reset.
// The refusal and the form say so with the time, and a restart leaves the agent running.
const nearLimit: Preview = {
  ...preview(null, "start"),
  reason: "no_room",
  retry_at: today.next,
  slowed_from: {
    account_id: own.id,
    reason: "no_room",
    window: "five_hour",
    used_percent: 98,
    until: today.next,
  },
};
const slowedDown: Previews = { new: nearLimit, resume: nearLimit };
const refusedNearLimit: Refusal = {
  code: "no_account",
  details: {
    reason: "no_eligible_option",
    retry_at: nearLimit.retry_at,
    slowed_from: nearLimit.slowed_from,
    candidates: [own, planned].map(({ id }) => ({
      account_id: id,
      client: "codex",
      model: sol,
      effort: "high",
      reasons: ["no_room"],
    })),
  },
};
/** The page's clock is in UTC, and the words of the catalogues here are not. */
const startable = {
  ru: " Запустить можно будет после 10:25.",
  en: " You can start it after 10:25.",
};

test.describe("accounts that slow down near their limits", () => {
  test.use({ timezoneId: "UTC" });
  test.beforeEach(({ page }) => page.clock.setFixedTime(today.now));

  for (const language of ["ru", "en"] as const)
    for (const width of [390, 1440]) {
      const words = catalogs[language];
      const picture = async (page: Page, info: TestInfo, name: string) => {
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(`ade-519-${name}-${language}-${width}.png`),
        });
      };
      const roleForm = async (page: Page) => {
        const { roleForm: form, roster } = words.team;
        await page
          .getByRole("button", { name: roster.add, exact: true })
          .click();
        const opened = page.getByRole("form", { name: form.title });
        await opened
          .getByRole("radio", { name: form.areas.design, exact: true })
          .check();
        return {
          account: opened.getByRole("combobox", {
            name: words.terminal.single.account,
            exact: true,
          }),
          start: opened.getByRole("button", {
            name: roster.live.startShort,
            exact: true,
          }),
        };
      };

      // What neither a width nor a language changes runs once.
      if (language === "ru" && width === 390)
        test(`A first start near every limit says when it is possible, ${language} ${width}`, async ({
          page,
        }, info) => {
          const scene = {
            previews: byPlan,
            refusals: [refusedNearLimit],
            after: slowedDown,
          };
          const view = await open(page, language, width, scene, "agents");
          const { account, start } = await roleForm(page);
          await expect(account).toContainText(view.words.byPlan(planned.label));
          await start.click();
          const refusal = page.getByRole("alert");
          await expect(refusal.locator("p").first()).toHaveText(
            words.core.slowed.noneFree() + startable[language],
          );
          await expect(account).toContainText(view.words.byPlanNone);
          await refusal.scrollIntoViewIfNeeded();
          await picture(page, info, "start-refused");
        });

      // As with an overloaded model: the list has the short item, and the press starts nothing.
      test(`A press near every limit starts nothing and says why, ${language} ${width}`, async ({
        page,
      }, info) => {
        const scene = { previews: slowedDown };
        const view = await open(page, language, width, scene, "agents");
        const { account, start } = await roleForm(page);
        await expect(account).toContainText(view.words.byPlanNone);
        await start.click();
        const said = page.getByRole("status").filter({
          hasText: view.words.byPlanSlowed() + startable[language],
        });
        await expect(said).toBeInViewport();
        expect(await view.changed()).toEqual([]);
        await picture(page, info, "form");
      });

      if (language === "ru" && width === 390)
        test(`A restart near every limit leaves the agent running, ${language} ${width}`, async ({
          page,
        }, info) => {
          const scene = {
            previews: byPlan,
            refusals: [refusedNearLimit],
            after: slowedDown,
          };
          const view = await open(page, language, width, scene);
          const next = page
            .locator(".account-plan-status p")
            .filter({ hasText: words.accounts.plan.next });
          await expect(next).toHaveCount(1);
          await view.openMenu();
          await view.press(view.role.newSession);
          const refusal = page.getByRole("alert");
          await expect(refusal).toBeVisible();
          // The header asks again, and names no account that could take the agent before then.
          await expect(next).toHaveCount(0);
          await expect(refusal.locator("p").first()).toHaveText(
            words.core.slowed.noneFreeRunning() + startable[language],
          );
          await refusal.scrollIntoViewIfNeeded();
          await picture(page, info, "restart-refused");
        });

      if (language === "ru" && width === 390)
        test(`A stopped agent near every limit says it once, ${language} ${width}`, async ({
          page,
        }, info) => {
          const scene = { previews: slowedDown };
          await open(page, language, width, scene, "terminals", false);
          const line = page.locator("[data-launch-account]");
          await expect(line).toHaveText(
            words.core.launchAccount.byPlanSlowed() + startable[language],
          );
          // The plan's own row about no account would say it again, without the reason. It would
          // stand once the header's own question, of no session, is answered.
          await expect
            .poll(() =>
              page.evaluate(() =>
                (
                  window as unknown as {
                    ADE_PREVIEWED: () => {
                      role_id?: string;
                      session?: string;
                    }[];
                  }
                )
                  .ADE_PREVIEWED()
                  .some(({ role_id, session }) => role_id && !session),
              ),
            )
            .toBe(true);
          await picture(page, info, "stopped");
          const status = page.locator(".account-plan-status");
          await expect(status).toBeAttached();
          await expect(status.locator("p")).toHaveCount(0);
        });
    }

  test(
    "A stopped agent whose chosen account is at its limit still has the reset of the slowed one",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const { choice } = preview(null, "resume", {
        applies: true,
        reason: "vendor_limit_reached",
      });
      const both = { ...nearLimit, choice };
      const scene = { previews: { new: both, resume: both } };
      const view = await open(page, "ru", 1440, scene, "terminals", false);
      await expect(page.locator("[data-launch-account]")).toHaveText(
        view.words.chosenBlocked(chosen.label, view.words.reasons.limit),
      );
      const row = page.locator(".account-plan-status p");
      await expect(row).toHaveCount(1);
      await expect(row).toContainText(catalogs.ru.accounts.plan.noCandidate);
      await expect(row).toContainText("Сброс: 10:25");
    },
  );
});

// ADE-631 (pick.md, "What a refusal says"): the plan has accounts, and none of them can start. The
// window said that the client has no registered account, and the person went to look for one.
const refusedByPlan = (reasons: string[], retry_at?: string): Refusal => ({
  code: "no_account",
  details: {
    reason: "no_eligible_option",
    ...(retry_at ? { retry_at } : {}),
    candidates: [own, planned].map(({ id }) => ({
      account_id: id,
      client: "codex",
      model: sol,
      effort: "high",
      reasons,
    })),
  },
});
const allSpent: Previews = {
  new: { ...preview(null, "start"), retry_at: today.next },
  resume: { ...preview(null, "resume"), retry_at: today.next },
};

test.describe("a plan whose accounts cannot start", () => {
  test.use({ timezoneId: "UTC" });
  test.beforeEach(({ page }) => page.clock.setFixedTime(today.now));

  const startForm = async (page: Page, language: Language) => {
    const { roleForm: form, roster } = catalogs[language].team;
    await page.getByRole("button", { name: roster.add, exact: true }).click();
    const opened = page.getByRole("form", { name: form.title });
    await opened
      .getByRole("radio", { name: form.areas.design, exact: true })
      .check();
    return {
      account: opened.getByRole("combobox", {
        name: catalogs[language].terminal.single.account,
        exact: true,
      }),
      start: opened.getByRole("button", {
        name: roster.live.startShort,
        exact: true,
      }),
    };
  };
  const picture = async (page: Page, info: TestInfo, name: string) => {
    const [seen, width] = await page.evaluate(() => [
      document.documentElement.scrollWidth,
      window.innerWidth,
    ]);
    expect(seen).toBeLessThanOrEqual(width!);
    await shot(page, { path: info.outputPath(`ade-631-${name}.png`) });
  };

  for (const language of ["ru", "en"] as const)
    for (const width of [390, 1440]) {
      const words = catalogs[language].core;
      const at = `${language}-${width}`;
      const spent = refusedByPlan(["vendor_limit_reached"], today.next);
      const noRoomNow = `${language === "ru" ? "В проекте сейчас нет аккаунта с запасом." : "No account of the project has room now."}${startable[language]}`;

      test(`A first start with every limit used says so and when, ${language} ${width}`, async ({
        page,
      }, info) => {
        const scene = {
          previews: byPlan,
          refusals: [spent],
          after: allSpent,
        };
        const view = await open(page, language, width, scene, "agents");
        const { account, start } = await startForm(page, language);
        await expect(account).toContainText(view.words.byPlan(planned.label));
        await start.click();
        const refusal = page.getByRole("alert");
        await expect(refusal.locator("p").first()).toHaveText(
          words.planRefused.limits(false) + startable[language],
        );
        await expect(account).toContainText(view.words.byPlanNone);
        await refusal.scrollIntoViewIfNeeded();
        await picture(page, info, `start-refused-${at}`);

        // The line of a press that starts nothing stands in the same place, as far from the buttons.
        const button = await start.elementHandle();
        const gap = (line: Locator) =>
          line.evaluate(
            (element, above) =>
              Math.round(
                element.getBoundingClientRect().top -
                  above!.getBoundingClientRect().bottom,
              ),
            button,
          );
        const refused = await gap(refusal);
        await start.click();
        const said = page.getByRole("status").filter({ hasText: noRoomNow });
        await expect(said).toBeInViewport();
        expect(refused).toBeGreaterThan(0);
        expect(refused).toBe(await gap(said));
      });

      // What neither a width nor a language changes runs once.
      if (language === "ru" && width === 390)
        test(`A restart with every limit used leaves the agent running, ${language} ${width}`, async ({
          page,
        }, info) => {
          const scene = {
            previews: byPlan,
            refusals: [spent],
            after: allSpent,
          };
          const view = await open(page, language, width, scene);
          const next = page
            .locator(".account-plan-status p")
            .filter({ hasText: catalogs[language].accounts.plan.next });
          await expect(next).toHaveCount(1);
          await view.openMenu();
          await view.press(view.role.newSession);
          const refusal = page.getByRole("alert");
          await expect(refusal.locator("p").first()).toHaveText(
            words.planRefused.limits(true) + startable[language],
          );
          // The header asks again, and names no account that could take the agent before then.
          await expect(next).toHaveCount(0);
          await expect(
            page.getByText(catalogs[language].accounts.plan.checking),
          ).toHaveCount(0);
          await refusal.scrollIntoViewIfNeeded();
          await picture(page, info, `restart-refused-${at}`);
        });

      if (language === "ru" && width === 390)
        test(`A stopped agent with every limit used has the time once, ${language} ${width}`, async ({
          page,
        }, info) => {
          const scene = { previews: allSpent };
          await open(page, language, width, scene, "terminals", false);
          await expect(page.locator("[data-launch-account]")).toHaveText(
            noRoomNow,
          );
          // The plan's own row would stand once the header's question, of no session, is answered.
          await expect
            .poll(() =>
              page.evaluate(() =>
                (
                  window as unknown as {
                    ADE_PREVIEWED: () => {
                      role_id?: string;
                      session?: string;
                    }[];
                  }
                )
                  .ADE_PREVIEWED()
                  .some(({ role_id, session }) => role_id && !session),
              ),
            )
            .toBe(true);
          await picture(page, info, `stopped-${at}`);
          const status = page.locator(".account-plan-status");
          await expect(status).toBeAttached();
          await expect(status.locator("p")).toHaveCount(0);
        });
    }

  const { planRefused, noDefaultAccount } = catalogs.ru.core;
  for (const [name, refusal, line, unplanned] of [
    [
      "sign-in",
      refusedByPlan(["signed_out", "limits_unknown"]),
      planRefused.signIn(false),
      undefined,
    ],
    [
      "no-default",
      {
        code: "no_account",
        details: { client: "codex", reason: "no_default" },
      },
      noDefaultAccount,
      true,
    ],
  ] as const)
    test(`A refused start says what to do, ${name}`, async ({ page }, info) => {
      const scene = {
        previews: byPlan,
        refusals: [refusal],
        ...(unplanned ? { unplanned } : {}),
      };
      await open(page, "ru", 390, scene, "agents");
      const { start } = await startForm(page, "ru");
      await start.click();
      const said = page.getByRole("alert");
      await expect(said.locator("p").first()).toHaveText(line);
      await said.scrollIntoViewIfNeeded();
      await picture(page, info, `${name}-ru-390`);
    });
});

// ADE-620 (pick.md, "A start on a chosen client"): a person picked Claude Code, left the account to
// the plan, and Codex started. The client field says that the plan gives the client until a person
// picks one; the picked client holds, and what cannot start on it is refused by its name.
const noRoomOn = (of: Common_Account): Refusal => ({
  code: "no_account",
  details: {
    client: of.client,
    reason: "no_eligible_option",
    retry_at: today.next,
    candidates: [
      {
        account_id: of.id,
        client: of.client,
        model: "claude-opus-5-6",
        effort: "high",
        reasons: ["vendor_limit_reached"],
      },
    ],
  },
});
const overloadedOn = (of: Common_Account): Refusal => {
  const { code, details } = noRoomOn(of);
  const [row] = details.candidates as object[];
  const candidate = { ...row, reasons: ["capacity_block"], until: today.next };
  return { code, details: { ...details, candidates: [candidate] } };
};
const pastSession = (
  of: Common_Account,
  title: string,
): Terminals_PastSession => ({
  client: of.client,
  session_id: `5eed0620-0000-4000-8000-${of.id.slice(-12)}`,
  account_id: of.id,
  worktree_id: null,
  title,
  last_activity: today.now.toISOString(),
  live: false,
  can_move_to_plan: false,
});

test.describe("a picked client", () => {
  test.use({ timezoneId: "UTC" });
  test.beforeEach(({ page }) => page.clock.setFixedTime(today.now));

  for (const kind of ["new role", "project agent"] as const) {
    const file = kind.replace(" ", "-");
    // The widths between a phone and a desktop differ in the page around the form alone.
    const seen = sizes.filter(
      ([, width]) => kind === "new role" || width === 390 || width === 1440,
    );
    for (const [language, width] of seen)
      test(`The plan gives the client until the person picks one, and the pick holds, ${kind} ${language} ${width}`, async ({
        page,
      }, info) => {
        const words = catalogs[language];
        const { planModel, chosenClient } = words.core.launchAccount;
        const form = await openPlanForm(
          page,
          kind,
          language,
          {
            previews: byPlan,
            byClient: { claude_code: claudeByPlan },
            refusals: [noRoomOn(claude), overloadedOn(claude)],
          },
          width,
        );
        const { view, client, account, lines } = form;
        const frame = async (name: string, shown: Locator) => {
          await shown.scrollIntoViewIfNeeded();
          await shot(page, {
            path: info.outputPath(
              `ade-620-${name}-${file}-${language}-${width}.png`,
            ),
          });
        };
        await expect(client).toHaveText(words.terminal.single.clientByPlan);
        await expect(form.line("Codex", "GPT-5.6")).toBeVisible();
        await frame("by-plan", client);

        await form.pick(client, "Claude Code");
        await expect(lines).toHaveText(planModel("Opus 5.6"));
        // An account of the client and the plan's item again: the client stays.
        await account.click();
        await page
          .getByRole("option", { name: claude.label, exact: true })
          .click();
        await expect(lines).toHaveCount(0);
        await form.pick(account, view.words.byPlan(claude.label));
        await expect(lines).toHaveText(planModel("Opus 5.6"));
        await expect(client).toHaveText("Claude Code");
        await frame("picked", client);

        const refusal = page.getByRole("alert");
        await form.start.click();
        await expect(refusal.locator("p").first()).toHaveText(
          chosenClient.noRoom("Claude Code") + tryAgain[language](today),
        );
        await frame("refused", refusal);
        // The second press asks for the same client. Its refusal names a model of that client.
        await form.start.click();
        await expect(refusal.locator("p").first()).toHaveText(
          words.core.overloaded.noneFree("Claude Opus 5.6") +
            tryAgain[language](today),
        );
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        const asked = await form.asked();
        const same = {
          client: "claude_code",
          client_chosen: true,
          expect_account_id: claude.id,
        };
        expect(asked).toMatchObject([same, same]);
        for (const args of asked) {
          expect(args).not.toHaveProperty("account_id");
          expect(args).not.toHaveProperty("model");
        }
      });

    test(
      `A picked Codex starts Codex though the plan starts Claude Code, ${kind}`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        const form = await openPlanForm(page, kind, "ru", {
          previews: { ...byPlan, new: claudeByPlan },
          byClient: { codex: byPlan.new },
          refusals: refusedOnce,
        });
        await expect(form.line("Claude Code", "Opus 5.6")).toBeVisible();
        await form.pick(form.client, "Codex");
        await expect(form.lines).toHaveText(
          form.view.words.planModel("GPT-5.6"),
        );
        await expect(form.dialogue).toHaveCount(0);
        await form.start.click();
        await expect.poll(form.view.changed).toHaveLength(1);

        // Back on the plan its own client starts, and nobody chose it.
        await form.pick(form.client, ru.terminal.single.clientByPlan);
        await expect(form.line("Claude Code", "Opus 5.6")).toBeVisible();
        await form.start.click();
        await expect.poll(form.view.changed).toHaveLength(2);
        const [picked, given] = await form.asked();
        expect(picked).toMatchObject({
          client: "codex",
          client_chosen: true,
          expect_account_id: planned.id,
        });
        expect(given).toMatchObject({
          client: "claude_code",
          expect_account_id: claude.id,
        });
        expect(given).not.toHaveProperty("client_chosen");
      },
    );

    for (const width of [390, 1440])
      test(`A picked Codex without room starts nothing and says why, ${kind} ${width}`, async ({
        page,
      }, info) => {
        const form = await openPlanForm(
          page,
          kind,
          "ru",
          {
            previews: { ...byPlan, new: claudeByPlan },
            byClient: {
              codex: { ...preview(null, "start"), retry_at: today.next },
            },
          },
          width,
        );
        const { view, start, client } = form;
        const note = form.note(
          view.words.chosenClient.noRoom("Codex") + tryAgain.ru(today),
        );
        await form.pick(client, "Codex");
        await expect(form.account).toContainText(view.words.byPlanNone);
        await expect(note).toHaveCount(0);
        await start.click();
        await expect(note).toBeInViewport();
        await shot(page, {
          path: info.outputPath(`ade-620-no-room-${file}-ru-${width}.png`),
        });
        await start.click();
        await expect(note).toBeInViewport();

        // The reason belongs to the press on Codex, so another pick takes it away.
        await form.pick(client, ru.terminal.single.clientByPlan);
        await expect(form.line("Claude Code", "Opus 5.6")).toBeVisible();
        await form.pick(client, "Codex");
        await expect(form.account).toContainText(view.words.byPlanNone);
        await expect(note).toHaveCount(0);
        expect(await view.changed()).toEqual([]);
      });

    test(
      `Without a picked client every account is offered and brings its own, ${kind}`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        const form = await openPlanForm(page, kind, "ru", {
          previews: byPlan,
          refusals: refusedOnce,
        });
        const { view, client, account, model } = form;
        await expect(form.line("Codex", "GPT-5.6")).toBeVisible();
        await account.click();
        for (const [name, label] of [
          ["Claude Code", claude.label],
          ["Codex", chosen.label],
        ] as const)
          await expect(
            page
              .getByRole("group", { name, exact: true })
              .getByRole("option", { name: label, exact: true }),
          ).toBeVisible();
        await page.getByRole("option", { name: claude.label }).click();
        await expect(client).toHaveText("Claude Code");
        await form.pick(model, "Claude Haiku 5.5");

        // The model was named on Claude Code, and the next account is of Codex.
        await form.pick(account, chosen.label);
        await expect(client).toHaveText("Codex");
        await expect(model).toHaveText(ru.modelPicker.default);
        await form.start.click();
        await expect.poll(view.changed).toHaveLength(1);
        const [args] = await form.asked();
        expect(args).toMatchObject({ client: "codex", account_id: chosen.id });
        expect(args).not.toHaveProperty("client_chosen");
        expect(args).not.toHaveProperty("model");

        await form.pick(account, view.words.byPlan(planned.label));
        await expect(client).toHaveText(ru.terminal.single.clientByPlan);
      },
    );
  }

  test("A picked client that the plan has no model for asks for an account", async ({
    page,
  }) => {
    const form = await openPlanForm(page, "new role", "ru", {
      previews: byPlan,
      also: qwen,
      byClient: {
        qwen_code: {
          ...preview(null, "start"),
          reason: "client_not_in_table",
        },
      },
    });
    const { view, account, start } = form;
    await form.pick(form.client, "Qwen Code");
    await expect(account).toHaveText(view.words.byPlanNoModelFor("Qwen Code"));
    await expect(form.model).toBeDisabled();
    await start.click();
    await expect(
      form.note(view.words.chosenClient.noModelLocked("Qwen Code")),
    ).toBeInViewport();
    expect(await view.changed()).toEqual([]);
  });

  test(
    "The plan's item starts a new session, not the past one of a picked client",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const form = await openPlanForm(page, "project agent", "ru", {
        previews: byPlan,
        byClient: { codex: byPlan.new },
        past: {
          claude_code: [pastSession(claude, "Claude talk")],
          codex: [pastSession(own, "Codex talk")],
        },
      });
      const { client, start } = form;
      const sessions = page.locator(".past-sessions");
      // The form opens on the newest session, which brings its client.
      await expect(sessions).toContainText("Claude talk");
      await expect(client).toHaveText("Claude Code");
      await form.pick(client, "Codex");
      await expect(sessions).toContainText("Codex talk");
      await form.pick(client, ru.terminal.single.clientByPlan);
      await expect(form.line("Codex", "GPT-5.6")).toBeVisible();
      // The sessions of the form's own client are read again by then.
      await expect(start).toBeEnabled();
      await expect(client).toHaveText(ru.terminal.single.clientByPlan);
      await start.click();
      await expect.poll(form.view.changed).toHaveLength(1);
      const [args] = await form.asked();
      expect(args).toMatchObject({
        client: "codex",
        expect_account_id: planned.id,
      });
      expect(args).not.toHaveProperty("resume_past");
      expect(args).not.toHaveProperty("client_chosen");
    },
  );

  test(
    "The way out of a refused account keeps the picked client",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const form = await openPlanForm(page, "project agent", "ru", {
        previews: byPlan,
        byClient: { claude_code: claudeByPlan },
        refusals: [
          {
            ...refusedChoice,
            details: { ...refusedChoice.details, account_id: claude.id },
          },
        ],
      });
      await form.pick(form.client, "Claude Code");
      await expect(form.lines).toHaveText(
        form.view.words.planModel("Opus 5.6"),
      );
      await form.start.click();
      await page
        .locator(".launch-refusal")
        .getByRole("button", {
          name: form.view.words.startByPlan(claude.label),
        })
        .click();
      await expect.poll(form.view.changed).toHaveLength(2);
      expect((await form.asked())[1]).toMatchObject({
        client: "claude_code",
        client_chosen: true,
        by_plan: true,
        expect_account_id: claude.id,
      });
    },
  );
});

// ADE-620 (pick.md, "The client a person chose"): the agent stays on that client until the person
// gives the choice back to the plan, in the menu of the agent's tab or beside its limit.
test.describe("the client a person chose", () => {
  test.use({ timezoneId: "UTC" });
  test.beforeEach(({ page }) => page.clock.setFixedTime(today.now));

  const worker = roles.find(
    (role) => role.id === terminals[0]!.agent!.role_id,
  )!;
  const spent: Common_Account = {
    ...claude,
    limits: {
      source: "claude_usage_command",
      read_at: today.now.toISOString(),
      verdict: "full",
      windows: [
        {
          name: "five_hour",
          used_percent: 100,
          resets_at: today.next,
          window_minutes: 300,
          reached: true,
        },
      ],
    },
  };
  /** The plan has no room, and the account the person chose is the agent's own. */
  const onSpent = (of: Preview): Preview => ({
    ...of,
    choice: { ...of.choice!, account_id: spent.id, client: spent.client },
  });
  /** The agent waits on Claude Code, whose account is at its limit. */
  const waits = (chosen_client?: Common_AccountClient) => ({
    previews: { new: onSpent(noRoom.new), resume: onSpent(noRoom.resume) },
    accounts: [spent, planned],
    planOf: [spent, planned],
    roles: [
      {
        ...worker,
        client: "claude_code" as const,
        control: {
          ...worker.control!,
          launch: null,
          ...(chosen_client ? { chosen_client } : {}),
        },
      },
    ],
    terminal: {
      ...terminals[0]!,
      accounts: [
        {
          client: "claude_code" as const,
          account_id: spent.id,
          resolved_by: "explicit" as const,
        },
      ],
      agent: {
        ...terminals[0]!.agent!,
        client: "claude_code" as const,
        model: "claude-opus-5-6",
        state: "at_limit" as const,
        notes: [],
      },
    },
  });
  /** The setting of the agent, wherever it was opened from. */
  const setting = (page: Page, language: Language) => {
    const { role, single } = catalogs[language].terminal;
    const name = single.client;
    const panel = page.getByRole("dialog", { name, exact: true });
    return {
      panel,
      field: panel.getByRole("combobox", { name, exact: true }),
      atLimit: page
        .locator(".role-tab-limit")
        .getByRole("button", { name: role.changeClient, exact: true }),
    };
  };
  const fits = async (page: Page, width: number) =>
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);

  for (const [language, width] of sizes) {
    const words = catalogs[language].terminal.single;
    const picture = (info: TestInfo, name: string) =>
      info.outputPath(`ade-620-${name}-${language}-${width}.png`);

    test(`The agent's menu gives the client back to the plan, ${language} ${width}`, async ({
      page,
    }, info) => {
      const view = await open(page, language, width, waits("claude_code"));
      const { panel, field } = setting(page, language);
      const item = view.menu.getByRole("button", {
        name: words.client,
        exact: true,
      });
      await view.openMenu();
      await expect(item).toHaveAccessibleDescription("Claude Code");
      await item.scrollIntoViewIfNeeded();
      await shot(page, { path: picture(info, "client-menu") });

      await item.click();
      await expect(field).toBeFocused();
      await expect(field).toHaveText("Claude Code");
      const stays = words.clientStays("Claude Code");
      await expect(panel.getByText(stays, { exact: true })).toBeVisible();
      await expect(field).toHaveAccessibleDescription(stays);
      await fits(page, width);
      await shot(page, { path: picture(info, "client-panel") });

      const pick = async (option: string) => {
        await field.click();
        await page.getByRole("option", { name: option, exact: true }).click();
      };
      await pick(words.clientByPlan);
      await expect(field).toHaveText(words.clientByPlan);
      await expect(panel.getByText(stays, { exact: true })).toHaveCount(0);
      await expect(
        panel.getByText(words.clientFromPlan, { exact: true }),
      ).toBeVisible();
      await expect(field).toHaveAccessibleDescription(words.clientFromPlan);
      await fits(page, width);
      await shot(page, { path: picture(info, "client-by-plan") });
      // A choice given back by mistake is one pick away while the panel is open.
      await pick("Claude Code");
      await expect(panel.getByText(stays, { exact: true })).toBeVisible();
      await pick(words.clientByPlan);
      await expect(field).toHaveText(words.clientByPlan);
      const saved = (client_chosen: boolean) => ({
        op: "role.set_profile",
        args: { role_id: worker.id, client_chosen },
      });
      expect(await view.changes()).toEqual([
        saved(false),
        saved(true),
        saved(false),
      ]);

      await field.press("Escape");
      await expect(panel).toHaveCount(0);
      await view.openMenu();
      await expect(
        view.menu.getByRole("button", { name: view.handover.menu }),
      ).toBeVisible();
      await expect(item).toHaveCount(0);
    });

    test(`The line at a limit opens the setting of the client, ${language} ${width}`, async ({
      page,
    }, info) => {
      await open(page, language, width, waits("claude_code"));
      const { panel, field, atLimit } = setting(page, language);
      await expect(atLimit).toBeVisible();
      await expect(
        page.locator(".role-tab-limit").getByRole("button"),
      ).toHaveText([
        catalogs[language].handover.menu,
        catalogs[language].terminal.role.changeClient,
      ]);
      await fits(page, width);
      await atLimit.scrollIntoViewIfNeeded();
      await shot(page, { path: picture(info, "client-limit") });

      await atLimit.click();
      await expect(field).toBeFocused();
      await expect(atLimit).toHaveAttribute("aria-expanded", "true");
      await field.press("Escape");
      await expect(panel).toHaveCount(0);
      await expect(atLimit).toBeFocused();
      // The plan chooses again: nothing is left to give back beside the limit.
      await atLimit.click();
      await field.click();
      await page
        .getByRole("option", { name: words.clientByPlan, exact: true })
        .click();
      await expect(atLimit).toHaveCount(0);
      await expect(page.locator(".role-tab-limit")).toBeVisible();
    });

    test(`A replacement on another client says that the agent stays on it, ${language} ${width}`, async ({
      page,
    }, info) => {
      const view = await open(
        page,
        language,
        width,
        {
          previews: byPlan,
          byClient: { claude_code: claudeByPlan },
          accounts: [own, planned, claude],
          resolves: true,
        },
        "terminals",
        false,
      );
      await view.openMenu();
      await view.menu
        .getByRole("button", { name: view.handover.menu, exact: true })
        .click();
      const client = page.getByRole("combobox", {
        name: view.handover.client,
        exact: true,
      });
      const stays = page.getByText(words.clientStays("Claude Code"), {
        exact: true,
      });
      await expect(client).toHaveText("Codex");
      await expect(page.locator(".client-stays")).toHaveCount(0);
      await client.click();
      await page.getByRole("option", { name: "Claude Code" }).click();
      await expect(stays).toBeVisible();
      await expect(client).toHaveAccessibleDescription(
        words.clientStays("Claude Code"),
      );
      await expect(
        page.getByRole("combobox", {
          name: view.handover.account,
          exact: true,
        }),
      ).toContainText(view.words.byPlan(claude.label));
      await expect(page.locator("#project-title")).toBeVisible();
      await fits(page, width);
      await stays.scrollIntoViewIfNeeded();
      await shot(page, { path: picture(info, "client-replace") });
      // The agent's own client is no new choice.
      await client.click();
      await page.getByRole("option", { name: "Codex" }).click();
      await expect(page.locator(".client-stays")).toHaveCount(0);
      expect(await view.changed()).toEqual([]);
    });
  }

  test("The replacement's client hint spans the client and account row @webkit", async ({
    page,
  }) => {
    const view = await open(
      page,
      "ru",
      1440,
      {
        previews: byPlan,
        byClient: { claude_code: claudeByPlan },
        accounts: [own, planned, claude],
        resolves: true,
      },
      "terminals",
      false,
    );
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const form = page.locator(".handover-panel");
    const client = form.getByRole("combobox", { name: view.handover.client });
    const account = form.getByRole("combobox", { name: view.handover.account });
    const hint = form.locator(".client-stays");
    await client.click();
    await page
      .getByRole("option", { name: "Claude Code", exact: true })
      .click();
    await expect(hint).toHaveText(
      ru.terminal.single.clientStays("Claude Code"),
    );
    await expect(client).toHaveAccessibleDescription(await hint.innerText());
    const first = (await client.boundingBox())!;
    const last = (await account.boundingBox())!;
    const line = (await hint.boundingBox())!;
    expect(Math.abs(first.y - last.y)).toBeLessThan(2);
    expect(line.y).toBeGreaterThanOrEqual(last.y + last.height);
    expect([Math.round(line.x), Math.round(line.x + line.width)]).toEqual([
      Math.round(first.x),
      Math.round(last.x + last.width),
    ]);
  });

  for (const language of ["ru", "en"] as const)
    test(`On a phone the menu with the setting scrolls to its last item, ${language}`, async ({
      page,
    }, info) => {
      const view = await open(page, language, 390, waits("claude_code"));
      // Too low for the whole menu in either language, wherever it opens.
      await page.setViewportSize({ width: 390, height: 480 });
      await view.openMenu();
      const remove = view.menu.getByRole("button", {
        name: view.role.remove,
        exact: true,
      });
      await expect(
        view.menu.getByRole("button", {
          name: catalogs[language].terminal.single.client,
          exact: true,
        }),
      ).toBeVisible();
      await expect(remove).not.toBeInViewport();
      await view.menu.hover();
      await expect(async () => {
        await page.mouse.wheel(0, 400);
        await expect(remove).toBeInViewport({ ratio: 1, timeout: 1000 });
      }).toPass({ timeout: 10_000 });
      await expect(remove).toBeEnabled();
      await shot(page, {
        path: info.outputPath(`ade-620-client-menu-end-${language}-390.png`),
      });
    });

  // The scenes above have a core without role control, as on macOS and Windows. The choice holds
  // there all the same. With role control the roles come from their own events.
  test("The setting is the same on a core that offers role control", async ({
    page,
  }) => {
    const words = ru.terminal.single;
    const view = await open(page, "ru", 1440, {
      ...waits("claude_code"),
      control: true,
    });
    const { panel, field, atLimit } = setting(page, "ru");
    const item = view.menu.getByRole("button", {
      name: words.client,
      exact: true,
    });
    await expect(atLimit).toBeVisible();
    await view.openMenu();
    await expect(item).toHaveAccessibleDescription("Claude Code");
    await item.click();
    await expect(field).toHaveText("Claude Code");
    await field.click();
    await page
      .getByRole("option", { name: words.clientByPlan, exact: true })
      .click();
    await expect(field).toHaveText(words.clientByPlan);
    await expect(atLimit).toHaveCount(0);
    expect(await view.changes()).toEqual([
      {
        op: "role.set_profile",
        args: { role_id: worker.id, client_chosen: false },
      },
    ]);
    await field.press("Escape");
    await expect(panel).toHaveCount(0);
    await view.openMenu();
    await expect(
      view.menu.getByRole("button", { name: view.handover.menu }),
    ).toBeVisible();
    await expect(item).toHaveCount(0);
  });

  test(
    "The setting comes with the roles and not before them",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await addLateAnswers(page, "role.list");
      await open(page, "ru", 1440, waits("claude_code"));
      const { changeClient } = ru.terminal.role;
      const changeAccount = ru.handover.menu;
      const buttons = page.locator(".role-tab-limit").getByRole("button");
      await answerIsLate(page);
      await expect(buttons).toHaveText([changeAccount]);
      await releaseAnswers(page);
      await expect(buttons).toHaveText([changeAccount, changeClient]);
    },
  );

  for (const [scene, setup] of [
    ["nobody chose the client", waits()],
    [
      "the project has no plan",
      { ...waits("claude_code"), unplanned: true as const },
    ],
  ] as const)
    test(
      `There is no such setting while ${scene}`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        const roles = setup.roles.map((role) => ({
          ...role,
          key: "pm",
          control: { ...role.control!, set: "pm" as const },
          profile: { answer_language: "en" as const },
        }));
        const view = await open(page, "ru", 1440, { ...setup, roles });
        const line = page.locator(".role-tab-limit").getByRole("button");
        await view.openMenu();
        // The role is read by now: the menu says the language saved for it.
        await expect(
          view.menu.getByRole("button", { name: ru.answerLanguage.label }),
        ).toHaveAccessibleDescription(new RegExp(ru.answerLanguage.names.en));
        await expect(line).toHaveText([ru.handover.menu]);
        await expect(
          view.menu.getByRole("button", {
            name: ru.terminal.single.client,
            exact: true,
          }),
        ).toHaveCount(0);
      },
    );

  for (const [kind, width] of [
    ["new role", 390],
    ["new role", 1440],
    ["project agent", 390],
    ["project agent", 1440],
  ] as const)
    test(`A start form says what a picked client holds, ${kind} ${width}`, async ({
      page,
    }, info) => {
      const form = await openPlanForm(
        page,
        kind,
        "ru",
        { previews: byPlan, byClient: { claude_code: claudeByPlan } },
        width,
      );
      const said = page.locator(".client-stays");
      await expect(form.line("Codex", "GPT-5.6")).toBeVisible();
      await expect(said).toHaveCount(0);
      await form.pick(form.client, "Claude Code");
      const stays = ru.terminal.single.clientStays("Claude Code");
      await expect(said).toHaveText(stays);
      await expect(form.client).toHaveAccessibleDescription(stays);
      // Under the client on a phone; under the whole row, as wide as it, where fields share one.
      const [client, account, line] = await Promise.all(
        [form.client, form.account, said].map(
          async (part) => (await part.boundingBox())!,
        ),
      );
      expect(line!.y).toBeGreaterThanOrEqual(client!.y + client!.height);
      if (width === 390) expect(line!.y).toBeLessThan(account!.y);
      else {
        expect(Math.abs(account!.y - client!.y)).toBeLessThan(2);
        expect(line!.y).toBeGreaterThan(account!.y + account!.height);
        expect([
          Math.round(line!.x),
          Math.round(line!.x + line!.width),
        ]).toEqual([
          Math.round(client!.x),
          Math.round(account!.x + account!.width),
        ]);
      }
      // The account that starts is read whole, however narrow its field is.
      await expect(form.account).toHaveText(
        form.view.words.byPlan(claude.label),
      );
      const cut = await form.account
        .locator(".dropdown-value")
        .evaluate((value) => value.scrollWidth - value.clientWidth);
      expect(cut).toBeLessThanOrEqual(0);
      await form.account.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(
          `ade-620-account-whole-${kind.replace(" ", "-")}-ru-${width}.png`,
        ),
      });
      await form.pick(form.client, ru.terminal.single.clientByPlan);
      await expect(said).toHaveCount(0);
    });

  for (const [kind, width] of [
    ["new role", 390],
    ["new role", 1440],
    ["project agent", 390],
    ["project agent", 1440],
  ] as const)
    test(`A start form says that the plan may change the client, ${kind} ${width}`, async ({
      page,
    }, info) => {
      const form = await openPlanForm(
        page,
        kind,
        "ru",
        {
          previews: byPlan,
          byClient: { claude_code: claudeByPlan },
          planOf: [planned, claude],
        },
        width,
      );
      const { single } = ru.terminal;
      const said = page.locator(".client-stays");
      await expect(form.client).toHaveText(single.clientByPlan);
      await expect(said).toHaveText(single.clientFromPlan);
      await expect(form.client).toHaveAccessibleDescription(
        single.clientFromPlan,
      );
      await expect(form.line("Codex", "GPT-5.6")).toBeVisible();
      await fits(page, width);
      await form.client.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(
          `ade-620-from-plan-${kind.replace(" ", "-")}-ru-${width}.png`,
        ),
      });
      await form.pick(form.client, "Claude Code");
      await expect(said).toHaveText(single.clientStays("Claude Code"));
      await form.pick(form.client, single.clientByPlan);
      await expect(said).toHaveText(single.clientFromPlan);
      // The account a person picks gives the client, and the field leaves the plan.
      await form.pick(form.account, chosen.label);
      await expect(form.client).toHaveText("Codex");
      await expect(said).toHaveCount(0);
    });

  // Without a second client, or without moves at a limit, the sentence would not be true.
  for (const [plan, rules] of [
    ["has one client", { planOf: [own, planned] }],
    ["moves nobody", { planOf: [planned, claude], planStays: true as const }],
  ] as const)
    for (const kind of ["new role", "project agent"] as const)
      test(
        `A start form says nothing of another client when the plan ${plan}, ${kind}`,
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          const form = await openPlanForm(page, kind, "ru", {
            previews: byPlan,
            planOf: [...rules.planOf],
            ...("planStays" in rules ? { planStays: rules.planStays } : {}),
          });
          await expect(form.client).toHaveText(ru.terminal.single.clientByPlan);
          await expect(form.line("Codex", "GPT-5.6")).toBeVisible();
          const said = page.locator(".client-stays");
          await expect(said).toHaveCount(0);
          await expect(form.client).toHaveAccessibleDescription("");
          // What a chosen client means depends on whether the plan moves the agent.
          await form.pick(form.client, "Claude Code");
          const { clientStays, clientWaits } = ru.terminal.single;
          await expect(said).toHaveText(
            ("planStays" in rules ? clientWaits : clientStays)("Claude Code"),
          );
        },
      );

  for (const [plan, rules] of [
    ["has one client", { planOf: [spent] }],
    ["moves nobody", { planStays: true as const }],
  ] as const)
    test(
      `The setting says nothing of another client when the plan ${plan}`,
      { tag: "@nightly-webkit" },
      async ({ page }, info) => {
        const words = ru.terminal.single;
        const view = await open(page, "ru", 390, {
          ...waits("claude_code"),
          ...("planOf" in rules ? { planOf: [...rules.planOf] } : rules),
        });
        const { panel, field } = setting(page, "ru");
        await view.openMenu();
        await view.menu
          .getByRole("button", { name: words.client, exact: true })
          .click();
        const { clientStays, clientWaits } = words;
        const said = "planStays" in rules ? clientWaits : clientStays;
        await expect(panel.locator(".client-stays")).toHaveText(
          said("Claude Code"),
        );
        await shot(page, {
          path: info.outputPath(
            `ade-620-client-panel-${plan.replaceAll(" ", "-")}-ru-390.png`,
          ),
        });
        await field.click();
        await page
          .getByRole("option", { name: words.clientByPlan, exact: true })
          .click();
        await expect(field).toHaveText(words.clientByPlan);
        await expect(panel.locator(".client-stays")).toHaveCount(0);
      },
    );

  for (const language of ["ru", "en"] as const)
    test(`A replacement says that the agent waits when the plan moves nobody, ${language}`, async ({
      page,
    }, info) => {
      const view = await open(
        page,
        language,
        390,
        {
          previews: byPlan,
          byClient: { claude_code: claudeByPlan },
          accounts: [own, planned, claude],
          planOf: [own, planned, claude],
          planStays: true,
          resolves: true,
        },
        "terminals",
        false,
      );
      await view.openMenu();
      await view.menu
        .getByRole("button", { name: view.handover.menu, exact: true })
        .click();
      const client = page.getByRole("combobox", {
        name: view.handover.client,
        exact: true,
      });
      await client.click();
      await page.getByRole("option", { name: "Claude Code" }).click();
      const { clientWaits } = catalogs[language].terminal.single;
      const said = page.locator(".client-stays");
      await expect(said).toHaveText(clientWaits("Claude Code"));
      await fits(page, 390);
      await said.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(
          `ade-620-client-replace-waits-${language}-390.png`,
        ),
      });
    });

  test(
    "A client picked for the project's agent stays while the connection goes and comes",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const before = roles.find((role) => role.key === "agent")!;
      const saved = (chosen_client: Common_AccountClient) => ({
        ...before,
        project_id: teamProject.id,
        client: chosen_client,
        control: { ...before.control!, launch: null, chosen_client },
      });
      await addLateAnswers(page);
      const view = await open(
        page,
        "ru",
        1440,
        {
          previews: byPlan,
          byClient: { claude_code: claudeByPlan },
          models,
          accounts: [own, planned, claude],
          project: { ...teamProject, agent_mode: "single" as const },
          roles: [saved("codex")],
          terminal: terminals[1]!,
          refusals: refusedOnce,
          control: true,
        },
        "agents",
      );
      await page.goto(`/?project=${teamProject.id}`);
      const { client, account, open: start } = ru.terminal.single;
      const form = page.locator(".single-agent-start");
      const field = form.getByRole("combobox", { name: client, exact: true });
      const opener = page.getByRole("button", { name: start, exact: true });
      await opener.click();
      await expect(field).toHaveText("Codex");
      // A choice saved elsewhere since. The list read at the start does not have it.
      const newer = saved("claude_code");
      await answerWith(page, "role.list", { roles: [newer] });
      await publishEvent(page, "role.updated", 2, { role: newer });
      await expect(field).toHaveText("Claude Code");
      await field.click();
      await page.getByRole("option", { name: "Codex", exact: true }).click();
      await expect(field).toHaveText("Codex");

      const lost = page.locator('[data-core="failed"]');
      await page.evaluate(() =>
        (window as unknown as { ADE_LINE: (up: boolean) => void }).ADE_LINE(
          false,
        ),
      );
      await expect(lost).toBeVisible();
      await expect(form).toHaveCount(0);
      // One step, so no try of the page's own takes the button away before it.
      await page.evaluate(() => {
        (window as unknown as { ADE_LINE: (up: boolean) => void }).ADE_LINE(
          true,
        );
        document
          .querySelector<HTMLButtonElement>('[data-core="failed"] button')
          ?.click();
      });
      await expect(lost).toHaveCount(0);

      // ADE-670: the form is open by itself, as it was.
      await expect(opener).toHaveAttribute("aria-expanded", "true");
      await expect(field).toHaveText("Codex");
      await expect(
        form.getByRole("combobox", { name: account, exact: true }),
      ).toContainText(view.words.byPlan(planned.label));
      await form.locator('button[type="submit"]').click();
      await expect.poll(view.changed).toEqual(["agent.start"]);
      expect((await view.changes())[0]!.args).toMatchObject({
        client: "codex",
        client_chosen: true,
        expect_account_id: planned.id,
      });
    },
  );

  test("An account that the form no longer offers stays named when the connection is back", async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "chromium", "nothing here depends on the engine");
    await addLateAnswers(page);
    await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        models,
        accounts: [planned, chosen, claude],
        project: { ...teamProject, agent_mode: "single" as const },
        roles: [],
        terminal: terminals[1]!,
        resolves: true,
        control: true,
      },
      "agents",
    );
    await page.goto(`/?project=${teamProject.id}`);
    const { account, open: start } = ru.terminal.single;
    const form = page.locator(".single-agent-start");
    const field = form.getByRole("combobox", { name: account, exact: true });
    const submit = form.locator('button[type="submit"]');
    await page.getByRole("button", { name: start, exact: true }).click();
    await field.click();
    await page.getByRole("option", { name: chosen.label, exact: true }).click();
    await expect(field).toContainText(chosen.label);
    await expect(submit).toBeEnabled();

    const lost = page.locator('[data-core="failed"]');
    await page.evaluate(() =>
      (window as unknown as { ADE_LINE: (up: boolean) => void }).ADE_LINE(
        false,
      ),
    );
    await expect(lost).toBeVisible();
    await expect(form).toHaveCount(0);
    // Meanwhile the project's plan is switched off, and the form is on Claude Code.
    await answerWith(page, "account.plan.get", {
      revision: 2,
      mode: "legacy",
      plan: null,
      roles: [],
      limits: [],
    });
    await page.evaluate(() => {
      (window as unknown as { ADE_LINE: (up: boolean) => void }).ADE_LINE(true);
      document
        .querySelector<HTMLButtonElement>('[data-core="failed"] button')
        ?.click();
    });
    await expect(lost).toHaveCount(0);

    await expect(field).toHaveAccessibleDescription(
      ru.handover.program.clientMismatch("Codex"),
    );
    await expect(field).toContainText(chosen.label);
    await expect(submit).toBeDisabled();
    await field.click();
    await page.getByRole("option", { name: claude.label, exact: true }).click();
    await expect(field).toHaveAccessibleDescription("");
    await expect(submit).toBeEnabled();
  });

  test(
    "The project's agent starts again on the client chosen before",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const before = roles.find((role) => role.key === "agent")!;
      const view = await open(
        page,
        "ru",
        1440,
        {
          previews: byPlan,
          byClient: { claude_code: claudeByPlan },
          models,
          accounts: [own, planned, claude],
          project: { ...teamProject, agent_mode: "single" as const },
          roles: [
            {
              ...before,
              project_id: teamProject.id,
              client: "claude_code",
              control: {
                ...before.control!,
                launch: null,
                chosen_client: "claude_code",
              },
            },
          ],
          terminal: terminals[1]!,
          refusals: refusedOnce,
        },
        "agents",
      );
      await page.goto(`/?project=${teamProject.id}`);
      await page
        .getByRole("button", { name: ru.terminal.single.open, exact: true })
        .click();
      const form = page.locator(".single-agent-start");
      await expect(
        form.getByRole("combobox", {
          name: ru.terminal.single.client,
          exact: true,
        }),
      ).toHaveText("Claude Code");
      await expect(form.locator(".client-stays")).toBeVisible();
      await form.locator('button[type="submit"]').click();
      await expect.poll(view.changed).toEqual(["agent.start"]);
      expect((await view.changes())[0]!.args).toMatchObject({
        client: "claude_code",
        client_chosen: true,
        expect_account_id: claude.id,
      });
    },
  );
});

// ADE-643 (handover.md 5.1): the launch order names one account of a client and never goes on to
// the next. When that one could not start, the client was grey in a replacement, although another
// account of it could take the role.
const free: Common_Account = {
  ...claude,
  kind: "subscription",
  overage: "none",
};
const second: Common_Account = {
  ...free,
  ...account("Claude 2", 7),
  client: "claude_code",
};
const cannotStart = (of: Common_Account, reason: string): Refusal => ({
  code: "account_unusable",
  details: { account_id: of.id, reason },
});
const noDefault: Refusal = {
  code: "no_account",
  details: { client: "claude_code", reason: "no_default" },
};

// Which clients and accounts the form offers is in ui/src/core/replace-target.test.ts. Here is what
// the form does with that, on a phone, where it covers the page.
test.describe("another client in a replacement", () => {
  const width = 390;
  test.use({ timezoneId: "UTC" });
  test.skip(
    ({ browserName }) => browserName !== "chromium",
    "nothing here depends on the engine",
  );

  const replace = async (
    page: Page,
    scene: Omit<Parameters<typeof open>[3], "previews"> &
      Partial<Pick<Setup, "previews">>,
    running = false,
  ) => {
    const view = await open(
      page,
      "ru",
      width,
      { previews: byPlan, resolves: true, ...scene },
      "terminals",
      running,
    );
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const form = page.locator(".handover-panel");
    const list = (name: string) =>
      form.getByRole("combobox", { name, exact: true });
    return {
      view,
      form,
      client: list(view.handover.client),
      account: list(view.handover.account),
      claude: page.getByRole("option", { name: "Claude Code" }),
      submit: form.getByRole("button", {
        name: view.handover.submit,
        exact: true,
      }),
      picture: async (info: TestInfo, name: string) => {
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(`ade-643-${name}-ru-${width}.png`),
        });
      },
    };
  };
  const sent = async (view: Awaited<ReturnType<typeof open>>) => {
    await expect.poll(view.relaunches).toHaveLength(1);
    return (await view.relaunches())[0]!;
  };

  test("The plan's next account takes the role when its first one is used up", async ({
    page,
  }, info) => {
    const spent = cannotStart(free, "vendor_limit_reached");
    const { view, client, account, claude, submit, picture } = await replace(
      page,
      {
        accounts: [own, planned, free, second],
        unusable: { claude_code: spent, [free.id]: spent },
        byClient: {
          claude_code: {
            ...claudeByPlan,
            next: { ...claudeByPlan.next!, account_id: second.id },
          },
        },
      },
    );
    await client.click();
    await expect(claude).toBeEnabled();
    await claude.click();
    await expect(account).toContainText(view.words.byPlan(second.label));
    await expect(submit).toBeEnabled();
    await picture(info, "plan-form");
    await submit.click();
    const args = await sent(view);
    expect(args).toMatchObject({
      session: "new",
      client: "claude_code",
      expect_account_id: second.id,
    });
    expect(args).not.toHaveProperty("account_id");
  });

  // A reset passes without an event of the core, so the open form asks the plan by itself.
  test("A plan without room keeps the button off, and an account that gets room turns it on", async ({
    page,
  }, info) => {
    await page.clock.install({ time: today.now });
    await addLateAnswers(page);
    const spent = cannotStart(free, "vendor_limit_reached");
    const { view, form, client, account, claude, submit, picture } =
      await replace(page, {
        accounts: [own, planned, free],
        unusable: { claude_code: spent, [free.id]: spent },
        byClient: {
          claude_code: { ...preview(null, "start"), retry_at: today.next },
        },
      });
    await client.click();
    await claude.click();
    await expect(account).toContainText(view.words.byPlanNone);
    const why = form.locator(".handover-actions").getByRole("status");
    await expect(why).toHaveText(
      view.words.chosenClient.noRoom("Claude Code") + tryAgain.ru(today),
    );
    await expect(why).toBeInViewport({ ratio: 1 });
    await expect(submit).toBeDisabled();
    await picture(info, "plan-spent");

    await answerWith(page, planOp, claudeByPlan);
    await page.clock.fastForward(60_000);
    await expect(account).toContainText(view.words.byPlan(free.label));
    await expect(why).toHaveCount(0);
    await expect(submit).toBeEnabled();
    expect(await view.changed()).toEqual([]);
    await submit.click();
    expect(await sent(view)).toMatchObject({
      session: "new",
      client: "claude_code",
      expect_account_id: free.id,
    });
  });

  test("Without a plan the only account that can start is named and sent", async ({
    page,
  }) => {
    const { view, client, account, claude, submit } = await replace(page, {
      unplanned: true,
      accounts: [own, free],
      unusable: { claude_code: noDefault },
    });
    await client.click();
    await expect(claude).toBeEnabled();
    await claude.click();
    await expect(account).toHaveText(free.label);
    await submit.click();
    expect(await sent(view)).toMatchObject({
      session: "new",
      client: "claude_code",
      account_id: free.id,
    });
  });

  test("Without a plan the person takes one of two accounts", async ({
    page,
  }, info) => {
    const { view, form, client, account, claude, submit, picture } =
      await replace(page, {
        unplanned: true,
        accounts: [own, free, second],
        unusable: { claude_code: noDefault },
      });
    await client.click();
    await claude.click();
    await expect(account).toHaveText(view.handover.pickAccount);
    await expect(
      form.getByText(view.handover.profile.chooseAccount, { exact: true }),
    ).toBeInViewport();
    await expect(submit).toBeDisabled();
    await picture(info, "two-form");
    await account.click();
    await page.getByRole("option", { name: second.label }).click();
    await expect(account).toContainText(second.label);
    await submit.click();
    expect(await sent(view)).toMatchObject({
      session: "new",
      client: "claude_code",
      account_id: second.id,
    });
  });

  // On a phone the form covers the page: the refusal stood behind it, and the press seemed to do
  // nothing.
  test("A refused replacement says why inside its form", async ({
    page,
  }, info) => {
    const { view, form, submit, picture } = await replace(
      page,
      { previews: byChoice, refusals: [refusedChoice, refusedChoice] },
      true,
    );
    const press = async () => {
      await submit.click();
      await page
        .getByRole("button", {
          name: view.role.confirmYes(view.handover.submit),
          exact: true,
        })
        .click();
    };
    const said = page.getByRole("alert");
    const inForm = form.getByRole("alert");
    await press();
    await expect(inForm).toBeInViewport({ ratio: 1 });
    // The core refused before it stopped anything: the agent works on, and the form says so.
    const line = view.words.refusedRunning(
      chosen.label,
      view.words.reasons.limitUntil(until),
      true,
    );
    await expect(inForm).toContainText(line);
    const bright = form.locator("button.primary");
    await expect(bright).toHaveText([view.words.startByPlan(own.label)]);
    await expect(said).toHaveCount(1);
    const [refusal, button] = [
      (await inForm.boundingBox())!,
      (await submit.boundingBox())!,
    ];
    expect(refusal.y + refusal.height).toBeLessThanOrEqual(button.y);
    await picture(info, "refused-form");

    // The way out it offers leads to the form's own field, and the refusal goes.
    await inForm
      .getByRole("button", { name: view.words.chooseAnother, exact: true })
      .click();
    await expect(said).toHaveCount(0);
    await expect(form).toBeVisible();
    await expect(bright).toHaveText([view.handover.submit]);

    // Once the form is closed the page says it.
    await press();
    await expect(inForm).toBeInViewport({ ratio: 1 });
    await form
      .getByRole("button", { name: view.role.cancel, exact: true })
      .click();
    await expect(form).toHaveCount(0);
    await expect(said).toHaveCount(1);
    await expect(said).toContainText(line);
    expect(await view.changed()).toEqual(["agent.relaunch", "agent.relaunch"]);
  });

  test("A refusal known before the press of a new session stands in the form", async ({
    page,
  }) => {
    const { view, form, submit } = await replace(page, {
      previews: choiceFull,
    });
    await form
      .getByRole("radio", { name: view.handover.fresh, exact: true })
      .click();
    await submit.click();
    await expect(form.getByRole("alert")).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole("alert")).toHaveCount(1);
    expect(await view.changed()).toEqual([]);
  });
});

/** The names of Claude Code's documentation, with something to refresh or nothing. */
const documented = (refreshable: boolean): Result<"account.model_options"> => ({
  default_model: null,
  models: ["opus", "sonnet", "haiku", "fable"].map((id) => ({
    id,
    output_micros_per_mtok: null,
    efforts: null,
  })),
  efforts: [],
  catalog: {
    account_id: claude.id,
    account_kind: "subscription",
    source: "documented",
    fetched_at: null,
    stale_at: null,
    published_on: null,
    refreshable,
    status: refreshable ? "stale" : "ready",
    error: null,
  },
});

/** The options of an open list that stand whole on the screen. */
function wholeRows(box: Element): number {
  const shown = box.getBoundingClientRect();
  const bottom = Math.min(shown.bottom, window.innerHeight);
  return [...box.querySelectorAll('[role="option"]')].filter((row) => {
    const place = row.getBoundingClientRect();
    return place.top >= shown.top && place.bottom <= bottom;
  }).length;
}

/** The model list of a new role's form, open in the smallest window or on a phone. */
async function openSmallList(
  page: Page,
  language: Language,
  options: Result<"account.model_options">,
  width: 1440 | 800 | 390 = 800,
) {
  const form = await openPlanForm(
    page,
    "new role",
    language,
    {
      previews: { new: claudeByPlan, resume: claudeByPlan },
      models: { ...models, [claude.id]: options },
    },
    width,
  );
  const height = { 1440: 900, 800: 600, 390: 844 }[width];
  await page.setViewportSize({ width, height });
  // The plan's own item names the account too and stands above it.
  await form.account.click();
  await page.getByRole("option", { name: claude.label }).last().click();
  await expect(form.model).toBeEnabled();
  await form.model.click();
  const list = page.getByRole("listbox", {
    name: catalogs[language].modelPicker.model,
    exact: true,
  });
  await expect(list).toBeVisible();
  return list;
}

/**
 * Presses «Обновить», which brings nothing, and says how far the button went
 * when the sentence came. The sentence is whole and said once.
 */
async function refused(page: Page, language: Language) {
  const words = catalogs[language].modelPicker;
  const refresh = page.getByRole("button", {
    name: words.refresh,
    exact: true,
  });
  await expect(refresh).toBeInViewport({ ratio: 1 });
  const failed = page.locator(".model-catalog-unrefreshed[data-said]");
  // The refresh on opening says nothing on the screen.
  await expect(failed).toHaveCount(0);
  const before = (await refresh.boundingBox())!;
  await refresh.click();
  await expect(failed).toHaveText(words.refreshFailed);
  await expect(failed).toBeInViewport({ ratio: 1 });
  expect(
    await failed.evaluate(
      (line) =>
        line.scrollWidth <= line.clientWidth &&
        line.scrollHeight <= line.clientHeight,
    ),
    "the sentence is not cut",
  ).toBe(true);
  await expect(page.getByText(words.refreshFailed)).toHaveCount(1);
  const after = (await refresh.boundingBox())!;
  return Math.hypot(after.x - before.x, after.y - before.y);
}

for (const language of ["ru", "en"] as const)
  for (const refreshable of [true, false])
    test(`At the smallest window three models stand whole under the documented names, ${refreshable ? "with" : "without"} a refresh, ${language}`, async ({
      page,
    }) => {
      const words = catalogs[language].modelPicker;
      const list = await openSmallList(page, language, documented(refreshable));
      await expect
        .poll(() => list.evaluate(wholeRows))
        .toBeGreaterThanOrEqual(3);
      // The sentence scrolls with the list; the button stays under it.
      await expect(list.getByText(words.documented)).toBeAttached();
      const refresh = page.getByRole("button", {
        name: words.refresh,
        exact: true,
      });
      if (refreshable) await expect(refresh).toBeInViewport({ ratio: 1 });
      else await expect(refresh).toHaveCount(0);
      await list.evaluate((box) => (box.scrollTop = box.scrollHeight));
      await expect(list.getByText(words.documented)).toBeInViewport({
        ratio: 1,
      });
    });

/** A list that Claude Code gave `age` milliseconds ago, whose default row takes two lines. */
const kept = (age: number): Result<"account.model_options"> => ({
  ...documented(true),
  default_model: "claude-opus-5-6",
  models: (
    [
      ["opus", "claude-opus-5-6"],
      ["sonnet", "claude-sonnet-5-6"],
      ["haiku", "claude-haiku-5-5"],
      ["fable", "claude-fable-5-2"],
    ] as const
  ).map(([id, resolved_id]) => ({
    id,
    resolved_id,
    output_micros_per_mtok: null,
    efforts: null,
  })),
  catalog: {
    ...documented(true).catalog!,
    source: "vendor_client",
    fetched_at: new Date(Date.now() - age).toISOString(),
  },
});

const HELD = [
  ["the documented names", () => documented(true)],
  ["a list read today", () => kept(60_000)],
  ["a list read on another day", () => kept(30 * 3_600_000)],
] as const;

for (const language of ["ru", "en"] as const)
  for (const [held, options] of HELD)
    for (const width of [800, 390] as const)
      test(`A refused refresh is said beside the button, which stays, over ${held} at ${width}, ${language}`, async ({
        page,
      }) => {
        const list = await openSmallList(page, language, options(), width);
        // Under a listed default, two lines high, the smallest window shows two
        // rows whole and ends in the middle of the next (ADE-884).
        const whole = width === 800 && held !== "the documented names" ? 2 : 3;
        await expect
          .poll(() => list.evaluate(wholeRows))
          .toBeGreaterThanOrEqual(whole);
        expect(await refused(page, language), "in the open menu").toBeLessThan(
          1,
        );
        await expect
          .poll(() => list.evaluate(wholeRows))
          .toBeGreaterThanOrEqual(whole);
        // The footer with the sentence and the chosen row are whole.
        await expect(page.locator(".model-catalog-footer")).toBeInViewport({
          ratio: 1,
        });
        expect(
          await list.evaluate(
            standsWhole,
            '[role="option"][aria-selected="true"]',
          ),
        ).toBe(true);
        // Above its field the whole list stands at this size (ADE-878).
        if (width === 800) {
          await expect(list.getByRole("option")).toHaveCount(6);
          await expect.poll(() => list.evaluate(wholeRows)).toBe(6);
        }
        await page.keyboard.press("Escape");
        await expect(list).toBeHidden();
        await expect(
          page.locator(".model-catalog-unrefreshed[data-said]"),
        ).toBeVisible();
      });

for (const language of ["ru", "en"] as const)
  for (const [held, options] of HELD)
    for (const width of [800, 390] as const)
      test(`A refused refresh under the closed field leaves its button in place, over ${held} at ${width}, ${language}`, async ({
        page,
      }) => {
        const list = await openSmallList(page, language, options(), width);
        await expect(
          page.getByRole("button", {
            name: catalogs[language].modelPicker.refresh,
            exact: true,
          }),
        ).toBeVisible();
        await page.keyboard.press("Escape");
        await expect(list).toBeHidden();
        // Room below the button for what comes under it.
        await page
          .getByRole("button", {
            name: catalogs[language].modelPicker.refresh,
            exact: true,
          })
          .evaluate((button) => button.scrollIntoView({ block: "center" }));
        expect(await refused(page, language)).toBeLessThan(1);
      });

/** A list with more rows than its menu has room for. */
const long = (): Result<"account.model_options"> => {
  const list = kept(60_000);
  const older = ["claude-opus-5-5", "claude-opus-5", "claude-sonnet-5-5"];
  return {
    ...list,
    models: [
      ...list.models,
      ...older.map((id) => ({
        id,
        resolved_id: id,
        output_micros_per_mtok: null,
        efforts: null,
      })),
    ],
  };
};

/** How much of the row on the lower edge of the list is seen, from 0 to 1. */
function shareOnEdge(box: Element): number {
  const edge =
    box.getBoundingClientRect().top + box.clientTop + box.clientHeight;
  for (const row of box.querySelectorAll('[role="option"]')) {
    const place = row.getBoundingClientRect();
    if (place.top < edge && place.bottom > edge)
      return (edge - place.top) / place.height;
  }
  return 0;
}

/** Whether the row of `selector` stands whole inside the list. */
function standsWhole(box: Element, selector: string): boolean {
  const shown = box.getBoundingClientRect();
  const place = box.querySelector(selector)!.getBoundingClientRect();
  return place.top >= shown.top - 1 && place.bottom <= shown.bottom + 1;
}

async function endsMidRow(list: Locator) {
  await expect
    .poll(async () => {
      const share = await list.evaluate(shareOnEdge);
      return share > 0.33 && share < 0.67 ? "mid row" : share;
    })
    .toBe("mid row");
}

for (const width of [800, 1440] as const)
  test(
    `A model list with rows below ends in the middle of one at ${width}`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "the window's height bounds the menu at 800, its own cap at 1440",
      },
    },
    async ({ page }) => {
      const list = await openSmallList(page, "ru", long(), width);
      await endsMidRow(list);
      await expect(list).toBeInViewport({ ratio: 1 });
      await list.evaluate((box) => (box.scrollTop = box.scrollHeight));
      expect(
        await list.evaluate(standsWhole, '[role="option"]:last-of-type'),
      ).toBe(true);
    },
  );

test(
  "A model list is cut when rows come while it is open, and not before",
  { tag: "@webkit" },
  async ({ page }) => {
    const rows = long();
    const one = { ...rows, models: rows.models.slice(0, 1) };
    const list = await openSmallList(page, "ru", one);
    // The default, the one model and «Другая модель…», with no limit of its own.
    await expect(list.getByRole("option")).toHaveCount(3);
    expect(await list.evaluate((box) => box.style.maxBlockSize)).toBe("");
    // The page's next look at the list, and the press below, bring them all.
    await answerWith(page, "account.model_options", rows);
    await answerWith(page, "account.model_options_refresh", rows);
    await expect(list.getByRole("option")).toHaveCount(9);
    await endsMidRow(list);
    // A refresh that brings nothing adds a sentence under the list.
    await refused(page, "ru");
    await endsMidRow(list);
  },
);

test(
  "The chosen model and each row the keys mark stand whole in a cut list",
  { tag: "@webkit" },
  async ({ page }) => {
    const list = await openSmallList(page, "ru", long());
    // The keyboard stays on the field, which `press` focuses.
    const field = page.getByRole("combobox", {
      name: catalogs.ru.modelPicker.model,
      exact: true,
    });
    for (let row = 0; row < 4; row += 1) await field.press("ArrowDown");
    await field.press("Enter");
    await expect(list).toBeHidden();
    await field.press("Enter");
    const chosen = '[role="option"][aria-selected="true"]';
    await expect.poll(() => list.evaluate(standsWhole, chosen)).toBe(true);
    await endsMidRow(list);
    const marked = '[role="option"][data-active]';
    for (const key of ["ArrowDown", "ArrowUp"])
      for (let row = 0; row < 9; row += 1) {
        await field.press(key);
        expect(await list.evaluate(standsWhole, marked)).toBe(true);
      }
  },
);

/** The first row that stands whole in the list, and where. */
function firstWhole(box: Element) {
  const { top, bottom } = box.getBoundingClientRect();
  const row = [...box.querySelectorAll('[role="option"]')].find((option) => {
    const place = option.getBoundingClientRect();
    return place.top >= top - 1 && place.bottom <= bottom + 1;
  })!;
  return {
    name: row.textContent,
    at: Math.round(row.getBoundingClientRect().top - top),
  };
}

/** Waits out the frames in which an open list takes its new rows and room. */
const framesPassed = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((done) => {
        let frames = 8;
        const next = () =>
          frames-- ? requestAnimationFrame(next) : void done();
        next();
      }),
  );

test(
  "A refresh leaves a scrolled model list where the person looks",
  {
    annotation: {
      type: "why-engines",
      description: "each engine moves a scrolled list its own way",
    },
  },
  async ({ page }) => {
    const rows = long();
    const list = await openSmallList(page, "ru", rows);
    await endsMidRow(list);
    // The marked row, the default, goes out of sight above.
    await list.evaluate((box) => (box.scrollTop = 120));
    await framesPassed(page);
    const place = await list.evaluate(firstWhole);
    // New rows above the place, and a default row of one line.
    const model = { ...rows.models[0]!, id: "claude-opus-4-8" };
    const more = {
      ...rows,
      default_model: null,
      models: [{ ...model, resolved_id: model.id }, ...rows.models],
    };
    await answerWith(page, "account.model_options", more);
    await expect(list.getByRole("option")).toHaveCount(10);
    await framesPassed(page);
    expect(await list.evaluate(firstWhole)).toEqual(place);
    // A refresh that is refused adds its sentence, which takes the list's room.
    await answerWith(page, "account.model_options_refresh", more);
    await refused(page, "ru");
    await framesPassed(page);
    expect(await list.evaluate(firstWhole)).toEqual(place);
  },
);

const modelField = (page: Page) =>
  page.getByRole("combobox", {
    name: catalogs.ru.modelPicker.model,
    exact: true,
  });

/** Whether the open list stands above its field or under it. */
async function sideOf(page: Page, list: Locator) {
  const field = (await modelField(page).boundingBox())!;
  const rows = (await list.boundingBox())!;
  if (rows.y + rows.height <= field.y + 0.5) return "above";
  return rows.y >= field.y + field.height - 0.5 ? "under" : "over the field";
}

test("A model menu that does not fit under its field opens above it, under the project's heading @webkit", async ({
  page,
}) => {
  const list = await openSmallList(page, "ru", long());
  await expect.poll(() => sideOf(page, list)).toBe("above");
  // The heading stuck at the top stays whole.
  const heading = (await page.locator(".project-head-main").boundingBox())!;
  expect((await list.boundingBox())!.y).toBeGreaterThanOrEqual(
    heading.y + heading.height,
  );
  await endsMidRow(list);
  await expect(
    page.getByRole("button", {
      name: catalogs.ru.modelPicker.refresh,
      exact: true,
    }),
  ).toBeInViewport({ ratio: 1 });
});

/** Scrolls what the model field stands in by `by` pixels. */
const scrollForm = (page: Page, by: number) =>
  modelField(page).evaluate((field, distance) => {
    let node = field.parentElement;
    while (
      node &&
      !(
        /auto|scroll/.test(getComputedStyle(node).overflowY) &&
        node.scrollHeight > node.clientHeight
      )
    )
      node = node.parentElement;
    (node ?? document.scrollingElement!).scrollTop += distance;
  }, by);

/** The model field's top and the lower edge of the heading stuck over it. */
const underHeading = async (page: Page) => {
  const field = (await modelField(page).boundingBox())!;
  const heading = (await page.locator(".project-head-main").boundingBox())!;
  return { field, heading: heading.y + heading.height };
};

test("A model menu keeps the side it opened on @webkit", async ({ page }) => {
  const list = await openSmallList(page, "ru", long());
  await expect.poll(() => sideOf(page, list)).toBe("above");
  // The form scrolls until there is more room under the field than over it.
  await scrollForm(page, 100);
  await framesPassed(page);
  const at = await underHeading(page);
  expect(600 - at.field.y - at.field.height).toBeGreaterThan(
    at.field.y - at.heading,
  );
  expect(await sideOf(page, list)).toBe("above");
  // Nor do new rows and the sentence of a refused refresh turn it over.
  const rows = long();
  await answerWith(page, "account.model_options_refresh", {
    ...rows,
    models: rows.models.slice(1),
  });
  await refused(page, "ru");
  await framesPassed(page);
  expect(await sideOf(page, list)).toBe("above");
  // The field goes behind the heading: nothing of the list is drawn over it.
  const behind = at.field.y - at.heading + 10;
  await scrollForm(page, behind);
  await expect
    .poll(async () => {
      const now = await underHeading(page);
      return now.field.y < now.heading;
    })
    .toBe(true);
  await expect(list).toBeHidden();
  // A key chooses no row that nobody sees: it brings the field back.
  await modelField(page).press("Enter");
  await expect(list).toBeVisible();
  expect(await sideOf(page, list)).toBe("above");
  // Behind the heading again, and back in small steps: the list is not drawn
  // until a whole row fits under the heading.
  const now = await underHeading(page);
  await scrollForm(page, now.field.y - now.heading + 10);
  await expect(list).toBeHidden();
  for (let step = 0; step < 32; step += 1) {
    await scrollForm(page, -6);
    await framesPassed(page);
    if (!(await list.isVisible())) continue;
    expect(await sideOf(page, list)).toBe("above");
    expect(await list.evaluate(wholeRows)).toBeGreaterThanOrEqual(1);
    expect((await list.boundingBox())!.y).toBeGreaterThanOrEqual(
      (await underHeading(page)).heading,
    );
  }
  await expect(list).toBeVisible();
  await endsMidRow(list);
});

test("Something fixed in the middle of the way takes no room from a model list above its field @webkit", async ({
  page,
}) => {
  const list = await openSmallList(page, "ru", long());
  await expect.poll(() => sideOf(page, list)).toBe("above");
  await framesPassed(page);
  const before = await list.boundingBox();
  const at = await underHeading(page);
  await page.evaluate(
    ([left, top]) => {
      const note = document.body.appendChild(document.createElement("div"));
      note.style.cssText = `position:fixed;left:${left}px;top:${top}px;width:200px;height:20px;z-index:50`;
      window.dispatchEvent(new Event("resize"));
    },
    [at.field.x, at.heading + 60],
  );
  await framesPassed(page);
  expect(await list.boundingBox()).toEqual(before);
});

test("A model menu that fits under its field opens there @webkit", async ({
  page,
}) => {
  const rows = long();
  const list = await openSmallList(
    page,
    "ru",
    { ...rows, models: rows.models.slice(0, 1) },
    1440,
  );
  await framesPassed(page);
  expect(await sideOf(page, list)).toBe("under");
});

test("A short model menu opens above without moving a field near the scroll limit @webkit", async ({
  page,
}) => {
  const rows = long();
  const form = await openPlanForm(
    page,
    "new role",
    "ru",
    {
      previews: { new: claudeByPlan, resume: claudeByPlan },
      models: {
        ...models,
        [claude.id]: { ...rows, models: rows.models.slice(0, 1) },
      },
    },
    800,
  );
  await page.setViewportSize({ width: 800, height: 600 });
  await form.account.click();
  await page.getByRole("option", { name: claude.label }).last().click();
  await expect(form.model).toBeEnabled();
  const spare = await form.model.evaluate((field) => {
    const pane = field.closest<HTMLElement>(".pane")!;
    pane.scrollTop = pane.scrollHeight;
    const end = pane.scrollTop;
    pane.scrollTop = end - 16;
    // Place the field next to the lower edge with only 16 px of scroll left.
    const dropdown = field.closest<HTMLElement>(".dropdown")!;
    dropdown.style.top = `${Math.min(pane.getBoundingClientRect().bottom, innerHeight) - field.getBoundingClientRect().bottom - 32}px`;
    field.focus({ preventScroll: true });
    return end - pane.scrollTop;
  });
  expect(spare).toBeCloseTo(16, 0);
  await expect(form.model).toBeInViewport({ ratio: 1 });
  const field = (await form.model.boundingBox())!;
  await form.model.press("Enter");
  const list = page.getByRole("listbox", {
    name: catalogs.ru.modelPicker.model,
  });
  await expect(list).toBeVisible();
  await framesPassed(page);
  expect(await sideOf(page, list)).toBe("above");
  expect((await form.model.boundingBox())!.y).toBeCloseTo(field.y, 0);
});

test("On a phone the footer under a menu above its field stays where it stood, no wider than the list and clear of the next field @webkit", async ({
  page,
}) => {
  // With efforts, so that «Усилие» is the label under the footer.
  const rows = long();
  const efforts = rows.models.map((model) => ({
    ...model,
    efforts: ["low", "high"],
  }));
  const list = await openSmallList(
    page,
    "ru",
    { ...rows, models: efforts },
    390,
  );
  await expect.poll(() => sideOf(page, list)).toBe("above");
  await framesPassed(page);
  const refresh = page.getByRole("button", {
    name: catalogs.ru.modelPicker.refresh,
    exact: true,
  });
  /** How far under the field the button stands. */
  const drop = async () =>
    Math.round(
      (await refresh.boundingBox())!.y -
        (await modelField(page).boundingBox())!.y,
    );
  const open = await drop();
  const plate = page.locator(".dropdown[data-up] .dropdown-popup");
  await expect(plate).toHaveCSS("box-shadow", "none");
  const box = (await plate.boundingBox())!;
  expect(box.width).toBeLessThanOrEqual(
    (await list.boundingBox())!.width + 0.5,
  );
  const next = page
    .getByText(catalogs.ru.modelPicker.effort, { exact: true })
    .filter({ visible: true });
  expect(box.y + box.height).toBeLessThanOrEqual((await next.boundingBox())!.y);
  await modelField(page).press("Escape");
  await expect(list).toBeHidden();
  expect(await drop()).toBe(open);
});

function resolvedLaunch(
  account: Common_Account,
  resolved_by: Result<"account.resolve">["binding"]["resolved_by"],
): Result<"account.resolve"> {
  return {
    account,
    binding: { client: account.client, account_id: account.id, resolved_by },
  };
}

test(
  "ADE-1021 the launch-order account shows its saved quota in the single-agent form",
  { tag: "@webkit" },
  async ({ page }) => {
    const next: Common_Account = {
      ...claude,
      kind: "subscription",
      sign_in: { ...claude.sign_in, method: "claude.ai", state: "signed_in" },
      limits: {
        source: "claude_usage_control",
        verdict: "room",
        read_at: new Date().toISOString(),
        windows: [
          {
            name: "seven_day",
            used_percent: 10,
            resets_at: null,
            window_minutes: 10_080,
            reached: false,
          },
        ],
      },
    };
    await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        unplanned: true,
        resolves: true,
        control: true,
        project: { ...teamProject, agent_mode: "single" },
        accounts: [next],
        roles: [],
        terminal: terminals[1]!,
      },
      "agents",
    );
    await page.goto(`/?project=${teamProject.id}`);
    const text = ru.terminal.single;
    await page.getByRole("button", { name: text.open, exact: true }).click();
    const form = page.locator(".single-agent-start");
    const client = form.getByRole("combobox", {
      name: text.client,
      exact: true,
    });
    await client.click();
    await page
      .getByRole("option", { name: "Claude Code", exact: true })
      .click();
    const field = form.getByRole("combobox", {
      name: text.account,
      exact: true,
    });
    const label = text.launchOrderAccount(next.label);
    const quota = `Сейчас: ${next.label}, осталось 90 % недели`;
    await expect(field).toHaveText(label);
    await expect(field).toHaveAccessibleDescription(quota);
    await field.click();
    const option = page.getByRole("option", { name: label, exact: true });
    await expect(option).toHaveAccessibleDescription(quota);
  },
);

const legacyKey: Common_Account = {
  ...planned,
  kind: "api_key",
  label: "Key for project work",
};
const legacyIncluded: Common_Account = {
  ...own,
  overage: "none",
  sign_in: { ...own.sign_in, method: "chatgpt" },
};

function legacyStopped(resumable: boolean) {
  const source = terminals[0]!;
  const agent = source.agent!;
  return {
    ...source,
    state: "exited",
    title: "Saved worker",
    accounts: [resolvedLaunch(own, "client_default").binding],
    agent: {
      ...agent,
      client: "codex",
      notes: [],
      session: {
        ...agent.session,
        client: "codex",
        resumable,
        verification: resumable ? "verified" : "unverified",
      },
    },
  } satisfies Common_Terminal;
}

function savedLegacyRole(terminal: Common_Terminal) {
  return {
    ...roles.find(({ id }) => id === terminal.agent!.role_id)!,
    client: "codex",
    model: "gpt-5.6",
    title: terminal.title,
  } satisfies Common_AdapterRole;
}

const stoppedCardChargeCoverage = {
  type: "why-engines",
  description:
    "The stopped card, pointer target and keyboard focus need to agree in both engines.",
};

function stoppedCardActions(page: Page) {
  const card = page.locator(".role-view-terminal .stopped-role");
  return {
    start: card.getByRole("button", {
      name: ru.terminal.role.start,
      exact: true,
    }),
    output: card.getByRole("button", {
      name: ru.terminal.transcript.show,
      exact: true,
    }),
    accountLine: page.locator(".project-terminals [data-launch-account]"),
    cost: page.locator(".project-terminals .role-launch-cost"),
  };
}

function stoppedButtonBox(button: Locator) {
  return button.evaluate((element: HTMLButtonElement) => {
    const bounds = element.getBoundingClientRect();
    // The press animation scales the button about its centre without moving its layout box.
    return {
      x: Math.round(bounds.x + bounds.width / 2),
      y: Math.round(bounds.y + bounds.height / 2),
      width: element.offsetWidth,
      height: element.offsetHeight,
    };
  });
}

async function stoppedCardWithAccount(
  page: Page,
  width: number,
  account: Common_Account,
  initiallyStopped: boolean,
  answer: "held" | "error" = "held",
  resumable = false,
) {
  await addLateAnswers(page, answer === "held" ? "account.resolve" : undefined);
  if (answer === "error") await refuseFromLoad(page, ["account.resolve"]);
  const saved = legacyStopped(resumable);
  const ended = {
    ...saved,
    agent: { ...saved.agent, state: "ended" },
  } satisfies Common_Terminal;
  const running: Common_Terminal = {
    ...ended,
    state: "running",
    exit: null,
    agent: { ...ended.agent!, state: "waiting_input" },
  };
  const view = await open(
    page,
    "ru",
    width,
    {
      previews: byPlan,
      unplanned: true,
      terminal: initiallyStopped ? ended : running,
      resolves: true,
      accounts: [account],
      roles: [savedLegacyRole(ended)],
    },
    "terminals",
    !initiallyStopped,
  );
  if (!initiallyStopped) {
    await expect(
      page.getByRole("button", { name: view.role.stop, exact: true }),
    ).toBeVisible();
    await publishEvent(page, "terminal.updated", 800, { terminal: ended });
  }
  if (answer === "held") await answerIsLate(page);
  return view;
}

const desktopStoppedCardCoverage = [
  stoppedCardChargeCoverage,
  {
    type: "why-widths",
    description:
      "The 1200px split pane constrains the card while 1440px also exposes changes to its horizontal alignment.",
  },
];

for (const width of [1200, 1440]) {
  for (const mode of ["managed", "none"] as const) {
    for (const press of ["without a press", "holding Show output"] as const) {
      test(
        `ADE-1092 desktop plan reply (${mode}) at ${width}px ${press}`,
        { annotation: desktopStoppedCardCoverage },
        async ({ page }) => {
          await addLateAnswers(page, "account.plan.get");
          const account = legacyIncluded;
          const terminal = legacyStopped(false);
          const view = await open(
            page,
            "ru",
            width,
            {
              previews: {
                new: preview(account, "start"),
                resume: preview(account, "resume"),
              },
              planOf: [account],
              unplanned: mode === "none" ? true : undefined,
              resolves: true,
              accounts: [account],
              terminal,
              roles: [savedLegacyRole(terminal)],
            },
            "terminals",
            false,
          );
          await answerIsLate(page);
          expect(await receivedTimes(page, "account.plan.get")).toBe(0);
          if (mode === "none")
            await answerWith(
              page,
              "account.resolve",
              resolvedLaunch(account, "client_default"),
            );
          const { start, output, accountLine } = stoppedCardActions(page);
          await expect(start).toBeVisible();
          await expect(output).toBeEnabled();
          await page.evaluate(() => document.fonts.ready);
          const before = await Promise.all([
            stoppedButtonBox(start),
            stoppedButtonBox(output),
          ]);
          const noteOrder = () =>
            page
              .locator(".stopped-role .stopped-role-note")
              .evaluateAll((notes) =>
                notes.map((note) =>
                  note.matches("[data-note=cost]") ? "cost" : "account",
                ),
              );
          const orderBefore = await noteOrder();
          expect(orderBefore).toHaveLength(2);
          const [, point] = before;
          const held = press === "holding Show output";
          if (held) {
            await page.mouse.move(point!.x, point!.y);
            expect(
              await output.evaluate(
                (button, { x, y }) =>
                  button.contains(document.elementFromPoint(x, y)),
                point!,
              ),
              "The pointer must land on Show output",
            ).toBe(true);
            await page.mouse.down();
          }
          try {
            await releaseAnswers(page);
            const op =
              mode === "managed" ? "account.plan.preview" : "account.resolve";
            await expect.poll(() => receivedTimes(page, op)).toBeGreaterThan(0);
            await settled(page);
            expect
              .soft(
                await noteOrder(),
                "The plan reply keeps the desktop note order",
              )
              .toEqual(orderBefore);
            expect(
              await Promise.all([
                stoppedButtonBox(start),
                stoppedButtonBox(output),
              ]),
              "The plan reply keeps both desktop buttons in place",
            ).toEqual(before);
          } finally {
            if (held) await page.mouse.up();
          }
          await expect(accountLine).toContainText(account.label);
          if (held)
            await expect(page.locator(".transcript-drawer")).toBeVisible();
          else
            expect(
              await Promise.all([
                stoppedButtonBox(start),
                stoppedButtonBox(output),
              ]),
              "The named account keeps both desktop buttons in place",
            ).toEqual(before);
          expect(await view.relaunches()).toEqual([]);
        },
      );
    }
  }
}

for (const width of [1000, 1024, 1200, 1440]) {
  test(
    `ADE-1092 a desktop refusal stays below the stopped buttons at ${width}px`,
    { annotation: desktopStoppedCardCoverage },
    async ({ page }, info) => {
      const saved = legacyStopped(false);
      const terminal: Common_Terminal = {
        ...saved,
        agent: { ...saved.agent, state: "ended" },
      };
      const heldUntil = new Date(Date.now() + 60 * 60_000).toISOString();
      const plan: Preview = {
        ...preview(null, "start"),
        reason: "account_held",
        choice: {
          account_id: legacyIncluded.id,
          client: legacyIncluded.client,
          applies: true,
          reason: "account_held",
          retry_at: heldUntil,
        },
      };
      const view = await open(
        page,
        "ru",
        width,
        {
          previews: { new: plan, resume: plan },
          planOf: [legacyIncluded],
          accounts: [legacyIncluded],
          terminal,
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      const { start, output } = stoppedCardActions(page);
      const card = page.locator(".role-view-terminal .stopped-role");
      await expect(card.locator(".stopped-plan-reason")).toBeVisible();
      await expect(start).toBeEnabled();
      await page.evaluate(() => document.fonts.ready);
      const before = await Promise.all([
        stoppedButtonBox(start),
        stoppedButtonBox(output),
      ]);
      if (width === 1000) {
        const inset = await card.evaluate((element) => {
          const pane = element.parentElement!.getBoundingClientRect();
          return element.getBoundingClientRect().x - pane.x;
        });
        expect(
          inset,
          "The grid has room to centre the stopped card",
        ).toBeGreaterThan(1);
      }
      await start.click();
      const answer = page.locator(".role-view-terminal .stopped-answer");
      await expect(answer).toBeVisible();
      await expect(answer).toContainText(
        view.words.refused(
          legacyIncluded.label,
          view.words.reasons.held(heldUntil),
        ),
      );
      expect(
        await Promise.all([stoppedButtonBox(start), stoppedButtonBox(output)]),
        "The desktop refusal must not move the stopped buttons",
      ).toEqual(before);
      expect((await answer.boundingBox())!.y).toBeGreaterThan(before[1]!.y);
      expect(await view.relaunches()).toEqual([]);
      if (width === 1440)
        await shot(page, {
          path: info.outputPath("ru-1440-stopped-refusal.png"),
          animations: "disabled",
        });
    },
  );
}

for (const width of [390, 1000, 1024, 1200, 1440]) {
  test(
    `ADE-1092 a refusal aligns with its stopped card at ${width}px`,
    { annotation: desktopStoppedCardCoverage },
    async ({ page }, info) => {
      const saved = legacyStopped(false);
      const terminal: Common_Terminal = {
        ...saved,
        agent: { ...saved.agent, state: "ended" },
      };
      const account = legacyIncluded;
      const heldUntil = new Date(Date.now() + 60 * 60_000).toISOString();
      const plan: Preview = {
        ...preview(null, "start"),
        reason: "account_held",
        choice: {
          account_id: account.id,
          client: account.client,
          applies: true,
          reason: "account_held",
          retry_at: heldUntil,
        },
      };
      const view = await open(
        page,
        "ru",
        width,
        {
          previews: { new: plan, resume: plan },
          planOf: [account],
          accounts: [account],
          terminal,
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      const { start, output } = stoppedCardActions(page);
      const card = page.locator(".role-view-terminal .stopped-role");
      const cardText = card.locator(".stopped-plan-reason p");
      await expect(cardText).toBeVisible();
      await expect(start).toBeEnabled();
      await page.evaluate(() => document.fonts.ready);
      const before = await Promise.all([
        stoppedButtonBox(start),
        stoppedButtonBox(output),
      ]);
      if (width === 1440)
        await shot(page, {
          path: info.outputPath("ru-1440-stopped-refusal-before.png"),
          animations: "disabled",
        });

      await start.click();
      const answer = page.locator(".stopped-answer").getByRole("alert");
      const refusalText = answer.getByText(
        view.words.refused(account.label, view.words.reasons.held(heldUntil)),
        { exact: true },
      );
      const chooseAccount = answer.getByRole("button", {
        name: ru.core.launchAccount.chooseAnother,
        exact: true,
      });
      await expect(refusalText).toBeVisible();
      await expect(chooseAccount).toBeVisible();
      const cardLeft = (await cardText.boundingBox())!.x;
      expect(
        Math.abs((await refusalText.boundingBox())!.x - cardLeft),
        "The refusal text aligns with the stopped card's text",
      ).toBeLessThan(1);
      expect(
        Math.abs((await chooseAccount.boundingBox())!.x - cardLeft),
        "The account choice aligns with the stopped card's text",
      ).toBeLessThan(1);
      if (width === 1440) {
        expect(
          await Promise.all([
            stoppedButtonBox(start),
            stoppedButtonBox(output),
          ]),
          "The stopped buttons keep their place in both frames",
        ).toEqual(before);
        await shot(page, {
          path: info.outputPath("ru-1440-stopped-refusal-after.png"),
          animations: "disabled",
        });
      }
      expect(await view.relaunches()).toEqual([]);
    },
  );
}

test(
  "ADE-1092 a card resize keeps focus on Show output",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    await stoppedCardWithAccount(page, 390, legacyIncluded, true, "error");
    const { output } = stoppedCardActions(page);
    const card = page.locator(".role-view-terminal .stopped-role");
    await expect(card).toHaveAttribute("data-narrow");
    await output.focus();
    await expect(output).toBeFocused();
    await page.setViewportSize({ width: 1640, height: 960 });
    await expect(card).not.toHaveAttribute("data-narrow");
    await expect(
      output,
      "Show output keeps focus across the card resize",
    ).toBeFocused();
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(card).toHaveAttribute("data-narrow");
    await expect(
      output,
      "Show output keeps focus across the card resize",
    ).toBeFocused();
  },
);

for (const width of [390, 1200]) {
  for (const answer of ["ready", "next account", "blocked", "error"] as const) {
    test(
      `ADE-1092 late plan status (${answer}) leaves the stopped controls in place at ${width}px`,
      {
        annotation: [
          stoppedCardChargeCoverage,
          {
            type: "why-widths",
            description:
              "The phone has a Terminal/Dialogue switch; at 1200px both panes are visible.",
          },
        ],
      },
      async ({ page }) => {
        await addLateAnswers(page, "account.plan.preview");
        const terminal = legacyStopped(false);
        const next = { ...planned, overage: "none" } satisfies Common_Account;
        const chosenAccount = {
          ...chosen,
          overage: "possible",
        } satisfies Common_Account;
        const blocked = answer === "blocked";
        const plan = preview(blocked ? null : next, "start", {
          applies: true,
          reason:
            blocked || answer === "next account" ? "account_held" : undefined,
        });
        if (blocked) plan.reason = "account_held";
        const view = await open(
          page,
          "ru",
          width,
          {
            previews: { new: plan, resume: plan },
            planStatusError: answer === "error" ? true : undefined,
            planOf: [chosenAccount, next],
            accounts: [legacyIncluded, chosenAccount, next],
            terminal: {
              ...terminal,
              agent: { ...terminal.agent, state: "ended" },
            },
            roles: [savedLegacyRole(terminal)],
          },
          "terminals",
          false,
        );
        await answerIsLate(page);
        const { start, output } = stoppedCardActions(page);
        const card = page.locator(".role-view-terminal .stopped-role");
        const header = page.locator(".role-tab-header");
        const panel = page.locator(".project-terminals .account-plan-status");
        const switcher = page.locator(".role-views");
        const neighbour =
          width === 390 ? switcher : page.locator(".role-view-dialogue");
        if (width !== 390) await expect(switcher).toBeHidden();
        await expect(card).toHaveAttribute("data-narrow", "");
        await expect(neighbour).toBeVisible();
        const text = ru.accounts.plan;
        const checking = page
          .locator(".project-terminals")
          .getByText(text.checking, { exact: true });
        await expect(checking.first()).toBeVisible();
        // Read the descriptions while the plan is pending. Report them after
        // the existing assertions so the controls identify their own regressions.
        const describeChecking = (button: Locator) =>
          expect(button).toHaveAccessibleDescription(text.checking, {
            timeout: 1_000,
          });
        const descriptions = await Promise.allSettled([
          describeChecking(start),
        ]);
        if (width === 390) {
          await switcher
            .getByRole("button", { name: "Диалог", exact: true })
            .click();
          const headerStart = header.getByRole("button", {
            name: view.role.start,
            exact: true,
          });
          descriptions.push(
            ...(await Promise.allSettled([describeChecking(headerStart)])),
          );
          await expect(checking).toHaveCount(1);
          await switcher
            .getByRole("button", { name: "Терминал", exact: true })
            .click();
        }
        await page.evaluate(() => document.fonts.ready);
        const startBefore = await stoppedButtonBox(start);
        const outputBefore = await stoppedButtonBox(output);
        const neighbourBefore = await neighbour.boundingBox();
        expect(neighbourBefore).not.toBeNull();
        const checkingBefore = await checking.count();
        const terminalSwitch = switcher.getByRole("button", {
          name: "Терминал",
          exact: true,
        });
        if (width === 390) {
          const box = await stoppedButtonBox(terminalSwitch);
          expect(
            await terminalSwitch.evaluate(
              (element, { x, y }) =>
                element.contains(document.elementFromPoint(x, y)),
              box,
            ),
            "The pointer is aimed at Terminal, not Start",
          ).toBe(true);
          await page.mouse.move(box.x, box.y);
          await page.mouse.down();
        }
        let startAfter: Awaited<ReturnType<typeof stoppedButtonBox>>;
        let outputAfter: typeof startAfter;
        let neighbourAfter: typeof neighbourBefore;
        try {
          await releaseAnswers(page);
          if (answer === "ready") {
            await expect(
              page.locator(".project-terminals [data-launch-account]"),
            ).toContainText(chosenAccount.label);
            await expect(start).toBeEnabled();
            await expect(
              panel.getByText(text.next, { exact: true }),
            ).toHaveCount(0);
          } else if (answer === "next account") {
            await expect(
              panel.getByText(text.next, { exact: true }),
            ).toBeVisible();
            await expect(panel).toContainText(next.label);
          } else if (blocked) {
            await expect(
              panel.getByText(text.blocked(terminal.title, text.held), {
                exact: false,
              }),
            ).toBeVisible();
            await expect(
              panel.getByRole("link", { name: ru.core.pickPolicy.lift }),
            ).toBeVisible();
          } else {
            await expect(
              panel
                .getByRole("alert")
                .getByText("Внутренняя ошибка ядра", { exact: true }),
            ).toBeVisible();
          }
          await expect(checking).toHaveCount(0);
          startAfter = await stoppedButtonBox(start);
          outputAfter = await stoppedButtonBox(output);
          neighbourAfter = await neighbour.boundingBox();
        } finally {
          if (width === 390) await page.mouse.up();
        }
        expect(
          await view.relaunches(),
          "A press aimed at Terminal sends no relaunch",
        ).toEqual([]);
        expect(startAfter, "Plan status must not move Start").toEqual(
          startBefore,
        );
        expect(outputAfter, "Plan status must not move Show output").toEqual(
          outputBefore,
        );
        expect(
          neighbourAfter,
          "Plan status must not move the switch or split dialogue",
        ).toMatchObject({ x: neighbourBefore!.x, y: neighbourBefore!.y });
        expect(
          checkingBefore,
          "The plan is checked in only one visible place",
        ).toBe(1);
        await expect(header.locator(".account-plan-status")).toHaveCount(0);
        const reason = card.locator(".stopped-plan-reason");
        const details = card.locator(
          ".account-plan-status:not(.stopped-plan-reason)",
        );
        const cost = card.locator(".stopped-role-note[data-note=cost]");
        const account = card.locator("[data-launch-account]");
        await expect(details).toHaveCount(1);
        await expect(reason).toHaveCount(blocked ? 1 : 0);
        if (blocked) {
          await expect(start).toBeEnabled();
          await expect(cost.locator(".role-launch-cost")).toHaveCount(0);
        } else if (answer === "error") {
          await expect(cost.locator(".role-launch-cost")).toHaveText(
            view.words.narrowOveragePossible,
          );
          await expect(account).toContainText(chosenAccount.label);
        }
        const order = await card.evaluate(
          (element, { blocked, answer }) => {
            const controls = element.querySelector(".stopped-role-actions")!;
            const cost = element.querySelector(
              ".stopped-role-note[data-note=cost]",
            )!;
            const account = element.querySelector("[data-launch-account]")!;
            const following = blocked
              ? [element.querySelector(".stopped-plan-reason")!, cost, account]
              : answer === "ready"
                ? [cost, account]
                : [
                    cost,
                    account,
                    element.querySelector(".account-plan-status")!,
                  ];
            const lines = [controls, ...following];
            return lines.slice(1).map((line, index) => {
              const before = lines[index]!;
              return {
                afterInMarkup: Boolean(
                  before.compareDocumentPosition(line) &
                  Node.DOCUMENT_POSITION_FOLLOWING,
                ),
                below:
                  line.getBoundingClientRect().top >=
                  before.getBoundingClientRect().bottom,
              };
            });
          },
          { blocked, answer },
        );
        expect(
          order,
          "The controls and plan lines have the same on-screen and markup order",
        ).toEqual(
          Array.from({ length: answer === "ready" ? 2 : 3 }, () => ({
            afterInMarkup: true,
            below: true,
          })),
        );
        if (blocked || answer === "next account") {
          const words = blocked
            ? text.blocked(terminal.title, text.held)
            : text.next;
          const status = (scope: Locator) =>
            scope
              .locator(".account-plan-status")
              .getByText(words, { exact: !blocked });
          const project = page.locator(".project-terminals");
          await expect(status(project)).toHaveCount(1);
          await expect(status(card)).toBeVisible();
          if (width === 390) {
            await switcher
              .getByRole("button", { name: "Диалог", exact: true })
              .click();
            await expect(card).toBeHidden();
            await expect(
              status(header),
              "The plan status stays visible in Dialogue",
            ).toBeVisible();
            await expect(status(project)).toHaveCount(1);
            if (blocked)
              await expect(
                header.getByRole("link", { name: ru.core.pickPolicy.lift }),
              ).toBeVisible();
            await terminalSwitch.click();
            await expect(status(card)).toBeVisible();
            await expect(status(project)).toHaveCount(1);
            await expect(status(header)).toHaveCount(0);
            expect(await view.relaunches()).toEqual([]);
          }
        }
        for (const description of descriptions)
          if (description.status === "rejected") throw description.reason;
        if (blocked) {
          await start.click();
          await expect(
            page
              .locator(".role-view-terminal .stopped-answer .launch-refusal")
              .getByRole("button", {
                name: view.words.chooseAnother,
                exact: true,
              }),
          ).toBeVisible();
          expect(await view.relaunches()).toEqual([]);
        }
      },
    );
  }
}

for (const [width, overage] of [
  [390, "possible"],
  [1440, "possible"],
  [390, "none"],
] as const) {
  test(
    `ADE-1092 Show output stays under the pointer when charges are ${overage} at ${width}px`,
    {
      annotation: [
        stoppedCardChargeCoverage,
        {
          type: "why-widths",
          description:
            "The stopped card starts at the top on a phone and is centred on a wide window.",
        },
      ],
    },
    async ({ page }) => {
      const account: Common_Account = {
        ...legacyIncluded,
        label: "Подписка для длительной работы над проектом",
        overage,
      };
      const view = await stoppedCardWithAccount(page, width, account, false);
      const { output, start, accountLine, cost } = stoppedCardActions(page);
      await output.scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready);
      const box = await stoppedButtonBox(output);
      const startBox = await stoppedButtonBox(start);
      await page.mouse.move(box.x, box.y);
      await page.mouse.down();
      try {
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(account, "client_default"),
        );
        await releaseAnswers(page);
        await expect(accountLine).toContainText(account.label);
        if (overage === "possible")
          await expect(cost).toHaveText(
            width === 390
              ? view.words.narrowOveragePossible
              : view.words.overagePossible(account.label),
          );
        expect(
          await stoppedButtonBox(output),
          "Show output stays under the pointer",
        ).toEqual(box);
        expect(
          await stoppedButtonBox(start),
          "Start stays above the same pointer target",
        ).toEqual(startBox);
      } finally {
        await page.mouse.up();
      }
      await expect(
        page.getByRole("button", {
          name: ru.terminal.transcript.hide,
          exact: true,
        }),
      ).toHaveAttribute("aria-expanded", "true");
      await expect(cost).toHaveCount(overage === "possible" ? 1 : 0);
      const card = page.locator(".role-view-terminal .stopped-role");
      const header = page.locator(".role-tab-header");
      await expect(card.locator("[data-launch-account]")).toHaveCount(1);
      await expect(card.locator(".role-launch-cost")).toHaveCount(
        overage === "possible" ? 1 : 0,
      );
      await expect(
        header.locator("[data-launch-account], .role-launch-cost"),
      ).toHaveCount(0);
      await expect(accountLine).toBeInViewport({ ratio: 1 });
      if (overage === "possible")
        await expect(cost).toBeInViewport({ ratio: 1 });
      expect(await view.relaunches()).toEqual([]);
    },
  );
}

for (const [width, overage] of [
  [390, "none"],
  [390, "possible"],
  [1200, "none"],
  [1200, "possible"],
] as const) {
  test(
    `ADE-1092 stopped buttons keep their boxes without a press when charges are ${overage} at ${width}px`,
    {
      annotation: [
        stoppedCardChargeCoverage,
        {
          type: "why-widths",
          description:
            "At 1200px the dialogue narrows the stopped card independently of the window.",
        },
      ],
    },
    async ({ page }) => {
      const account: Common_Account = {
        ...legacyIncluded,
        label: "Подписка для длительной работы над проектом",
        overage,
      };
      const view = await stoppedCardWithAccount(page, width, account, false);
      const { output, start, accountLine, cost } = stoppedCardActions(page);
      if (width === 1200) {
        await expect(page.locator(".role-view-dialogue")).toBeVisible();
        await expect(page.locator(".stopped-role[data-narrow]")).toBeVisible();
        expect((await stoppedButtonBox(start)).y).toBe(
          (await stoppedButtonBox(output)).y,
        );
      }
      await output.scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready);
      const boxes = async () => [
        await start.boundingBox(),
        await output.boundingBox(),
      ];
      const before = await boxes();
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(account, "client_default"),
      );
      await releaseAnswers(page);
      await expect(accountLine).toContainText(account.label);
      expect(
        await boxes(),
        "Both stopped buttons stay put when the answer arrives",
      ).toEqual(before);
      await expect(cost).toHaveCount(overage === "possible" ? 1 : 0);
      await expect(start).toBeEnabled();
      await settled(page);
      expect(
        await boxes(),
        "Both stopped buttons stay put after lookup room is released",
      ).toEqual(before);
      expect(await view.relaunches()).toEqual([]);
    },
  );
}

for (const [width, overage] of [
  [390, "possible"],
  [1200, "none"],
] as const) {
  test(
    width === 390
      ? "ADE-1092 already open output stays under a finger while charges arrive"
      : "ADE-1092 already open desktop output stays put without extra charges",
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      const account: Common_Account = {
        ...legacyIncluded,
        label: "Подписка для длительной работы над проектом",
        overage,
      };
      const view = await stoppedCardWithAccount(page, width, account, false);
      const { output, start, cost, accountLine } = stoppedCardActions(page);
      await output.click();
      const drawer = page.locator(".project-terminals .transcript-drawer");
      await expect(drawer).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      const box = await drawer.boundingBox();
      const startBox = await start.boundingBox();
      if (!box || !startBox)
        throw new Error("The open transcript has no pointer target");
      await page.mouse.move(
        box.x + box.width / 2,
        box.y + Math.min(12, box.height / 2),
      );
      await page.mouse.down();
      try {
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(account, "client_default"),
        );
        await releaseAnswers(page);
        await expect(accountLine).toContainText(account.label);
        if (overage === "possible")
          await expect(cost).toHaveText(view.words.narrowOveragePossible);
        else await expect(cost).toHaveCount(0);
        await settled(page);
        expect(
          (await drawer.boundingBox())?.y,
          "The open output stays under the finger",
        ).toBe(box.y);
        expect(await start.boundingBox()).toEqual(startBox);
      } finally {
        await page.mouse.up();
      }
      expect(await view.relaunches()).toEqual([]);
    },
  );
}

test(
  "ADE-1092 stopped Start waits for its account and keeps focus",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    const account: Common_Account = { ...legacyIncluded, overage: "possible" };
    const view = await stoppedCardWithAccount(page, 390, account, true);
    const { start, cost } = stoppedCardActions(page);
    const box = await start.boundingBox();
    await start.dispatchEvent("click");
    expect(await view.relaunches(), "No Start before the payer answer").toEqual(
      [],
    );
    await expect(start).toBeDisabled();
    await expect(page.locator(".stopped-role")).toContainText(
      ru.accounts.plan.checking,
    );
    await expect(start).toHaveAccessibleDescription(ru.accounts.plan.checking);
    await start.focus();
    await expect(start).toBeFocused();
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(account, "client_default"),
    );
    await releaseAnswers(page);
    await expect(cost).toHaveText(view.words.narrowOveragePossible);
    await expect(start).toBeEnabled();
    await expect(start).toBeFocused();
    expect(await start.boundingBox()).toEqual(box);
    await start.press("Enter");
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "new", expect_account_id: account.id }]);
  },
);

test(
  "ADE-1092 palette New session waits on a stopped resumable agent without a plan",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    await page.clock.install();
    const account = legacyIncluded;
    const terminal = legacyStopped(true);
    await addLateAnswers(page, "account.resolve");
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        unplanned: true,
        accounts: [account],
        terminal,
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: ru.shell.palette.title });
    const label = ru.actions.labels.roleRestart;
    await palette.getByRole("combobox").fill(label);
    const entry = palette.getByRole("option", { name: label, exact: true });
    await entry.dispatchEvent("click");
    await page.clock.runFor(500);
    expect(
      await view.relaunches(),
      "Palette New session sends no launch before the payer answer",
    ).toEqual([]);
    await expect(entry).toBeDisabled();
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(account, "client_default"),
    );
    await releaseAnswers(page);
    await page.clock.resume();
    await expect(entry).toBeEnabled();
    await entry.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "new", expect_account_id: account.id }]);
  },
);

test("ADE-1092 a working menu keeps no charge row for proven subscriptions", async ({
  page,
}) => {
  await addLateAnswers(page);
  const view = await open(page, "ru", 390, {
    previews: {
      new: preview(legacyIncluded, "start"),
      resume: preview(legacyIncluded, "resume"),
    },
    planOf: [legacyIncluded],
    accounts: [legacyIncluded],
  });
  await expect
    .poll(() => receivedTimes(page, "account.plan.preview"))
    .toBeGreaterThanOrEqual(2);
  await view.openMenu();
  await expect(
    view.menu.getByRole("button", { name: view.role.newSession }),
  ).toBeEnabled();
  await expect(
    view.menu.getByRole("button", { name: view.role.restartSession }),
  ).toBeEnabled();
  await expect(view.menu.locator(".role-launch-cost")).toHaveCount(0);
});

for (const session of ["new", "resume"] as const) {
  for (const reply of ["answer", "error", "timeout"] as const) {
    test(
      `ADE-1092 running menu ${session} waits for charges (${reply})`,
      { annotation: stoppedCardChargeCoverage },
      async ({ page }) => {
        const op = "account.resolve";
        await page.clock.install();
        await addLateAnswers(page, op);
        if (reply === "error") await refuseFromLoad(page, [op]);
        const account: Common_Account = {
          ...legacyIncluded,
          overage: "possible",
        };
        const saved = legacyStopped(true);
        const running = {
          ...saved,
          state: "running",
          exit: null,
          agent: { ...saved.agent, state: "running", model: "gpt-5.6" },
        } satisfies Common_Terminal;
        const view = await open(page, "ru", 390, {
          previews: byPlan,
          unplanned: true,
          resolves: true,
          accounts: [account],
          terminal: running,
          roles: [savedLegacyRole(running)],
        });
        const label =
          session === "resume"
            ? view.role.restartSession
            : view.role.newSession;
        const yes = page.getByRole("button", {
          name: view.role.confirmYes(label),
          exact: true,
        });
        await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
        await view.openMenu();
        await answerIsLate(page);
        const item = view.menu.getByRole("button", {
          name: label,
          exact: true,
        });
        await expect(item).toBeVisible();

        if (reply === "answer") {
          await item.dispatchEvent("click");
          await page.clock.runFor(500);
          if (await yes.isVisible()) await yes.click();
          await page.clock.runFor(500);
          expect(
            await view.relaunches(),
            "A running menu sends nothing before the account answer",
          ).toEqual([]);
          await expect(item).toBeDisabled();
          await answerWith(page, op, resolvedLaunch(account, "client_default"));
          await releaseAnswers(page);
        } else if (reply === "error") {
          await releaseAnswers(page);
        } else {
          await page.clock.fastForward(5_000);
          expect(await receivedTimes(page, op)).toBe(0);
        }
        await page.clock.resume();

        const cost =
          reply === "answer"
            ? view.words.overagePossible(account.label)
            : view.words.maybePaidStart;
        await expect(
          item.locator("..").getByText(cost, { exact: true }),
          "The running menu shows the charge warning before a relaunch",
        ).toBeVisible();
        await expect(item).toBeEnabled();
        expect(await view.relaunches()).toEqual([]);
        await item.click();
        await yes.click();
        await expect
          .poll(view.relaunches)
          .toMatchObject([
            reply === "answer"
              ? { session, expect_account_id: account.id }
              : { session },
          ]);
        if (reply !== "answer")
          expect((await view.relaunches())[0]).not.toHaveProperty(
            "expect_account_id",
          );
      },
    );
  }
}

for (const client of ["codex", "claude_code"] as const) {
  for (const session of ["new", "resume"] as const) {
    const doubleClick = client === "codex" && session === "new";
    test(
      `ADE-1092 running confirmation names the account and cost (${client}, ${session})`,
      { annotation: stoppedCardChargeCoverage },
      async ({ page }) => {
        const op = "account.resolve";
        if (doubleClick) await page.clock.install();
        await addLateAnswers(page, op);
        const source =
          client === "codex"
            ? legacyIncluded
            : {
                ...claude,
                sign_in: { ...claude.sign_in, method: "claude.ai" as const },
              };
        const account: Common_Account = { ...source, overage: "possible" };
        const model = client === "codex" ? "gpt-5.6" : "claude-opus-5-6";
        const saved = legacyStopped(true);
        const running = {
          ...saved,
          accounts: [resolvedLaunch(account, "client_default").binding],
          state: "running",
          exit: null,
          agent: {
            ...saved.agent,
            client,
            model,
            state: "running",
            session: { ...saved.agent.session, client },
          },
        } satisfies Common_Terminal;
        const view = await open(page, "ru", doubleClick ? 1440 : 390, {
          previews: byPlan,
          unplanned: true,
          resolves: true,
          accounts: [account],
          terminal: running,
          roles: [{ ...savedLegacyRole(running), client, model }],
        });
        const label =
          session === "resume"
            ? view.role.restartSession
            : view.role.newSession;
        const accountLine =
          session === "resume" ? view.words.continuesOn : view.words.startsOn;
        const cost = view.words.overagePossible(account.label);
        await view.openMenu();
        await answerIsLate(page);
        await answerWith(page, op, resolvedLaunch(account, "client_default"));
        await releaseAnswers(page);
        const item = view.menu.getByRole("button", {
          name: label,
          exact: true,
        });
        await expect(
          item.locator("..").getByText(cost, { exact: true }),
        ).toBeVisible();
        await item.click();
        const question = page.getByRole("group", {
          name: view.role.confirmRunning,
        });
        const yes = question.getByRole("button", {
          name: view.role.confirmYes(label),
          exact: true,
        });
        const cancel = question.getByRole("button", {
          name: view.role.cancel,
          exact: true,
        });
        await expect(
          question.getByText(cost, { exact: true }),
          "An unplanned confirmation repeats the cost shown in the menu",
        ).toBeVisible();
        await expect(
          question.getByText(
            accountLine(account.label, view.words.defaultAccount),
            { exact: true },
          ),
        ).toBeVisible();
        await expect(cancel).toBeFocused();
        expect(await view.relaunches()).toEqual([]);

        const changed: Common_Account = { ...account, overage: "unknown" };
        await publishEvent(page, "account.updated", 800, { account: changed });
        await settled(page);
        if (doubleClick) {
          await yes.scrollIntoViewIfNeeded();
          const box = (await yes.boundingBox())!;
          const at = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
          expect(
            await yes.evaluate(
              (button, { x, y }) =>
                button.contains(document.elementFromPoint(x, y)),
              at,
            ),
          ).toBe(true);
          await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
          await page.mouse.dblclick(at.x, at.y);
          await page.clock.runFor(100);
        } else {
          await yes.click();
          await settled(page);
        }
        expect(
          await view.relaunches(),
          doubleClick
            ? "A double click cannot accept the renewed restart terms"
            : "The old cost cannot confirm changed terms",
        ).toEqual([]);
        const newCost = view.words.overageUnknown(account.label);
        await expect(
          question.getByText(newCost, { exact: true }),
        ).toBeVisible();
        await expect(cancel).toBeFocused();
        if (doubleClick) {
          await expect(yes).toBeDisabled();
          await page.clock.runFor(500);
          await page.clock.resume();
        }
        await expect(yes).toBeEnabled();
        await page.keyboard.down("Enter");
        try {
          await page.keyboard.down("Enter");
        } finally {
          await page.keyboard.up("Enter");
        }
        await expect(question).toHaveCount(0);
        await settled(page);
        expect(
          await view.relaunches(),
          "Enter and its repeat on Cancel cannot accept renewed restart terms",
        ).toEqual([]);

        await view.openMenu();
        await item.click();
        await expect(
          question.getByText(newCost, { exact: true }),
        ).toBeVisible();
        await yes.click();
        await expect.poll(view.relaunches).toMatchObject([
          {
            session,
            expect_account_id: account.id,
          },
        ]);
      },
    );
  }
}

test(
  "ADE-1092 a late restart cost must stand before the palette question can confirm",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    const op = "account.resolve";
    await page.clock.install();
    await addLateAnswers(page, op);
    const account: Common_Account = { ...legacyIncluded, overage: "possible" };
    const saved = legacyStopped(true);
    const terminal = {
      ...saved,
      state: "running",
      exit: null,
      agent: { ...saved.agent, state: "running", model: "gpt-5.6" },
    } satisfies Common_Terminal;
    const view = await open(page, "ru", 390, {
      previews: byPlan,
      unplanned: true,
      resolves: true,
      accounts: [account],
      terminal,
      roles: [savedLegacyRole(terminal)],
    });
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: ru.shell.palette.title });
    const label = ru.actions.labels.roleRestart;
    await palette.getByRole("combobox").fill(label);
    await palette.getByRole("option", { name: label, exact: true }).click();
    const question = page.getByRole("group", {
      name: view.role.confirmRunning,
    });
    const yes = question.getByRole("button", {
      name: view.role.confirmYes(view.role.newSession),
      exact: true,
    });
    await expect(yes).toBeDisabled();
    await expect(
      question.getByText(ru.terminal.single.limitsLoading, { exact: true }),
    ).toBeVisible();
    await answerIsLate(page);
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
    await answerWith(page, op, resolvedLaunch(account, "client_default"));
    await releaseAnswers(page);
    await page.clock.runFor(100);
    await expect(
      question.getByText(view.words.overagePossible(account.label)),
    ).toBeVisible();
    await expect(
      question.getByRole("button", { name: view.role.cancel, exact: true }),
    ).toBeFocused();
    await yes.dispatchEvent("click");
    await page.clock.runFor(100);
    expect(
      await view.relaunches(),
      "Late restart terms cannot be confirmed immediately",
    ).toEqual([]);
    await expect(yes).toBeDisabled();
    await page.clock.runFor(500);
    await page.clock.resume();
    await yes.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "new", expect_account_id: account.id }]);
  },
);

for (const mode of ["managed", "none"] as const) {
  for (const reply of ["timeout", "error"] as const) {
    for (const session of ["new", "resume"] as const) {
      test(
        `ADE-1092 stopped menu ${session} warns after ${reply} (${mode})`,
        { annotation: stoppedCardChargeCoverage },
        async ({ page }) => {
          await page.clock.install();
          const op =
            mode === "managed" ? "account.plan.preview" : "account.resolve";
          await addLateAnswers(page, op);
          if (reply === "error") await refuseFromLoad(page, [op]);
          const account = legacyIncluded;
          const saved = legacyStopped(true);
          const ended = {
            ...saved,
            agent: { ...saved.agent, state: "ended" },
          } satisfies Common_Terminal;
          // The Resume item is present when an open menu sees its agent stop.
          const running = session === "resume";
          const terminal = running
            ? {
                ...ended,
                state: "running" as const,
                exit: null,
                agent: { ...ended.agent, state: "waiting_input" as const },
              }
            : ended;
          const view = await open(
            page,
            "ru",
            390,
            {
              previews: {
                new: preview(account, "start"),
                resume: preview(account, "resume"),
              },
              planOf: [account],
              unplanned: mode === "none" ? true : undefined,
              accounts: [account],
              terminal,
              roles: [savedLegacyRole(ended)],
            },
            "terminals",
            running,
          );
          await page.clock.pauseAt(
            await page.evaluate(() => Date.now() + 1_000),
          );
          await view.openMenu();
          if (running)
            await publishEvent(page, "terminal.updated", 800, {
              terminal: ended,
            });
          await answerIsLate(page);
          await expect(stoppedCardActions(page).start).toBeVisible();
          const item = view.menu.getByRole("button", {
            name:
              session === "resume"
                ? view.role.restartSession
                : view.role.newSession,
            exact: true,
          });
          await expect(item).toBeDisabled();
          expect(await view.relaunches()).toEqual([]);

          if (reply === "error") await releaseAnswers(page);
          else {
            await page.clock.fastForward(5_000);
            expect(await receivedTimes(page, op)).toBe(0);
          }
          await page.clock.resume();
          await expect(
            item,
            "The stopped menu names the unknown cost before relaunch",
          ).toHaveAccessibleDescription(view.words.maybePaidStart);
          await expect(item).toBeEnabled();
          await item.click();
          await expect.poll(view.relaunches).toMatchObject([{ session }]);
          expect((await view.relaunches())[0]).not.toHaveProperty(
            "expect_account_id",
          );
        },
      );
    }
  }
}

test(
  "ADE-1092 both stopped menu sessions warn at the limit after a payer error",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    const account = legacyIncluded;
    const saved = legacyStopped(true);
    const ended = {
      ...saved,
      agent: {
        ...saved.agent,
        state: "ended",
        limit: { kind: "usage_limit", resets_at: null, source: "session_file" },
      },
    } satisfies Common_Terminal;
    const running = {
      ...saved,
      state: "running",
      exit: null,
      agent: { ...saved.agent, state: "waiting_input" },
    } satisfies Common_Terminal;
    await addLateAnswers(page, "account.resolve");
    await refuseFromLoad(page, ["account.resolve"]);
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        unplanned: true,
        accounts: [account],
        terminal: running,
        roles: [savedLegacyRole(ended)],
      },
      "terminals",
      true,
    );
    await view.openMenu();
    await publishEvent(page, "terminal.updated", 800, { terminal: ended });
    await answerIsLate(page);
    const { start } = stoppedCardActions(page);
    await expect(start).toBeVisible();
    const limit = page
      .locator(".role-tab-limit > p")
      .filter({ hasText: account.label });
    await expect(limit).toBeVisible();
    const items = [view.role.restartSession, view.role.newSession].map((name) =>
      view.menu.getByRole("button", { name, exact: true }),
    );
    for (const item of items) await expect(item).toBeDisabled();

    await releaseAnswers(page);
    for (const item of items) {
      await expect(item).toBeEnabled();
      await expect
        .soft(item, "The stopped menu names the unknown cost even at the limit")
        .toHaveAccessibleDescription(view.words.maybePaidStart);
    }
    await expect(start).toHaveAccessibleDescription(await limit.innerText());
    expect(await view.relaunches()).toEqual([]);
  },
);

test(
  "ADE-1092 the palette cannot start a stopped agent before the payer answer",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    await page.clock.install();
    const account: Common_Account = { ...legacyIncluded, overage: "possible" };
    const view = await stoppedCardWithAccount(page, 390, account, true);
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: ru.shell.palette.title });
    const label = ru.actions.labels.roleStart;
    await palette.getByRole("combobox").fill(label);
    // Attempt the press while the row is disabled. A regular Playwright click
    // waits for the deadline, when a new press is allowed.
    await palette
      .getByRole("option", { name: label, exact: true })
      .dispatchEvent("click");
    await page.clock.runFor(500);
    expect(
      await view.relaunches(),
      "The palette sends no Start before the payer answer",
    ).toEqual([]);
    await page.clock.resume();
    if (await palette.isVisible()) await page.keyboard.press("Escape");
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(account, "client_default"),
    );
    await releaseAnswers(page);
    await expect(stoppedCardActions(page).cost).toHaveText(
      view.words.narrowOveragePossible,
    );
    await page.keyboard.press("Control+K");
    await palette.getByRole("combobox").fill(label);
    await palette.getByRole("option", { name: label, exact: true }).click();
    await expect(palette).toBeHidden();
    const { start } = stoppedCardActions(page);
    await expect(start).toBeFocused();
    await settled(page);
    expect(
      await view.relaunches(),
      "Showing the cost does not start work",
    ).toEqual([]);
    await start.press("Enter");
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "new", expect_account_id: account.id }]);
  },
);

test(
  "ADE-1092 palette New session at the limit waits for the payer and opens the card",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    await page.clock.install();
    await addLateAnswers(page, "account.resolve");
    const account = legacyIncluded;
    const saved = legacyStopped(true);
    const terminal = {
      ...saved,
      agent: {
        ...saved.agent,
        state: "ended",
        limit: { kind: "usage_limit", resets_at: null, source: "session_file" },
      },
    } satisfies Common_Terminal;
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        unplanned: true,
        accounts: [account],
        terminal,
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    const limit = page
      .locator(".role-tab-limit > p")
      .filter({ hasText: account.label });
    await expect(limit).toBeVisible();
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: ru.shell.palette.title });
    const label = ru.actions.labels.roleRestart;
    await palette.getByRole("combobox").fill(label);
    const entry = palette.getByRole("option", { name: label, exact: true });
    await expect(entry).toBeDisabled();
    await entry.dispatchEvent("click");
    await page.clock.runFor(100);
    expect(
      await view.relaunches(),
      "No palette start while the payer is unknown",
    ).toEqual([]);

    await page.clock.fastForward(5_000);
    expect(await receivedTimes(page, "account.resolve")).toBe(0);
    await expect(entry).toBeEnabled();
    await page.clock.resume();
    await entry.click();
    await expect(palette).toBeHidden();
    await settled(page);
    expect(
      await view.relaunches(),
      "The palette cannot start at the limit without a payer answer",
    ).toEqual([]);
    const { cost } = stoppedCardActions(page);
    const start = page.locator(".stopped-role").getByRole("button", {
      name: view.role.newSession,
      exact: true,
    });
    await expect(start).toBeFocused();
    await expect(cost).toHaveText(view.words.maybePaidStart);
    await expect(cost).toBeInViewport({ ratio: 1 });
    await start.press("Enter");
    await expect.poll(view.relaunches).toMatchObject([{ session: "new" }]);
  },
);

for (const [action, answer, resumable] of [
  ["roleStart", "possible", false],
  ["roleRestart", "possible", true],
  ["roleRestart", "error", true],
  ["roleRestart", "none", true],
  ["roleResume", "possible", true],
] as const) {
  test(
    `ADE-1092 palette payer ${action} with ${answer}`,
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      const account: Common_Account = {
        ...legacyIncluded,
        overage: answer === "possible" ? "possible" : "none",
      };
      const view = await stoppedCardWithAccount(
        page,
        390,
        account,
        true,
        answer === "error" ? "error" : "held",
        resumable,
      );
      if (answer !== "error") {
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(account, "client_default"),
        );
        await releaseAnswers(page);
      }
      const { start, cost } = stoppedCardActions(page);
      const warning =
        answer === "possible"
          ? view.words.narrowOveragePossible
          : view.words.maybePaidStart;
      if (answer === "none") await expect(cost).toHaveCount(0);
      else await expect(cost).toHaveText(warning);
      await expect(start).toBeEnabled();

      await page.keyboard.press("Control+K");
      const palette = page.getByRole("dialog", {
        name: ru.shell.palette.title,
      });
      const input = palette.getByRole("combobox");
      const label = ru.actions.labels[action];
      await input.fill(label);
      const option = palette.getByRole("option", { name: label, exact: true });
      await expect(option).toBeEnabled();
      if (answer === "possible") {
        await expect(input).toHaveAttribute(
          "aria-activedescendant",
          (await option.getAttribute("id"))!,
        );
        await page.keyboard.down("Enter");
      } else await option.click();
      await expect(palette).toBeHidden();
      if (answer === "none") {
        await expect.poll(view.relaunches).toMatchObject([{ session: "new" }]);
        return;
      }

      await settled(page);
      expect(
        await view.relaunches(),
        "The palette cannot accept a charge warning",
      ).toEqual([]);
      const chosenStart =
        action === "roleRestart" && resumable
          ? page.locator(".stopped-role").getByRole("button", {
              name: ru.terminal.role.newSession,
              exact: true,
            })
          : start;
      await expect(chosenStart).toBeFocused();
      await expect(cost).toHaveText(warning);
      await expect(cost).toBeInViewport({ ratio: 1 });
      if (answer === "possible") {
        await page.keyboard.down("Enter");
        await page.keyboard.down("Enter");
        await settled(page);
        expect(
          await view.relaunches(),
          "The palette's held Enter cannot start work",
        ).toEqual([]);
        await page.keyboard.up("Enter");
      }
      await chosenStart.press("Enter");
      await expect.poll(view.relaunches).toMatchObject([
        {
          session: action === "roleResume" ? "resume" : "new",
          ...(answer === "possible" ? { expect_account_id: account.id } : {}),
        },
      ]);
    },
  );
}

for (const tab of ["agents", "common list", "overview"] as const) {
  test(
    `ADE-1092 stopped Start in ${tab} waits for the payer answer`,
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      await addLateAnswers(page, "account.resolve");
      const account: Common_Account = {
        ...legacyIncluded,
        overage: "possible",
      };
      const saved = legacyStopped(false);
      const terminal = {
        ...saved,
        state: tab === "common list" ? "lost" : "exited",
        agent: { ...saved.agent, state: "ended" },
      } satisfies Common_Terminal;
      const view = await open(
        page,
        "ru",
        390,
        {
          previews: byPlan,
          unplanned: true,
          terminal,
          accounts: [account],
          roles: [savedLegacyRole(terminal)],
          ...(tab === "overview" && {
            project: { ...teamProject, agent_mode: "single" as const },
          }),
        },
        tab,
        false,
      );
      await answerIsLate(page);
      const scope = page.locator(
        {
          agents: ".roster-start",
          "common list": ".global-roster-relaunch",
          overview: ".project-panel-overview .role-tab-header",
        }[tab],
      );
      const start = scope.locator(".role-tab-action > button.primary");
      await expect(start).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      const box = await start.boundingBox();
      await start.dispatchEvent("click");
      expect(
        await view.relaunches(),
        `Stopped Start in ${tab} sends nothing before the payer answer`,
      ).toEqual([]);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(account, "client_default"),
      );
      await releaseAnswers(page);
      await expect(scope.locator(".role-launch-cost")).toHaveText(
        view.words.overagePossible(account.label),
      );
      await expect(start).toBeEnabled();
      expect(
        await start.boundingBox(),
        `Start in ${tab} keeps its box`,
      ).toEqual(box);
      await start.click();
      await expect
        .poll(view.relaunches)
        .toMatchObject([{ session: "new", expect_account_id: account.id }]);
    },
  );
}

test(
  "ADE-1092 a late plan and its silent preview share one five-second wait",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    await page.clock.install();
    await addLateAnswers(page, "account.plan.get");
    const account = legacyIncluded;
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        planOf: [account],
        accounts: [account],
        terminal,
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    const { start, cost } = stoppedCardActions(page);
    await expect(start).toBeDisabled();
    await answerIsLate(page);
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
    await page.clock.runFor(3_000);
    await expect(start).toBeDisabled();
    const planRequests = await sentTimes(page, "account.plan.get");
    await holdAnswers(page, "account.plan.preview");
    await start.evaluate((button) => {
      new MutationObserver((records) => {
        if (
          button.getAttribute("aria-disabled") !== "true" ||
          records.some(({ oldValue }) => oldValue !== "true")
        )
          button.setAttribute("data-enabled-between-reads", "");
      }).observe(button, {
        attributeFilter: ["aria-disabled"],
        attributeOldValue: true,
      });
    });
    for (let index = 0; index < planRequests; index++)
      await releaseNextAnswer(page);
    await expect
      .poll(() => sentTimes(page, "account.plan.preview"))
      .toBeGreaterThan(0);
    expect(await receivedTimes(page, "account.plan.preview")).toBe(0);
    await expect(start).toBeDisabled();
    await expect(start).not.toHaveAttribute("data-enabled-between-reads");
    await start.dispatchEvent("click");
    expect(await view.relaunches()).toEqual([]);

    await page.clock.runFor(2_000);
    await expect(
      cost,
      "The fallback uses the first wait's deadline",
    ).toHaveText(view.words.maybePaidStart);
    await expect(start).toBeEnabled();
    await start.click();
    await expect.poll(view.relaunches).toHaveLength(1);
    expect(await receivedTimes(page, "account.plan.preview")).toBe(0);
  },
);

const savedCodexPayer = { kind: "key", variable: "OPENAI_API_KEY" } as const;

for (const width of [390, 1440]) {
  test(
    `ADE-1092 a late saved Codex payer keeps the stopped buttons at ${width}px`,
    {
      annotation: [
        stoppedCardChargeCoverage,
        {
          type: "why-widths",
          description:
            "The payer line wraps on a phone while the wide window centres the stopped card.",
        },
      ],
    },
    async ({ page }) => {
      await addLateAnswers(page, "account.resolve");
      const account = legacyIncluded;
      const terminal = legacyStopped(true);
      const view = await open(
        page,
        "ru",
        width,
        {
          previews: byPlan,
          unplanned: true,
          resolves: true,
          accounts: [account],
          terminal,
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      const { start, output, cost } = stoppedCardActions(page);
      await answerIsLate(page);
      await start.dispatchEvent("click");
      expect(
        await view.relaunches(),
        "No Resume before the Codex payer",
      ).toEqual([]);
      await expect(start).toBeDisabled();
      await page.evaluate(() => document.fonts.ready);
      const outputBox = await stoppedButtonBox(output);
      const startBox = await stoppedButtonBox(start);
      await page.mouse.move(outputBox.x, outputBox.y);
      await page.mouse.down();
      try {
        await answerWith(page, "account.resolve", {
          ...resolvedLaunch(account, "client_default"),
          paid_elsewhere: savedCodexPayer,
        } satisfies Result<"account.resolve">);
        await releaseAnswers(page);
        await expect(cost).toHaveText(
          ru.waiting.payer.unknown(savedCodexPayer),
        );
        expect(await stoppedButtonBox(start)).toEqual(startBox);
        expect(await stoppedButtonBox(output)).toEqual(outputBox);
      } finally {
        await page.mouse.up();
      }
      await expect(output).toHaveCount(0);
      await expect(cost).toBeInViewport({ ratio: 1 });
      expect(await view.relaunches()).toEqual([]);
      await start.click();
      await expect
        .poll(view.relaunches)
        .toMatchObject([{ session: "resume", expect_account_id: account.id }]);
    },
  );
}

test(
  "ADE-1092 a different saved Codex payer arriving during Start requires a new press",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    await addLateAnswers(page);
    const account = legacyIncluded;
    const terminal = legacyStopped(true);
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: {
          new: preview(account, "start"),
          resume: preview(account, "resume"),
        },
        accounts: [account],
        planOf: [account],
        terminal,
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    const { start, accountLine, cost } = stoppedCardActions(page);
    await expect(accountLine).toContainText(account.label);
    await expect(start).toBeEnabled();
    await expect(cost).toHaveCount(0);
    await start.scrollIntoViewIfNeeded();
    const box = await stoppedButtonBox(start);
    expect(
      await start.evaluate(
        (button, { x, y }) => button.contains(document.elementFromPoint(x, y)),
        box,
      ),
      "The pointer must land on Start",
    ).toBe(true);
    await page.mouse.move(box.x, box.y);
    await page.mouse.down();
    try {
      const reads = await receivedTimes(page, "account.plan.preview");
      await answerWith(page, "account.plan.preview", {
        ...preview(account, "resume"),
        paid_elsewhere: savedCodexPayer,
      } satisfies Preview);
      await publishEvent(page, "account.updated", 800, {
        account: { ...account, label: "Подписка Codex" },
      });
      await expect
        .poll(() => receivedTimes(page, "account.plan.preview"))
        .toBeGreaterThan(reads);
      await settled(page);
      await expect(
        cost,
        "The changed Codex payer waits for a new press",
      ).toHaveCount(0);
    } finally {
      await page.mouse.up();
    }
    expect(
      await view.relaunches(),
      "The old payer cannot authorize Resume",
    ).toEqual([]);
    await expect(cost).toHaveText(ru.waiting.payer.unknown(savedCodexPayer));
    await start.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "resume", expect_account_id: account.id }]);
  },
);

for (const change of [
  "wording only",
  "wording only with release beside Start",
  "account charges",
] as const) {
  test(
    `ADE-1092 changing card width during Start with ${change}`,
    {
      annotation: [
        stoppedCardChargeCoverage,
        {
          type: "why-widths",
          description:
            "The same press starts on a narrow card and ends when its wording is wide.",
        },
      ],
    },
    async ({ page }) => {
      await addLateAnswers(page);
      const account: Common_Account = {
        ...legacyIncluded,
        overage: "possible",
      };
      const terminal = legacyStopped(false);
      const view = await open(
        page,
        "ru",
        390,
        {
          previews: {
            new: preview(account, "start"),
            resume: preview(account, "resume"),
          },
          accounts: [account],
          planOf: [account],
          terminal,
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      const { start, cost, accountLine } = stoppedCardActions(page);
      await expect(accountLine).toContainText(account.label);
      await expect(cost).toHaveText(view.words.narrowOveragePossible);
      await expect(start).toHaveAccessibleDescription(
        new RegExp(account.label),
      );
      await expect(start).toHaveAccessibleDescription(
        new RegExp(view.words.narrowOveragePossible),
      );
      await expect(start).toBeEnabled();
      const point = await stoppedButtonBox(start);
      expect(
        await start.evaluate(
          (button, { x, y }) =>
            button.contains(document.elementFromPoint(x, y)),
          point,
        ),
        "The pointer must land on Start",
      ).toBe(true);
      await page.mouse.move(point.x, point.y);
      await page.mouse.down();
      try {
        if (change === "account charges") {
          await page.evaluate(() => window.dispatchEvent(new Event("blur")));
        }
        await page.setViewportSize({ width: 1920, height: 960 });
        await expect(
          page.locator(".stopped-role:not([data-narrow])"),
        ).toBeVisible();
        if (change === "account charges") {
          await publishEvent(page, "account.updated", 800, {
            account: { ...account, overage: "unknown" },
          });
        }
        await expect(
          cost,
          "The wide cost wording is visible before releasing Start",
        ).toHaveText(
          change === "account charges"
            ? view.words.overageUnknown(account.label)
            : view.words.overagePossible(account.label),
        );
        if (change === "account charges") {
          // Exercise the click guard even if the browser drops the click after blur.
          await start.dispatchEvent("click", { detail: 1 });
          await page.mouse.move(0, 0);
        } else {
          const wide = await stoppedButtonBox(start);
          const release = {
            x:
              change === "wording only"
                ? wide.x
                : Math.round(wide.x - wide.width / 2 - 3),
            y: wide.y,
          };
          expect(
            await start.evaluate(
              (button, { x, y }) =>
                button.contains(document.elementFromPoint(x, y)),
              release,
            ),
            "The release lands on the intended target",
          ).toBe(change === "wording only");
          await page.mouse.move(release.x, release.y);
        }
      } finally {
        await page.mouse.up();
      }

      if (change === "wording only with release beside Start") {
        await expect(cost).toHaveText(
          view.words.overagePossible(account.label),
        );
        await settled(page);
        expect(await view.relaunches()).toEqual([]);
        return;
      }
      if (change === "account charges") {
        expect(
          await view.relaunches(),
          "Changed charges cannot authorize Start",
        ).toEqual([]);
        await start.click();
      }
      await expect
        .poll(view.relaunches)
        .toMatchObject([{ session: "new", expect_account_id: account.id }]);
      await settled(page);
      expect(await view.relaunches()).toHaveLength(1);
    },
  );
}

test(
  "ADE-1092 a plan cost change during the press requires a new Start press",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    await addLateAnswers(page);
    const account = legacyIncluded;
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: {
          new: preview(account, "start"),
          resume: preview(account, "resume"),
        },
        accounts: [account],
        planOf: [account],
        terminal,
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    const { start, accountLine, cost } = stoppedCardActions(page);
    await expect(accountLine).toContainText(account.label);
    await expect(start).toBeEnabled();
    await expect(cost).toHaveCount(0);
    await start.scrollIntoViewIfNeeded();
    const point = await stoppedButtonBox(start);
    await page.mouse.move(point.x, point.y);
    expect(
      await start.evaluate(
        (button, { x, y }) => button.contains(document.elementFromPoint(x, y)),
        point,
      ),
      "The pointer must land on Start",
    ).toBe(true);
    await page.mouse.down();
    try {
      await publishEvent(page, "account.updated", 800, {
        account: { ...account, overage: "possible" },
      });
      await settled(page);
      await expect(
        cost,
        "The cost change waits for a new Start press",
      ).toHaveCount(0);
    } finally {
      await page.mouse.up();
    }
    expect(
      await view.relaunches(),
      "The old cost cannot authorize Start",
    ).toEqual([]);
    await expect(cost).toHaveText(view.words.narrowOveragePossible);
    await start.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "new", expect_account_id: account.id }]);
  },
);

for (const change of [
  "account cost",
  "plan account",
  "saved Codex payer",
] as const) {
  test(
    `ADE-1092 blur during Start keeps the terms before a changed ${change}`,
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      await addLateAnswers(
        page,
        change === "account cost" ? "account.resolve" : undefined,
      );
      const account = legacyIncluded;
      const other: Common_Account = {
        ...account,
        id: planned.id,
        label: "Резервная подписка Codex",
        overage: "possible",
        is_default: false,
      };
      const resume = change === "saved Codex payer";
      const terminal = legacyStopped(resume);
      const view = await open(
        page,
        "ru",
        390,
        {
          previews: {
            new: preview(account, "start"),
            resume: preview(account, "resume"),
          },
          unplanned: change === "account cost" ? true : undefined,
          resolves: true,
          accounts: [account, other],
          planOf: [account, other],
          terminal,
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      if (change === "account cost") {
        await answerIsLate(page);
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(account, "client_default"),
        );
        await releaseAnswers(page);
      }
      const { start, accountLine, cost } = stoppedCardActions(page);
      await expect(accountLine).toContainText(account.label);
      await expect(cost).toHaveCount(0);
      await expect(start).toBeEnabled();
      await start.scrollIntoViewIfNeeded();
      const point = await stoppedButtonBox(start);
      await page.mouse.move(point.x, point.y);
      expect(
        await start.evaluate(
          (button, { x, y }) =>
            button.contains(document.elementFromPoint(x, y)),
          point,
        ),
        "The pointer must land on Start before the window blurs",
      ).toBe(true);
      const release = start.evaluate(
        (button) =>
          new Promise<boolean>((resolve) => {
            window.addEventListener(
              "click",
              (event) => {
                resolve(button.contains(event.target as Node));
              },
              { capture: true, once: true },
            );
          }),
      );
      await page.mouse.down();
      const next = change === "plan account" ? other : account;
      try {
        await page.evaluate(
          () =>
            new Promise<void>((resolve) => {
              window.dispatchEvent(new Event("blur"));
              // Let the blur's 0 ms release run before the answer reaches the page.
              setTimeout(resolve, 0);
            }),
        );
        if (change === "plan account")
          await answerWith(
            page,
            "account.plan.preview",
            preview(other, "start"),
          );
        if (resume)
          await answerWith(page, "account.plan.preview", {
            ...preview(account, "resume"),
            paid_elsewhere: savedCodexPayer,
          } satisfies Preview);
        await publishEvent(page, "account.updated", 800, {
          account:
            change === "account cost"
              ? { ...account, overage: "possible" }
              : {
                  ...account,
                  label: "Подписка Codex",
                },
        });
        await expect(cost).toHaveText(
          resume
            ? ru.waiting.payer.unknown(savedCodexPayer)
            : view.words.narrowOveragePossible,
        );
        await expect(start).toBeEnabled();
      } finally {
        await page.mouse.up();
      }
      expect(await release, "The release still clicks Start").toBe(true);
      expect(
        await view.relaunches(),
        "A blurred press cannot launch on changed terms",
      ).toEqual([]);
      await start.focus();
      await page.keyboard.press("Enter");
      await expect
        .poll(view.relaunches)
        .toMatchObject([
          { session: resume ? "resume" : "new", expect_account_id: next.id },
        ]);
    },
  );
}

for (const scene of [
  "the old box is missed",
  "the selected header remounts",
] as const) {
  test(
    `ADE-1092 a visible new cost cannot start when ${scene}`,
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      await addLateAnswers(page);
      const account = legacyIncluded;
      const terminal = legacyStopped(false);
      const view = await open(
        page,
        "ru",
        390,
        {
          previews: {
            new: preview(account, "start"),
            resume: preview(account, "resume"),
          },
          accounts: [account],
          planOf: [account],
          terminal,
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      const { start, accountLine, cost } = stoppedCardActions(page);
      const tab = page.locator(`[role="tab"][data-terminal="${terminal.id}"]`);
      const switchTo = {
        ...terminal,
        id: "01a254bc-f780-7002-8002-5eed00000792",
        position: terminal.position + 1,
        title: "Соседний терминал",
        agent: undefined,
        shell: { program: "/bin/bash", args: [] },
      } satisfies Common_Terminal;
      const neighbour = page.locator(
        `[role="tab"][data-terminal="${switchTo.id}"]`,
      );
      if (scene === "the selected header remounts") {
        await publishEvent(page, "terminal.updated", 790, {
          terminal: switchTo,
        });
        await expect(neighbour).toBeVisible();
      } else {
        await page.setViewportSize({ width: 390, height: 740 });
      }
      await expect(accountLine).toContainText(account.label);
      await expect(cost).toHaveCount(0);
      await expect(start).toBeEnabled();
      await start.scrollIntoViewIfNeeded();
      const point = await stoppedButtonBox(start);
      const oldStart = await start.elementHandle();
      expect(oldStart).not.toBeNull();
      if (scene === "the old box is missed") {
        await page.evaluate(() => window.scrollBy(0, 110));
        expect(
          await stoppedButtonBox(start),
          "The button moved after the box was read",
        ).not.toEqual(point);
      }
      await page.mouse.move(point.x, point.y);
      expect(
        await start.evaluate(
          (button, { x, y }) =>
            button.contains(document.elementFromPoint(x, y)),
          point,
        ),
        "The old pointer point only hits Start in the remount scene",
      ).toBe(scene === "the selected header remounts");
      await page.mouse.down();
      try {
        if (scene === "the selected header remounts") {
          // Changing the selected terminal replaces the keyed role header.
          await tab.focus();
          await page.keyboard.press("ArrowRight");
          await expect(neighbour).toHaveAttribute("aria-selected", "true");
          await expect(neighbour).toBeFocused();
          expect(await oldStart!.evaluate((button) => button.isConnected)).toBe(
            false,
          );
          await page.keyboard.press("ArrowLeft");
          await expect(tab).toHaveAttribute("aria-selected", "true");
          await expect(start).toBeEnabled();
        }
        await publishEvent(page, "account.updated", 800, {
          account: { ...account, overage: "possible" },
        });
        await expect(
          cost,
          "The new cost is visible while the pointer is still down",
        ).toHaveText(view.words.narrowOveragePossible);
        if (scene === "the selected header remounts") {
          await start.scrollIntoViewIfNeeded();
          const next = await stoppedButtonBox(start);
          await page.mouse.move(next.x, next.y);
          expect(
            await start.evaluate(
              (button, { x, y }) =>
                button.contains(document.elementFromPoint(x, y)),
              next,
            ),
            "The release point is over the newly mounted Start",
          ).toBe(true);
        }
      } finally {
        await page.mouse.up();
      }
      expect(await view.relaunches(), "The release starts nobody").toEqual([]);
      if (scene === "the selected header remounts") {
        await start.dispatchEvent("click", { detail: 1 });
        await settled(page);
        expect(
          await view.relaunches(),
          "A pointer click without its own down starts nobody",
        ).toEqual([]);
      }
      await start.click();
      await expect
        .poll(view.relaunches)
        .toMatchObject([{ session: "new", expect_account_id: account.id }]);
    },
  );
}

test(
  "ADE-1092 stopped Start shows the cost fallback immediately after an error",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    const view = await stoppedCardWithAccount(
      page,
      390,
      legacyIncluded,
      true,
      "error",
    );
    const { start, cost } = stoppedCardActions(page);
    await expect(cost, "A payer error shows the cost fallback").toHaveText(
      view.words.maybePaidStart,
    );
    await expect(start).toBeEnabled();
    expect(await view.relaunches()).toEqual([]);
    await start.click();
    await expect.poll(view.relaunches).toMatchObject([{ session: "new" }]);
  },
);

test(
  "ADE-1092 a core without account lookup shows the cost fallback immediately",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        unplanned: true,
        noAccountsFeature: true,
        terminal,
        accounts: [legacyIncluded],
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    const { start, cost } = stoppedCardActions(page);
    await expect(cost, "An older core shows the cost fallback").toHaveText(
      view.words.maybePaidStart,
    );
    await expect(start).toBeEnabled();
    expect(await sentTimes(page, "account.resolve")).toBe(0);
    await start.click();
    await expect.poll(view.relaunches).toMatchObject([{ session: "new" }]);
  },
);

test(
  "ADE-1092 an already known account keeps Start live from the stop",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const saved = legacyStopped(false);
    const running: Common_Terminal = {
      ...saved,
      state: "running",
      agent: { ...saved.agent, state: "waiting_input" },
    };
    const view = await open(page, "ru", 390, {
      previews: byPlan,
      unplanned: true,
      resolves: true,
      terminal: running,
      accounts: [legacyIncluded],
      roles: [savedLegacyRole(saved)],
    });
    await view.openMenu();
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyIncluded, "client_default"),
    );
    await releaseAnswers(page);
    await expect(
      view.menu.getByRole("button", {
        name: view.role.newSession,
        exact: true,
      }),
    ).toHaveAccessibleDescription(
      view.words.startsOn(legacyIncluded.label, view.words.defaultAccount),
    );
    const first = page.evaluate(
      (label) =>
        new Promise<{ disabled: boolean }>((resolve) => {
          const observer = new MutationObserver(() => {
            const button = Array.from(
              document.querySelectorAll<HTMLButtonElement>(
                ".stopped-role button",
              ),
            ).find((element) => element.getAttribute("aria-label") === label);
            if (!button) return;
            observer.disconnect();
            resolve({
              disabled:
                button.disabled ||
                button.getAttribute("aria-disabled") === "true",
            });
          });
          observer.observe(document.body, {
            attributes: true,
            childList: true,
            subtree: true,
          });
        }),
      ru.terminal.role.start,
    );
    await publishEvent(page, "terminal.updated", 800, {
      terminal: {
        ...saved,
        agent: { ...saved.agent, state: "ended" },
      },
    });
    await expect(stoppedCardActions(page).start).toBeEnabled();
    expect(await first).toEqual({ disabled: false });
  },
);

test(
  "ADE-1092 the narrow pane waits for measurement and keeps Start focus on resize",
  {
    annotation: [
      stoppedCardChargeCoverage,
      {
        type: "why-widths",
        description:
          "Resize across the stopped card's own width breakpoint and retain focus.",
      },
    ],
  },
  async ({ page }) => {
    await page.addInitScript(() => {
      const observe = ResizeObserver.prototype.observe;
      ResizeObserver.prototype.observe = function (target, options) {
        if (!target.matches(".stopped-role")) {
          observe.call(this, target, options);
          return;
        }
        window.addEventListener(
          "measure-stopped-card",
          () => {
            if (target.isConnected) observe.call(this, target, options);
          },
          { once: true },
        );
        target.setAttribute("data-measurement-held", "true");
      };
    });
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "ru",
      1200,
      {
        previews: byPlan,
        unplanned: true,
        noAccountsFeature: true,
        terminal,
        accounts: [legacyIncluded],
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    const card = page.locator(".role-view-terminal .stopped-role");
    const { start, output } = stoppedCardActions(page);
    await expect(page.locator(".role-view-dialogue")).toBeVisible();
    await expect(card).toHaveAttribute("data-measurement-held", "true");
    await expect(start).toBeDisabled();
    await expect(output).toBeDisabled();
    await start.evaluate((button: HTMLButtonElement) => button.click());
    await output.evaluate((button: HTMLButtonElement) => button.click());
    expect(await view.relaunches()).toEqual([]);
    await expect(output).toHaveAttribute("aria-expanded", "false");

    await page.evaluate(() =>
      window.dispatchEvent(new Event("measure-stopped-card")),
    );
    await expect(start).toBeEnabled();
    await expect(output).toBeEnabled();
    expect(
      await card.evaluate((element) => element.firstElementChild?.className),
    ).toBe("stopped-role-actions");
    expect((await stoppedButtonBox(start)).y).toBe(
      (await stoppedButtonBox(output)).y,
    );

    await start.focus();
    await page.setViewportSize({ width: 1920, height: 960 });
    await expect(card.locator(":scope > :first-child")).toHaveClass(
      "stopped-role-state",
    );
    await expect(start).toBeFocused();
    const menu = page
      .locator(".role-tab-header")
      .getByRole("button", { name: view.role.more, exact: true });
    await menu.focus();
    await page.setViewportSize({ width: 1200, height: 960 });
    await expect(card.locator(":scope > :first-child")).toHaveClass(
      "stopped-role-actions",
    );
    await expect(menu).toBeFocused();
    expect(await view.relaunches()).toEqual([]);
  },
);

for (const activation of ["button.click()", "Space", "Enter"] as const) {
  test(
    `ADE-1092 stopped Start accepts ${activation} without a pointer`,
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      const terminal = legacyStopped(false);
      const view = await open(
        page,
        "ru",
        390,
        {
          previews: byPlan,
          unplanned: true,
          noAccountsFeature: true,
          terminal,
          accounts: [legacyIncluded],
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      const { start } = stoppedCardActions(page);
      await expect(start).toBeEnabled();
      await start.evaluate((button: HTMLButtonElement) => {
        document.addEventListener(
          "click",
          (event) => {
            if (event.composedPath().includes(button))
              document.body.dataset.startClickDetail = String(event.detail);
          },
          { capture: true, once: true },
        );
      });
      if (activation === "button.click()")
        await start.evaluate((button: HTMLButtonElement) => button.click());
      else await start.press(activation);

      const detail = await page
        .locator("body")
        .getAttribute("data-start-click-detail");
      expect(detail).toBe("0");
      await expect.poll(view.relaunches).toMatchObject([{ session: "new" }]);
      await settled(page);
      expect(await view.relaunches()).toHaveLength(1);
    },
  );
}

test(
  "ADE-1021 opens a project terminal without a surcharge notice",
  { tag: "@webkit" },
  async ({ page }) => {
    const view = await open(page, "en", 800, {
      previews: byPlan,
      accounts: [legacyIncluded, { ...planned, overage: "none" }],
    });
    const header = page.locator(".role-tab-header");
    await expect(
      header.getByRole("button", { name: view.role.more, exact: true }),
    ).toBeVisible();
    await expect(
      header.getByRole("button", {
        name: en.accounts.extraCharges.check,
        exact: true,
      }),
    ).toHaveCount(0);
    await expect(header.locator(".role-launch-cost")).toHaveCount(0);
  },
);

test(
  "ADE-1021 Check reads the named account before asking the person",
  {
    annotation: {
      type: "why-engines",
      description:
        "Both engines must render the Start warning after the native charges dialog closes.",
    },
  },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const unchecked: Common_Account = {
      ...legacyIncluded,
      overage: "unknown",
    };
    const other: Common_Account = {
      ...unchecked,
      id: planned.id,
      label: planned.label,
    };
    const view = await open(
      page,
      "en",
      390,
      {
        previews: byPlan,
        unplanned: true,
        terminal,
        accounts: [unchecked, other],
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(unchecked, "client_default"),
    );
    await releaseAnswers(page);
    const card = page.locator(".stopped-role");
    const accountLine = card.locator("[data-launch-account]");
    await expect(
      card.getByText(view.words.narrowOverageUnknown, { exact: true }),
    ).toBeVisible();
    await expect(accountLine).toContainText(unchecked.label);
    await holdAnswers(page, "account.read_limits");
    await page.getByRole("button", { name: "Check", exact: true }).click();
    const dialog = page.getByRole("dialog");
    await answerIsLate(page);
    await expect(
      dialog.getByRole("group", { name: unchecked.label, exact: true }),
    ).toHaveCount(0);
    await expect(
      dialog.getByText(en.core.launchAccount.checkingCharges),
    ).toBeVisible();
    await answerWith(page, "account.read_limits", {
      account_id: unchecked.id,
      reading: null,
    } satisfies Result<"account.read_limits">);
    await releaseAnswers(page);
    await expect(
      dialog.getByRole("group", { name: unchecked.label, exact: true }),
    ).toBeVisible();
    await expect(
      dialog.getByRole("group", { name: other.label, exact: true }),
    ).toHaveCount(0);
    await expect(
      dialog.getByRole("radio", {
        name: en.accounts.extraCharges.answers.unknown,
      }),
    ).toBeChecked();
    const chargeReads = () =>
      page.evaluate(() =>
        (
          window as unknown as { ADE_CHARGE_READS: () => unknown[] }
        ).ADE_CHARGE_READS(),
      );
    expect(await chargeReads()).toEqual([{ account_id: unchecked.id }]);
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await holdAnswers(page, "account.read_limits");
    await page.getByRole("button", { name: "Check", exact: true }).click();
    await answerIsLate(page);
    const checkedAt = new Date().toISOString();
    const checked: Common_Account = {
      ...unchecked,
      overage: "possible",
      extra_charges: {
        source: "codex_credits",
        checked_at: checkedAt,
        last_known: {
          checked_at: checkedAt,
          source: "codex_credits",
          overage: "possible",
        },
      },
    };
    await publishEvent(page, "account.updated", 10, { account: checked });
    await releaseAnswers(page);
    await expect(
      dialog.getByText(en.accounts.extraCharges.creditsMayBeSpent(checkedAt)),
    ).toBeVisible();
    await expect(dialog.getByRole("radio")).toHaveCount(0);
    expect(await chargeReads()).toEqual([
      { account_id: unchecked.id },
      { account_id: unchecked.id },
    ]);
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    const header = page.locator(".role-tab-header");
    const cost = card.locator(".role-launch-cost");
    await expect(cost).toHaveText(view.words.narrowOveragePossible);
    await expect(accountLine).toContainText(unchecked.label);
    await expect(header).toBeFocused();

    for (const [sequence, extra_charges] of [
      [11, { ask_codex_top_up: true }],
      [12, { codex_top_up: "dont_know" }],
    ] as const) {
      await publishEvent(page, "account.updated", sequence, {
        account: { ...unchecked, extra_charges } satisfies Common_Account,
      });
      await expect(cost).toHaveText(view.words.narrowOverageUnknown);
      await expect(accountLine).toContainText(unchecked.label);
    }
    expect(await view.changes()).toEqual([]);
  },
);

test(
  "ADE-913 resolves a legacy saved role before first Start and sends the shown account",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const role = {
      ...savedLegacyRole(terminal),
      id: "01a254bc-f780-7913-8913-000000000001",
      key: "fresh-saved",
      terminal_id: null,
      session: null,
      state: "never_started",
    } satisfies Common_AdapterRole;
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        accounts: [legacyIncluded, legacyKey],
        roles: [role],
      },
      "agents",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyKey, "role"),
    );
    await releaseAnswers(page);
    const row = page
      .locator(".agent-row-waiting")
      .filter({ hasText: role.title });
    await expect(row).toContainText(
      `Starts on “${legacyKey.label}”, the agent's account`,
    );
    await expect(row).toContainText("This account is paid: work costs money.");
    await row
      .getByRole("button", { name: en.team.roster.live.start(role.title) })
      .click();
    await expect
      .poll(view.changes)
      .toMatchObject([
        { op: "agent.start", args: { expect_account_id: legacyKey.id } },
      ]);
  },
);

test(
  "ADE-913 Start goes after five seconds when the legacy account lookup has no answer",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.clock.install();
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        terminal,
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    await expect(page.locator("[data-launch-account]")).toHaveCount(0);
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await start.dispatchEvent("click");
    expect(
      await view.relaunches(),
      "Start before five seconds sends nothing",
    ).toEqual([]);
    await expect(start).toBeDisabled();
    await expect(page.locator(".stopped-role")).toContainText(
      en.accounts.plan.checking,
    );
    await expect(start).toHaveAccessibleDescription(en.accounts.plan.checking);
    await page.clock.fastForward(5_000);
    await expect(page.locator(".stopped-role .role-launch-cost")).toHaveText(
      view.words.maybePaidStart,
    );
    await expect(start).toBeEnabled();
    await start.click();
    await expect.poll(view.relaunches).toHaveLength(1);
    const sent = (await view.relaunches())[0]!;
    expect(sent.session).toBe("new");
    expect(sent).not.toHaveProperty("expect_account_id");
    await answerIsLate(page);
  },
);

test(
  "ADE-913 legacy account change refreshes the name and cost together before retry",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        accounts: [legacyIncluded, legacyKey],
        terminal,
        roles: [savedLegacyRole(terminal)],
        refusals: [accountChanged(own, legacyKey)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyIncluded, "client_default"),
    );
    await releaseAnswers(page);
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await expect(start).toHaveAccessibleDescription(
      `Starts on “${own.label}”, the default account`,
    );
    await holdAnswers(page, "account.resolve");
    await start.click();
    await answerIsLate(page);
    await expect(page.getByText(/The account has changed: now/)).toHaveCount(0);
    await expect(start).not.toHaveAccessibleDescription(/Key for project work/);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyKey, "project"),
    );
    await releaseAnswers(page);
    await expect(page.locator(".launch-refusal")).toContainText(
      `The account has changed: now “${legacyKey.label}” instead of “${own.label}”. Press again.`,
    );
    await expect(start).toHaveAccessibleDescription(
      `Starts on “${legacyKey.label}”, the project's account This account is paid: work costs money.`,
    );
    await start.click();
    await expect.poll(view.relaunches).toMatchObject([
      { session: "new", expect_account_id: own.id },
      { session: "new", expect_account_id: legacyKey.id },
    ]);
  },
);

test(
  "ADE-913 a legacy replacement names its explicit account and attaches the expectation",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        terminal,
        accounts: [own, legacyKey],
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const form = page.locator(".handover-panel");
    await form
      .getByRole("radio", { name: view.handover.fresh, exact: true })
      .check();
    await form
      .getByRole("combobox", { name: view.handover.account, exact: true })
      .click();
    await page.getByRole("option", { name: legacyKey.label }).click();
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyKey, "explicit"),
    );
    await releaseAnswers(page);
    const submit = form.getByRole("button", {
      name: view.handover.submit,
      exact: true,
    });
    await expect(submit).toHaveAccessibleDescription(
      `Starts on “${legacyKey.label}”, the account you chose This account is paid: work costs money.`,
    );
    await submit.click();
    await expect.poll(view.relaunches).toMatchObject([
      {
        session: "new",
        account_id: legacyKey.id,
        expect_account_id: legacyKey.id,
      },
    ]);
  },
);

test(
  "ADE-913 legacy Resume names only the recorded session account",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(true);
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        terminal,
        accounts: [own, legacyKey],
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyKey, "client_default"),
    );
    await releaseAnswers(page);
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await expect(start).toBeEnabled();
    await expect(page.locator("[data-launch-account]")).toHaveCount(0);
    await start.click();
    await expect.poll(view.relaunches).toHaveLength(1);
    const sent = (await view.relaunches())[0]!;
    expect(sent.session).toBe("resume");
    expect(sent).not.toHaveProperty("expect_account_id");
  },
);

test(
  "ADE-913 a held account refresh explains the refusal and keeps the shown account on retry",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        terminal,
        accounts: [legacyIncluded, legacyKey],
        roles: [savedLegacyRole(terminal)],
        refusals: [
          accountChanged(legacyIncluded, legacyKey),
          accountChanged(legacyIncluded, legacyKey),
        ],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyIncluded, "client_default"),
    );
    await releaseAnswers(page);
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await expect(start).toHaveAccessibleDescription(/the default account/);
    await holdAnswers(page, "account.resolve");
    await start.click();
    await answerIsLate(page);
    await expect(page.locator(".launch-refusal")).toContainText(
      view.words.changed(legacyIncluded.label, legacyKey.label),
    );
    await expect(start).toBeEnabled();
    await expect(start).toHaveAccessibleDescription(/the default account/);
    await expect(start).not.toHaveAccessibleDescription(/This account is paid/);
    await answerIsLate(page);
    await start.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([
        { expect_account_id: legacyIncluded.id },
        { expect_account_id: legacyIncluded.id },
      ]);
  },
);

test(
  "ADE-913 the waiting row keeps its account line and button position during refresh",
  { tag: "@webkit" },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const role = {
      ...savedLegacyRole(terminal),
      id: "01a254bc-f780-7913-8913-000000000002",
      key: "saved-during-refresh",
      terminal_id: null,
      session: null,
      state: "never_started",
    } satisfies Common_AdapterRole;
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        accounts: [legacyIncluded, legacyKey],
        roles: [role],
      },
      "agents",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyKey, "project"),
    );
    await releaseAnswers(page);
    const row = page
      .locator(".agent-row-waiting")
      .filter({ hasText: role.title });
    const start = row.getByRole("button", {
      name: en.team.roster.live.start(role.title),
    });
    const line = row.locator("[data-launch-account]");
    await expect(line).toContainText(
      view.words.startsOn(legacyKey.label, view.words.projectAccount),
    );
    const measure = () =>
      start.evaluate((button) => {
        // The waiting row wraps the text and uses its own actions area at this width.
        const row = button.closest(".agent-row-waiting")!;
        const account = row.querySelector("[data-launch-account]")!;
        const style = getComputedStyle(row);
        const words = getComputedStyle(account);
        const action = getComputedStyle(button);
        const accountBox = account.getBoundingClientRect();
        const { top, left, width, height } = button.getBoundingClientRect();
        return {
          columns: style.gridTemplateColumns,
          whiteSpace: words.whiteSpace,
          button: action.display,
          accountTop: accountBox.top,
          accountHeight: accountBox.height,
          top,
          left,
          width,
          height,
        };
      });
    const before = await measure();
    await holdAnswers(page, "account.resolve");
    await publishEvent(page, "account.project.updated", 800, {
      settings: { project_id: teamProject.id, auto_move: false, allowed: [] },
    });
    await answerIsLate(page);
    await expect(line).toContainText(
      view.words.startsOn(legacyKey.label, view.words.projectAccount),
    );
    expect(await measure()).toEqual(before);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyIncluded, "client_default"),
    );
    await releaseAnswers(page);
    await expect(line).toContainText(
      view.words.startsOn(legacyIncluded.label, view.words.defaultAccount),
    );
  },
);

const legacySavedPm = {
  ...upperRole,
  client: "codex",
  key: "pm",
  model: "gpt-5.6",
  title: "Saved lead",
  state: "never_started",
  terminal_id: null,
  session: null,
} satisfies Common_AdapterRole;
const legacySavedWithoutModel = {
  ...lowerRole,
  client: "open_code2",
  model: null,
  title: "Saved OpenCode role",
  state: "never_started",
  terminal_id: null,
  session: null,
} satisfies Common_AdapterRole;
const legacyOpenCode = {
  ...legacyIncluded,
  id: "01a254bc-f780-7913-8913-000000000003",
  client: "open_code2",
} satisfies Common_Account;

const legacySavedCard = (page: Page, title: string) =>
  page
    .getByRole("group", { name: title, exact: true })
    .locator(".saved-role-start");

const savedAccountCheck = "account.resolve";
// The product's existing slow account-check threshold.
const savedSlowCheckMs = 500;

async function openSavedAccountCheck(
  page: Page,
  options: {
    language?: Language;
    width?: number;
    refuse?: boolean;
    noAccount?: boolean;
  } = {},
) {
  const {
    language = "en",
    width = 390,
    refuse = false,
    noAccount = false,
  } = options;
  const savedRole = {
    ...legacySavedPm,
    title: language === "ru" ? "Руководитель проекта" : legacySavedPm.title,
  };
  await page.clock.install();
  await addLateAnswers(page);
  if (refuse) await refuseFromLoad(page, [savedAccountCheck]);
  await open(
    page,
    language,
    width,
    {
      previews: byPlan,
      unplanned: true,
      accounts: noAccount ? [] : [legacyIncluded],
      roles: [savedRole],
      unusable: noAccount
        ? { codex: { code: "no_account", details: { client: "codex" } } }
        : undefined,
    },
    "agents",
    false,
  );
  const card = legacySavedCard(page, savedRole.title);
  const words = catalogs[language];
  const start = card.getByRole("button", {
    name: words.team.roster.live.start(savedRole.title),
  });
  // Let startup settle before freezing time and asking for a fresh check.
  await expect
    .poll(() => receivedTimes(page, savedAccountCheck))
    .toBeGreaterThan(0);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  if (!refuse && !noAccount)
    await answerWith(
      page,
      savedAccountCheck,
      resolvedLaunch(legacyIncluded, "client_default"),
    );
  await holdAnswers(page, savedAccountCheck);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await answerIsLate(page);
  const status = card.getByRole("status");
  await expect(status).toHaveText(words.accounts.plan.checking);
  return {
    card,
    status,
    retry: card.getByRole("button", {
      name: words.wizard.agents.retry,
      exact: true,
    }),
    start,
  };
}

test(
  "ADE-887 a quick saved-account check offers no Retry",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const { retry, start } = await openSavedAccountCheck(page);
    await expect(retry).toHaveCount(0);
    await page.clock.runFor(savedSlowCheckMs - 1);
    await expect(retry).toHaveCount(0);
    await releaseAnswers(page);
    await expect(start).toBeEnabled();
    await page.clock.runFor(savedSlowCheckMs);
    await expect(retry).toHaveCount(0);
  },
);

test(
  "ADE-887 a slow saved-account check keeps the card still and retries once from the keyboard",
  { tag: "@webkit" },
  async ({ page }) => {
    const { card, status, retry, start } = await openSavedAccountCheck(page);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const measure = () =>
      card.evaluate((element) => {
        const status = element.querySelector<HTMLElement>('[role="status"]')!;
        return {
          height: element.getBoundingClientRect().height,
          statusTop:
            status.getBoundingClientRect().top -
            element.getBoundingClientRect().top,
        };
      });
    const before = await measure();
    await card.focus();
    await page.clock.runFor(savedSlowCheckMs - 1);
    await expect(retry).toHaveCount(0);
    await page.clock.runFor(1);
    await expect(retry).toBeEnabled();
    await expect(card).toBeFocused();
    expect(await measure()).toEqual(before);

    await page.keyboard.press("Tab");
    await expect(retry).toBeFocused();
    const requests = await sentTimes(page, savedAccountCheck);
    await page.keyboard.press("Enter");
    await expect
      .poll(() => sentTimes(page, savedAccountCheck))
      .toBe(requests + 1);
    await expect(retry).toHaveCount(0);
    await expect(card).toBeFocused();
    await expect(status).toBeVisible();
    await releaseAnswers(page);
    await expect(start).toBeEnabled();
    await page.clock.runFor(32);
    await expect(start).toBeFocused();
    await expect(retry).toHaveCount(0);
    expect(await sentTimes(page, savedAccountCheck)).toBe(requests + 1);
  },
);

test(
  "ADE-887 a refused saved-account check offers Retry immediately",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const { card, retry } = await openSavedAccountCheck(page, { refuse: true });
    await releaseAnswers(page);
    await expect(card.getByRole("alert")).toBeVisible();
    await expect(retry).toBeEnabled();
  },
);

test(
  "ADE-887 a new saved-account check starts the wait again and ignores the old answer",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const { status, retry, start } = await openSavedAccountCheck(page);
    const requests = await sentTimes(page, savedAccountCheck);
    const answers = await receivedTimes(page, savedAccountCheck);
    await page.clock.runFor(savedSlowCheckMs / 2);
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect
      .poll(() => sentTimes(page, savedAccountCheck))
      .toBe(requests + 1);
    await releaseNextAnswer(page);
    await expect
      .poll(() => receivedTimes(page, savedAccountCheck))
      .toBe(answers + 1);
    await expect(status).toHaveText(en.accounts.plan.checking);
    await expect(start).toHaveCount(0);
    await page.clock.runFor(savedSlowCheckMs - 1);
    await expect(retry).toHaveCount(0);
    await page.clock.runFor(1);
    await expect(retry).toBeEnabled();
    await releaseAnswers(page);
    await expect(start).toBeEnabled();
    await expect(retry).toHaveCount(0);
  },
);

// The phone status wraps beside Retry. The desktop must keep the same height
// across the states with a single status line and the smaller body text.
for (const width of [390, 1200]) {
  for (const noAccount of [false, true]) {
    const outcome = noAccount ? "Add account" : "Start";
    test(
      `ADE-887 saved-account row keeps its height through checking, refusal and ${outcome} at ${width}`,
      {
        tag: "@webkit",
        annotation: {
          type: "why-widths",
          description:
            "The phone wraps the status beside Retry, while the desktop uses a single line and smaller body text.",
        },
      },
      async ({ page }) => {
        const { card, retry, start } = await openSavedAccountCheck(page, {
          language: "ru",
          width,
          refuse: true,
          noAccount,
        });
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        const height = () =>
          card.evaluate((element) => element.getBoundingClientRect().height);
        const first = await height();
        await page.clock.runFor(savedSlowCheckMs);
        await expect(retry).toBeEnabled();
        const slow = await height();
        await releaseAnswers(page);
        await expect(card.getByRole("alert")).toBeVisible();
        await expect(retry).toBeEnabled();
        const refused = await height();
        await refuseNoMore(page, savedAccountCheck);
        if (!noAccount)
          await answerWith(
            page,
            savedAccountCheck,
            resolvedLaunch(legacyIncluded, "client_default"),
          );
        await retry.focus();
        await page.keyboard.press("Enter");
        await expect(
          noAccount
            ? card.getByRole("button", {
                name: ru.wizard.core.setup.add,
                exact: true,
              })
            : start,
        ).toBeEnabled();
        const answered = await height();
        console.log(
          `ADE-887 ${width} ${outcome}: first=${first} slow=${slow} refused=${refused} answered=${answered}`,
        );
        expect({ first, slow, refused }).toEqual({
          first: answered,
          slow: answered,
          refused: answered,
        });
        expect(answered).toBe(width === 390 ? 116 : 90.5);
      },
    );
  }
}

test(
  "ADE-913 a saved card with or without a model can retry an unanswered account check",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        accounts: [legacyIncluded, legacyOpenCode],
        roles: [legacySavedPm, legacySavedWithoutModel],
      },
      "agents",
      false,
    );
    for (const role of [legacySavedPm, legacySavedWithoutModel]) {
      const card = legacySavedCard(page, role.title);
      await expect(card.getByRole("status")).toHaveText(
        en.accounts.plan.checking,
      );
      await expect(
        card.getByRole("button", {
          name: en.team.roster.live.start(role.title),
        }),
      ).toHaveCount(0);
      const retry = card.getByRole("button", {
        name: en.wizard.agents.retry,
        exact: true,
      });
      const before = await sentTimes(page, "account.resolve");
      await retry.click();
      await expect
        .poll(() => sentTimes(page, "account.resolve"))
        .toBeGreaterThan(before);
      await expect(retry).toBeEnabled();
    }
  },
);

test(
  "ADE-913 a failed account check offers Retry with or without a saved model",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page);
    await refuseFromLoad(page, ["account.resolve"]);
    await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        accounts: [legacyIncluded, legacyOpenCode],
        roles: [legacySavedPm, legacySavedWithoutModel],
        resolves: true,
      },
      "agents",
      false,
    );
    for (const role of [legacySavedPm, legacySavedWithoutModel]) {
      const card = legacySavedCard(page, role.title);
      const retry = card.getByRole("button", {
        name: en.wizard.agents.retry,
        exact: true,
      });
      await expect(card.getByRole("alert")).toBeVisible();
      await expect(
        card.getByRole("button", {
          name: en.team.roster.live.start(role.title),
        }),
      ).toHaveCount(0);
      const before = await sentTimes(page, "account.resolve");
      await retry.click();
      await expect
        .poll(() => sentTimes(page, "account.resolve"))
        .toBeGreaterThan(before);
      await expect(card.getByRole("alert")).toBeVisible();
    }
    await refuseNoMore(page, "account.resolve");
    const pm = legacySavedCard(page, legacySavedPm.title);
    await pm
      .getByRole("button", { name: en.wizard.agents.retry, exact: true })
      .click();
    await expect(
      pm.getByRole("button", {
        name: en.team.roster.live.start(legacySavedPm.title),
      }),
    ).toBeEnabled();
  },
);

test(
  "ADE-913 a saved card carries the shown account while a new paid default is being read",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const free = { ...legacyIncluded, is_default: true };
    const paid = { ...legacyKey, is_default: false };
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        accounts: [free, paid],
        roles: [legacySavedPm],
        refusals: [accountChanged(free, paid)],
      },
      "agents",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(free, "client_default"),
    );
    await releaseAnswers(page);
    const start = legacySavedCard(page, legacySavedPm.title).getByRole(
      "button",
      {
        name: en.team.roster.live.start(legacySavedPm.title),
      },
    );
    const expected = view.words.startsOn(free.label, view.words.defaultAccount);
    await expect(start).toHaveAccessibleDescription(expected);
    await holdAnswers(page, "account.resolve");
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(paid, "client_default"),
    );
    await publishEvent(page, "account.updated", 800, {
      account: { ...free, is_default: false },
    });
    await publishEvent(page, "account.updated", 801, {
      account: { ...paid, is_default: true },
    });
    await answerIsLate(page);
    await expect(start).toHaveAccessibleDescription(expected);
    await start.click();
    await expect
      .poll(view.changes)
      .toMatchObject([
        { op: "agent.start", args: { expect_account_id: free.id } },
      ]);
  },
);

test(
  "ADE-913 a live account update refreshes the shown name and cost for the same ID",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        terminal,
        accounts: [legacyIncluded],
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyIncluded, "client_default"),
    );
    await releaseAnswers(page);
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await expect(start).toHaveAccessibleDescription(
      view.words.startsOn(legacyIncluded.label, view.words.defaultAccount),
    );
    const renamed = {
      ...legacyIncluded,
      label: "Updated Codex subscription",
      overage: "possible",
    } satisfies Common_Account;
    await publishEvent(page, "account.updated", 800, { account: renamed });
    await expect(start).toHaveAccessibleDescription(
      `${view.words.startsOn(renamed.label, view.words.defaultAccount)} ${view.words.narrowOveragePossible}`,
    );
    await start.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ expect_account_id: renamed.id }]);
  },
);

test(
  "ADE-913 starting through the palette carries the account shown on the stopped tab",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "en",
      1024,
      {
        previews: byPlan,
        unplanned: true,
        terminal,
        accounts: [legacyIncluded],
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyIncluded, "client_default"),
    );
    await releaseAnswers(page);
    await expect(
      page.getByRole("button", { name: view.role.start, exact: true }),
    ).toHaveAccessibleDescription(/the default account/);
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: en.shell.palette.title });
    const label = en.actions.labels.roleStart;
    await palette.getByRole("combobox").fill(label);
    const choice = palette.getByRole("option", { name: label, exact: true });
    await expect(choice).toContainText(terminal.title);
    await choice.click();
    await expect(palette).toBeHidden();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ expect_account_id: legacyIncluded.id }]);
  },
);

test(
  "ADE-913 Resume names and carries the account recorded on the session",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(true);
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        unplanned: true,
        terminal,
        accounts: [legacyIncluded],
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyIncluded, "client_default"),
    );
    await releaseAnswers(page);
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await expect(start).toHaveAccessibleDescription(
      view.words.continuesOn(legacyIncluded.label, view.words.defaultAccount),
    );
    await start.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([
        { session: "resume", expect_account_id: legacyIncluded.id },
      ]);
  },
);

for (const paid of [false, true]) {
  test(
    `ADE-913 a changed Resume account clears the old binding and ${paid ? "keeps the billing refusal" : "can be retried"}`,
    { tag: ["@chromium", "@nightly-webkit"] },
    async ({ page }) => {
      await addLateAnswers(page, "account.resolve");
      const terminal = legacyStopped(true);
      const next = paid
        ? legacyKey
        : { ...legacyIncluded, id: chosen.id, label: "Other included account" };
      const view = await open(
        page,
        "en",
        800,
        {
          previews: byPlan,
          unplanned: true,
          terminal,
          accounts: [legacyIncluded, next],
          roles: [savedLegacyRole(terminal)],
          refusals: [
            accountChanged(legacyIncluded, next),
            ...(paid
              ? [
                  {
                    code: "metered_target",
                    details: { account_id: next.id },
                  } satisfies Refusal,
                ]
              : []),
          ],
        },
        "terminals",
        false,
      );
      await answerIsLate(page);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(legacyIncluded, "client_default"),
      );
      await releaseAnswers(page);
      const start = page.getByRole("button", {
        name: view.role.start,
        exact: true,
      });
      const oldLine = view.words.continuesOn(
        legacyIncluded.label,
        view.words.defaultAccount,
      );
      await expect(start).toHaveAccessibleDescription(oldLine);
      await holdAnswers(page, "account.resolve");
      await start.click();
      const refusal = page.locator(".launch-refusal");
      await expect(refusal).toContainText(
        view.words.changed(legacyIncluded.label, next.label),
      );
      await expect(start).toHaveAccessibleDescription(oldLine);
      await answerIsLate(page);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(next, "client_default"),
      );
      await releaseAnswers(page);
      await expect(refusal).toContainText(
        view.words.resolvedChanged(legacyIncluded.label, next.label),
      );
      await expect(start).not.toHaveAccessibleDescription(oldLine);
      await start.click();
      await expect.poll(view.relaunches).toHaveLength(2);
      const attempts = await view.relaunches();
      expect(attempts[0]).toMatchObject({
        session: "resume",
        expect_account_id: legacyIncluded.id,
      });
      expect(attempts[1]).toMatchObject({ session: "resume" });
      expect(attempts[1]).not.toHaveProperty("expect_account_id");
      if (paid)
        await expect(
          page
            .getByRole("tabpanel", { name: /Saved worker/ })
            .getByRole("alert"),
        ).toContainText("Work on this account can cost money");
      await expect(refusal).toHaveCount(0);
    },
  );
}

for (const resumable of [false, true]) {
  test(
    `ADE-913 the palette ${resumable ? "Resume session" : "Restart with a new session"} carries the stopped tab's account`,
    { tag: ["@chromium", "@nightly-webkit"] },
    async ({ page }) => {
      await addLateAnswers(page, "account.resolve");
      const terminal = legacyStopped(resumable);
      const view = await open(
        page,
        "en",
        1024,
        {
          previews: byPlan,
          unplanned: true,
          terminal,
          accounts: [legacyIncluded],
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      await answerIsLate(page);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(legacyIncluded, "client_default"),
      );
      await releaseAnswers(page);
      await expect(
        page.getByRole("button", { name: view.role.start, exact: true }),
      ).toHaveAccessibleDescription(/the default account/);
      await page.keyboard.press("Control+K");
      const palette = page.getByRole("dialog", {
        name: en.shell.palette.title,
      });
      const label = resumable
        ? en.actions.labels.roleResume
        : en.actions.labels.roleRestart;
      await palette.getByRole("combobox").fill(label);
      const option = palette.getByRole("option", { name: label, exact: true });
      await expect(option).toContainText(terminal.title);
      await option.click();
      await expect.poll(view.relaunches).toMatchObject([
        {
          session: resumable ? "resume" : "new",
          expect_account_id: legacyIncluded.id,
        },
      ]);
    },
  );
}

test(
  "ADE-913 palette Start for a waiting row uses the account shown on the row",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
    const role = {
      ...savedLegacyRole(terminal),
      id: "01a254bc-f780-7913-8913-000000000011",
      key: "waiting-in-palette",
      title: "Saved technical writer",
      terminal_id: null,
      session: null,
      state: "never_started",
    } satisfies Common_AdapterRole;
    const view = await open(
      page,
      "en",
      1024,
      {
        previews: byPlan,
        unplanned: true,
        control: true,
        accounts: [legacyIncluded, legacyKey],
        roles: [role],
      },
      "agents",
      false,
    );
    await answerIsLate(page);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyKey, "role"),
    );
    await releaseAnswers(page);
    const row = page
      .locator(".agent-row-waiting")
      .filter({ hasText: role.title });
    await expect(
      row.getByRole("button", { name: en.team.roster.live.start(role.title) }),
    ).toHaveAccessibleDescription(/This account is paid/);

    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: en.shell.palette.title });
    const label = en.actions.labels.roleStart;
    await palette.getByRole("combobox").fill(label);
    const options = palette.getByRole("option", { name: label, exact: true });
    await options.click();
    await options.filter({ hasText: role.title }).click();
    await expect
      .poll(view.changes)
      .toMatchObject([
        { op: "agent.start", args: { expect_account_id: legacyKey.id } },
      ]);
  },
);

test(
  "ADE-913 the waiting-role palette keeps its direct request while the plan is checking",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const lead = {
      ...roles.find((role) => role.id === leadRole)!,
      client: "codex",
      model: "gpt-5.6",
    } satisfies Common_AdapterRole;
    const view = await open(
      page,
      "en",
      1024,
      { previews: byPlan, naming: "hold", control: true, roles: [lead] },
      "agents",
    );
    const row = page.locator('.agent-row-waiting[data-role-key="lead"]');
    await expect(row).toContainText(en.accounts.plan.checking);
    await expect(
      row.getByRole("button", { name: en.team.roster.live.start(lead.title) }),
    ).toBeDisabled();

    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: en.shell.palette.title });
    const label = en.actions.labels.roleStart;
    await palette.getByRole("combobox").fill(label);
    const start = palette.getByRole("option", { name: label, exact: true });
    await start.click();
    await start.filter({ hasText: lead.title }).click();
    await expect.poll(view.changed).toEqual(["agent.start"]);
    const args = (await view.changes())[0]?.args;
    expect(args).toMatchObject({ role: { key: lead.key } });
    expect(args).not.toHaveProperty("expect_account_id");
  },
);

test.describe("ADE-1019 account quota", () => {
  test.use({ timezoneId: "UTC" });

  const readAt = "2026-12-27T14:07:00.000Z";
  const yesterday = "2026-12-26T14:07:00.000Z";
  const labels = [
    "Cedar",
    "Juniper",
    "Willow",
    "Aspen subscription for documentation and integration reviews",
  ];
  const options = [own, planned, chosen, codex("Aspen", 4)].map(
    (entry, index): Common_Account => {
      const used = [10, 99, 100][index];
      return {
        ...entry,
        kind: "subscription",
        label: labels[index]!,
        limits:
          used === undefined
            ? null
            : {
                source: "codex_app_server",
                read_at: index === 1 ? yesterday : readAt,
                verdict: used === 100 ? "full" : "room",
                windows: [
                  {
                    name: "seven_day",
                    used_percent: used,
                    resets_at: used === 100 ? "2026-12-31T08:00:00.000Z" : null,
                    reached: used === 100,
                    window_minutes: 10_080,
                  },
                ],
              },
      };
    },
  );
  const scene = {
    accounts: options,
    previews: {
      new: preview(options[0]!, "start"),
      resume: preview(options[0]!, "resume"),
    },
  };
  const sentToAccounts = (page: Page) =>
    page.evaluate(() =>
      (
        window as unknown as { ADE_LATE_ANSWERS: { sent: string[] } }
      ).ADE_LATE_ANSWERS.sent.filter((op) => /^(account|agent)\./.test(op)),
    );

  const languages = process.env.ADE_1019_FRAMES
    ? (["ru", "en"] as const)
    : (["en"] as const);
  for (const language of languages)
    test(
      `Opening the account list reads stored quota without a request, ${language} @webkit`,
      {
        annotation: {
          type: "why-languages",
          description:
            "The requested frames show the longer Russian hint and its reset time as well as English.",
        },
      },
      async ({ page }, info) => {
        await page.clock.setFixedTime(new Date(readAt));
        await addLateAnswers(page);
        const view = await open(page, language, 390, scene, "agents");
        const words = catalogs[language];
        await page
          .getByRole("button", { name: words.team.roster.add, exact: true })
          .click();
        const form = page.getByRole("form", {
          name: words.team.roleForm.title,
        });
        await form
          .getByRole("radio", {
            name: words.team.roleForm.areas.design,
            exact: true,
          })
          .check();
        const field = form.getByRole("combobox", {
          name: words.terminal.single.account,
          exact: true,
        });
        await expect(field).toHaveText(view.words.byPlan("Cedar"));
        const before = await sentToAccounts(page);
        await field.click();
        const list = page.getByRole("listbox", {
          name: words.terminal.single.account,
        });
        const quota =
          language === "ru"
            ? [
                "Осталось: неделя 90 %",
                "Осталось: неделя 1 % · на 26 дек., 14:07",
                "Лимит исчерпан, сброс 31 дек. в\u00a008:00",
                "Лимит неизвестен",
              ]
            : [
                "Left: week 90%",
                "Left: week 1% · as of Dec 26, 14:07",
                "Limit reached, resets Dec 31 at\u00a008:00",
                "Limit unknown",
              ];
        const first = list.getByRole("option").first();
        await expect(first).toHaveAccessibleDescription(
          language === "ru"
            ? "Сейчас: Cedar, осталось 90 % недели"
            : "Now: Cedar, 90% of the week left",
        );
        for (const [index, expected] of quota.entries()) {
          const option = list.getByRole("option", {
            name: options[index]!.label,
            exact: true,
          });
          await expect(option).toHaveAccessibleDescription(expected);
          await expect(option.locator(".dropdown-option-hint")).toHaveText(
            expected,
          );
        }
        expect(
          await list
            .locator(".dropdown-option-hint")
            .evaluateAll((hints) =>
              hints.every((hint) => hint.scrollWidth <= hint.clientWidth),
            ),
        ).toBe(true);
        expect(await sentToAccounts(page)).toEqual(before);

        for (const width of process.env.ADE_1019_FRAMES
          ? [390, 800, 1024, 1200, 1440]
          : [390]) {
          if (width !== 390) await page.setViewportSize({ width, height: 960 });
          await expect(list).toBeVisible();
          await shot(page, {
            path: info.outputPath(`ade-1019-open-${language}-${width}.png`),
          });
        }

        await list.getByRole("option", { name: "Willow", exact: true }).click();
        await expect(field).toHaveText("Willow");
        await expect(field).toHaveAttribute("title", quota[2]!);
        await expect(field).toHaveAccessibleDescription(quota[2]!);
        await expect(
          form.locator(".dropdown-selected-description"),
        ).toBeVisible();
        await shot(page, {
          path: info.outputPath(`ade-1019-chosen-${language}.png`),
        });

        await field.click();
        const unknown = list.getByRole("option", {
          name: labels[3],
          exact: true,
        });
        await expect(unknown).toHaveAccessibleDescription(quota[3]!);
        await unknown.click();
        await expect(field).toHaveText(labels[3]!);
        expect(
          await field.getAttribute("title"),
          "An unknown quota must not set the combobox title",
        ).toBeNull();
        await expect(field).toHaveAccessibleDescription("");
        await expect(form.locator(".dropdown-selected-description")).toHaveText(
          quota[3]!,
        );
      },
    );

  test("The replacement account list describes quota left @webkit", async ({
    page,
  }, info) => {
    await page.clock.setFixedTime(new Date(readAt));
    const view = await open(page, "en", 800, scene, "terminals", false);
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const field = page
      .locator(".handover-panel")
      .getByRole("combobox", { name: view.handover.account, exact: true });
    await field.click();
    await expect(
      page.getByRole("option", { name: "Juniper", exact: true }),
    ).toHaveAccessibleDescription("Left: week 1% · as of Dec 26, 14:07");
    await shot(page, { path: info.outputPath("ade-1019-handover-en-800.png") });
  });
});

test.describe("ADE-1055 quota rounding", () => {
  test.use({ timezoneId: "UTC" });

  const readAt = "2026-12-27T14:07:00.000Z";
  const resetsAt = "2026-12-31T08:00:00.000Z";
  const week = {
    name: "seven_day",
    used_percent: 42.5,
    reached: false,
    resets_at: resetsAt,
    window_minutes: 10_080,
  };
  const measured: Common_Account = {
    ...own,
    label: "Cedar",
    kind: "subscription",
    limits: {
      source: "codex_app_server",
      verdict: "room",
      read_at: readAt,
      windows: [week],
    },
  };
  const spent: Common_Account = {
    ...planned,
    label: "Juniper",
    kind: "subscription",
    limits: {
      source: "codex_app_server",
      verdict: "full",
      read_at: readAt,
      windows: [{ ...week, used_percent: 100, reached: true }],
    },
  };
  const unknown: Common_Account = {
    ...chosen,
    label: "Willow",
    kind: "subscription",
    limits: null,
  };
  const options = [measured, spent, unknown];
  const usageFor = (
    accounts: readonly Common_Account[],
  ): Result<"usage.limits"> => ({
    as_of: readAt,
    fresh_ms: 600_000,
    next_change_at: null,
    accounts: accounts.map(({ id, client, label, kind, limits }) => ({
      account_id: id,
      client,
      label,
      kind,
      is_default: id === measured.id,
      sign_in: "configured",
      place: id === measured.id ? "bound" : "allowed",
      reading: limits
        ? {
            state: "fresh",
            source: limits.source,
            read_at: readAt,
            completeness: "complete",
            headline: week.name,
            windows: limits.windows.map((window) => ({
              ...window,
              class: "week",
              state: "current",
              ends_at: resetsAt,
              ends_by: "reset",
            })),
          }
        : { state: "none", why: "no_reading" },
      projects: [
        {
          project_id: teamProject.id,
          name: teamProject.name,
          relations:
            id === measured.id ? ["allowed", "bound", "used"] : ["allowed"],
          ...(id === measured.id
            ? {
                share: {
                  limit_percent: null,
                  gate: {
                    state: "none",
                    percent: null,
                    window: week.name,
                    resets_at: resetsAt,
                  },
                  basis: "observed",
                  inferred_end: false,
                  attributed_percent: 17,
                },
              }
            : {}),
        },
      ],
    })),
  });
  const activePreview = (
    account: Common_Account,
    window: typeof week,
    transition: "start" | "resume",
  ): Preview => ({
    ...preview(account, transition),
    active: { account_id: account.id, client: account.client },
    limits: [
      {
        account_id: account.id,
        gates: [
          {
            kind: "project_share",
            limit_percent: 30,
            gate: {
              state: "under",
              percent: 24,
              window: window.name,
              resets_at: window.resets_at,
            },
            vendor_percent: Math.floor(window.used_percent),
          },
        ],
      },
    ],
  });
  const scene = {
    accounts: options,
    planOf: options,
    usageLimits: usageFor(options),
    previews: {
      new: activePreview(measured, week, "start"),
      resume: activePreview(measured, week, "resume"),
    },
  };

  const frames = process.env.ADE_1055_FRAMES === "1";
  const languages = frames ? (["ru", "en"] as const) : (["en"] as const);
  const widths = frames ? [390, 1200] : [390];
  for (const language of languages)
    for (const width of widths)
      test(
        `one reading of 42.5% used shows 57% left in the ring, Limits, account list and plan (${language}, ${width})`,
        {
          tag: "@webkit",
          annotation: [
            {
              type: "why-widths",
              description:
                "The hosted frame capture shows both phone and desktop layouts. The regular suite runs one width.",
            },
            {
              type: "why-languages",
              description:
                "The hosted frame capture shows the two approved translations. The regular suite runs one language.",
            },
          ],
        },
        async ({ page }, info) => {
          await page.clock.setFixedTime(new Date(readAt));
          await open(page, language, width, scene, "agents");
          const words = catalogs[language];
          const amount = language === "ru" ? "57 %" : "57%";
          const left = language === "ru" ? "осталось 57 %" : "57% left";
          const listHint =
            language === "ru" ? "Осталось: неделя 57 %" : "Left: week 57%";
          const ringName =
            language === "ru"
              ? "Неделя, осталось 57 %, сброс 31 дек., 08:00"
              : "Week, 57% left, resets Dec 31, 08:00";
          const capture = async (view: string) => {
            if (frames)
              await shot(page, {
                path: info.outputPath(
                  `ade-1055-${view}-${language}-${width}.png`,
                ),
                animations: "disabled",
              });
          };

          await page.goto(`/?project=${teamProject.id}`);
          const ring = page
            .getByRole("region", { name: words.overview.limits.title })
            .locator(`[data-account="${measured.id}"]`)
            .getByRole("img", { name: ringName, exact: true });
          await expect(ring).toHaveCount(1);
          await expect(ring.locator(".ov-limit-value")).toHaveText(amount);
          await expect(ring.locator(".ov-limit-fill")).toHaveAttribute(
            "stroke-dasharray",
            "57.5 100",
          );
          await ring.scrollIntoViewIfNeeded();
          await capture("project-overview");

          await page.goto("/?section=limits");
          const row = page.locator(
            `:is(.usage-account-summary, .usage-line)[data-account="${measured.id}"]`,
          );
          const line = `[data-window="${week.name}"] .usage-percent`;
          await expect(row.locator(line)).toHaveText(left);
          const spentReset = page.locator(
            `[data-account="${spent.id}"] [data-window="${week.name}"] .usage-window-text`,
          );
          await expect(spentReset).toHaveText(
            language === "ru"
              ? "исчерпан, сброс 31 дек., 08:00"
              : "used up, resets Dec 31, 08:00",
          );
          if (width === 390) {
            const reset = await spentReset.evaluate((element) => ({
              text: element.scrollWidth,
              box: element.clientWidth,
            }));
            expect(reset.text).toBeLessThanOrEqual(reset.box);
          }
          await capture("limits");
          await row.locator("[data-usage-row]").click();
          const detail = page.locator(".usage-account-detail");
          await expect(detail.locator(line)).toHaveText(left);
          await detail.scrollIntoViewIfNeeded();
          await capture("limits-expanded");

          await page.goto(`/?project=${teamProject.id}&tab=agents`);
          await page
            .getByRole("button", { name: words.team.roster.add, exact: true })
            .click();
          const form = page.getByRole("form", {
            name: words.team.roleForm.title,
          });
          await form
            .getByRole("radio", {
              name: words.team.roleForm.areas.design,
              exact: true,
            })
            .check();
          await form
            .getByRole("combobox", {
              name: words.terminal.single.account,
              exact: true,
            })
            .click();
          const option = page
            .getByRole("listbox", { name: words.terminal.single.account })
            .getByRole("option", { name: measured.label, exact: true });
          await expect(option.locator(".dropdown-option-hint")).toHaveText(
            listHint,
          );
          await expect(option).toHaveAccessibleDescription(listHint);
          await capture("account-list");

          await page.goto(
            `/?project=${teamProject.id}&tab=terminals&terminal=${workerTerminal}`,
          );
          await expect(
            page
              .locator(".account-plan-usage")
              .getByText(
                language === "ru"
                  ? "У аккаунта осталось 57 % (неделя)"
                  : "Account has 57% left (week)",
                { exact: true },
              ),
          ).toBeVisible();
        },
      );

  test(
    "ADE-1055 the role and plan show the Sonnet window below 1% even when Opus is spent",
    {
      annotation: {
        type: "why-engines",
        description:
          "The compact role details and plan text must remain readable in desktop Chromium and on phones in WebKit.",
      },
    },
    async ({ page }, info) => {
      const sonnet = {
        ...week,
        name: "seven_day_sonnet",
        model: "Sonnet",
        window_minutes: 10_080,
        used_percent: 99.6,
      };
      const scopedAccount: Common_Account = {
        ...claude,
        label: "Aspen",
        kind: "subscription",
        limits: {
          source: "claude_usage_command",
          read_at: readAt,
          verdict: "room",
          windows: [
            { ...week, used_percent: 42.5 },
            sonnet,
            {
              ...week,
              name: "seven_day_opus",
              model: "Opus",
              used_percent: 100,
              reached: true,
            },
          ],
        },
      };
      const source = terminals[0]!;
      const agent = source.agent!;
      const model = "claude-sonnet-4-6";
      const scopedPreview = (transition: "start" | "resume") => {
        const answer = activePreview(scopedAccount, sonnet, transition);
        return { ...answer, next: { ...answer.next!, model } };
      };
      const saved = roles.find((role) => role.id === agent.role_id)!;
      await page.clock.setFixedTime(new Date(readAt));
      await open(page, "ru", 390, {
        accounts: [scopedAccount],
        planOf: [scopedAccount],
        roles: [{ ...saved, model }],
        previews: {
          new: scopedPreview("start"),
          resume: scopedPreview("resume"),
        },
        terminal: {
          ...source,
          state: "running",
          accounts: [
            {
              client: scopedAccount.client,
              account_id: scopedAccount.id,
              resolved_by: "explicit",
            },
          ],
          agent: {
            ...agent,
            client: scopedAccount.client,
            model,
            state: "waiting_input",
            limit: null,
            notes: [],
          },
        },
      });
      const plan = page.locator(".account-plan-usage");
      const left = plan.getByText(
        "У аккаунта осталось меньше 1 % (неделя, Sonnet)",
        {
          exact: true,
        },
      );
      await expect(left).toBeVisible();
      await expect(
        plan.getByText(
          "Израсходовано 24 % при пределе проекта 30 % (неделя, Sonnet)",
          { exact: true },
        ),
      ).toBeVisible();
      if (process.env.ADE_1055_REVIEW_FRAMES === "1") {
        await left.scrollIntoViewIfNeeded();
        await shot(page, {
          path: info.outputPath("ade-1055-plan-scoped-ru-390.png"),
          animations: "disabled",
        });
      }
      await expect(
        page
          .locator(".role-tab-facts")
          .getByText("неделя (Sonnet): осталось меньше 1 %", { exact: true }),
      ).toBeVisible();
      if (process.env.ADE_1055_REVIEW_FRAMES === "1") {
        await shot(page, {
          path: info.outputPath("ade-1055-role-header-scoped-ru-390.png"),
          animations: "disabled",
        });
      }
    },
  );

  const toneAccounts = [
    { account: measured, left: 12, tone: "warn" },
    { account: unknown, left: 4, tone: "danger" },
    { account: spent, left: 0, tone: "danger" },
  ] as const;
  const accounts = toneAccounts.map(({ account, left }): Common_Account => ({
    ...account,
    limits: {
      source: "codex_app_server",
      verdict: left === 0 ? "full" : "room",
      read_at: readAt,
      windows: [{ ...week, used_percent: 100 - left, reached: left === 0 }],
    },
  }));
  const toneScene = {
    ...scene,
    accounts,
    planOf: accounts,
    usageLimits: usageFor(accounts),
  };

  async function expectTone(
    target: Locator,
    property: "color" | "background-color" | "stroke",
    value: string,
  ) {
    const color = await target.evaluate((element, value) => {
      const probe = document.createElement("span");
      probe.hidden = true;
      probe.style.color = value;
      element.ownerDocument.body.append(probe);
      const color = getComputedStyle(probe).color;
      probe.remove();
      return color;
    }, value);
    await expect(target).toHaveCSS(property, color);
  }

  test(
    "ADE-1055 Limits shows a visible danger bar at one percent left",
    {
      annotation: {
        type: "why-engines",
        description:
          "Both engines must render the minimum visible fill on a phone.",
      },
    },
    async ({ page }) => {
      const low: Common_Account = {
        ...measured,
        limits: {
          source: "codex_app_server",
          verdict: "room",
          read_at: readAt,
          windows: [{ ...week, used_percent: 99 }],
        },
      };
      const accounts = [low, spent];
      await page.clock.setFixedTime(new Date(readAt));
      await open(
        page,
        "ru",
        390,
        {
          ...scene,
          accounts,
          planOf: accounts,
          usageLimits: usageFor(accounts),
        },
        "agents",
      );
      await page.goto("/?section=limits");
      const row = (id: string) =>
        page.locator(`.usage-account-summary[data-account="${id}"]`);
      const remaining = row(low.id);
      await expect(remaining.locator(".usage-percent")).toHaveText(
        "осталось 1 %",
      );
      const fill = remaining.locator(".ov-bar-fill");
      await expectTone(fill, "background-color", "var(--danger)");
      const width = await fill.evaluate(
        (element) => element.getBoundingClientRect().width,
      );
      expect(width, "the 1% fill is at least 4px wide").toBeGreaterThanOrEqual(
        4,
      );
      await expect(row(spent.id).locator(".ov-bar-fill")).toHaveCSS(
        "width",
        "0px",
      );
    },
  );

  test("ADE-1055 Limits has an empty danger bar and consistent warning colours @webkit", async ({
    page,
  }, info) => {
    await page.clock.setFixedTime(new Date(readAt));
    await open(page, "ru", 390, toneScene, "agents");
    await page.goto("/?section=limits");
    const row = (id: string) =>
      page.locator(`.usage-account-summary[data-account="${id}"]`);
    const exhausted = row(spent.id);
    const bar = exhausted.locator(".ov-bar");
    await expect(bar.locator(".ov-bar-fill")).toHaveCSS("width", "0px");
    await expectTone(
      bar,
      "background-color",
      "color-mix(in srgb, var(--danger) 40%, transparent)",
    );
    const note = exhausted.getByText("исчерпан", { exact: true });
    await expect(note).toBeVisible();
    await expectTone(note, "color", "var(--danger)");
    await expect(exhausted.locator(".usage-window-text")).toHaveText(
      "исчерпан, сброс 31 дек., 08:00",
    );
    for (const { account, left, tone } of toneAccounts.slice(0, 2)) {
      const limit = row(account.id);
      await expect(limit.locator(".usage-percent")).toHaveText(
        `осталось ${left} %`,
      );
      await expectTone(
        limit.locator(".ov-bar-fill"),
        "background-color",
        `var(--${tone})`,
      );
    }
    await shot(page, {
      path: info.outputPath("ade-1055-quota-tones-limits-ru-390.png"),
      animations: "disabled",
    });
    await row(measured.id).locator("[data-usage-row]").click();
    await expect(page.locator(".usage-account-detail")).toContainText(
      /расход за 30\u00a0д/u,
    );
  });

  test("ADE-1055 the account plan has an empty danger ring and consistent warning colours @webkit", async ({
    page,
  }, info) => {
    await page.clock.setFixedTime(new Date(readAt));
    await open(page, "ru", 390, toneScene, "agents");
    await page.goto(
      `/?project=${teamProject.id}&tab=settings#project-account-plan`,
    );
    const plan = page.locator("#project-account-plan");
    const ring = (id: string) =>
      plan.locator(`[data-account="${id}"] .ov-limit-window`);
    const exhausted = ring(spent.id);
    await expect(exhausted).toHaveAccessibleName(
      "Неделя, исчерпан, сброс 31 дек., 08:00",
    );
    const fill = exhausted.locator(".ov-limit-fill");
    await expect(fill).toHaveAttribute("stroke-dasharray", "0 100");
    await expect(fill).toHaveCSS("visibility", "hidden");
    const track = exhausted.locator(".ov-limit-track");
    await expect(track).toHaveCSS("stroke-opacity", "0.4");
    await expectTone(track, "stroke", "var(--danger)");
    await expectTone(
      exhausted.getByText(/^исчерпан$/),
      "color",
      "var(--danger)",
    );
    for (const { account, left, tone } of toneAccounts.slice(0, 2)) {
      const limit = ring(account.id);
      await expect(limit.locator(".ov-limit-value")).toHaveText(`${left} %`);
      await expectTone(
        limit.locator(".ov-limit-fill"),
        "stroke",
        `var(--${tone})`,
      );
    }
    await ring(measured.id).scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath("ade-1055-quota-tones-plan-ru-390.png"),
      animations: "disabled",
      fullPage: true,
    });

    await page.goto(`/?project=${teamProject.id}`);
    const overview = page.getByRole("region", {
      name: ru.overview.limits.title,
    });
    await overview
      .getByRole("button", {
        name: ru.team.tasks.showAll(accounts.length),
        exact: true,
      })
      .click();
    const spentWord = overview
      .locator(`[data-account="${spent.id}"] .ov-limit-window`)
      .getByText("исчерпан", { exact: true });
    await expect(spentWord).toBeVisible();
    await expectTone(spentWord, "color", "var(--danger)");
  });
});

test("ADE-1021 the plan has one Check when its automatic and move previews name the same account @webkit", async ({
  page,
}) => {
  await addLateAnswers(page);
  const now = Date.now();
  const readAt = new Date(now).toISOString();
  const resetsAt = new Date(now + 60 * 60 * 1000).toISOString();
  const active = { ...own, kind: "subscription", overage: "none" } as const;
  const spare = {
    ...planned,
    label: "Willow",
    kind: "subscription",
    overage: "unknown",
    extra_charges: undefined,
  } as const;
  const blocked: Preview = {
    ...preview(null, "resume"),
    active: { account_id: active.id, client: active.client },
    charge_check: { account_id: spare.id, remaining_percent: 90 },
    reason: "metered",
  };
  await open(page, "en", 390, {
    accounts: [active, spare],
    planOf: [active, spare],
    previews: { new: blocked, resume: blocked },
    automaticPlan: {
      ...preview(null, "start"),
      automatic_accounts: [
        { account_id: active.id, reason: null, charge_note: null },
        { account_id: spare.id, reason: "metered", charge_note: "unchecked" },
      ],
    },
    usageLimits: {
      as_of: readAt,
      fresh_ms: 600_000,
      next_change_at: null,
      accounts: [
        {
          account_id: active.id,
          client: active.client,
          label: active.label,
          kind: active.kind,
          is_default: true,
          sign_in: "configured",
          place: "bound",
          projects: [
            {
              project_id: teamProject.id,
              name: teamProject.name,
              relations: ["bound", "allowed"],
            },
          ],
          reading: {
            state: "fresh",
            source: "codex_app_server",
            read_at: readAt,
            completeness: "complete",
            headline: "seven_day",
            windows: [
              {
                name: "seven_day",
                class: "week",
                state: "current",
                used_percent: 95,
                reached: false,
                resets_at: resetsAt,
                window_minutes: 10_080,
                ends_at: resetsAt,
                ends_by: "reset",
              },
            ],
          },
        },
      ],
    },
  });
  await page.goto(
    `/?project=${teamProject.id}&tab=settings#project-account-plan`,
  );
  const plan = page.locator("#project-account-plan");
  await expect(
    plan.getByText(
      "90% is left on “Willow”. adehq needs to check extra charges before moving there.",
      { exact: true },
    ),
  ).toBeVisible();
  const check = plan.getByRole("button", {
    name: en.accounts.extraCharges.check,
    exact: true,
  });
  await expect(check).toHaveCount(1);
  await holdAnswers(page, "account.read_limits");
  await check.click();
  await answerIsLate(page);
  await answerWith(page, "account.read_limits", {
    account_id: spare.id,
    reading: null,
  } satisfies Result<"account.read_limits">);
  await releaseAnswers(page);
  await expect(
    page
      .getByRole("dialog")
      .getByRole("group", { name: spare.label, exact: true }),
  ).toBeVisible();
  const reads = await page.evaluate(() =>
    (
      window as unknown as { ADE_CHARGE_READS: () => unknown[] }
    ).ADE_CHARGE_READS(),
  );
  expect(reads).toEqual([{ account_id: spare.id }]);
});

// ADE-1021: one 390 px frame in each language for each answer to the same named check.
for (const overage of ["possible", "none"] as const) {
  for (const language of ["ru", "en"] as const) {
    test(`ADE-1021 move notice after ${overage} ${language}`, async ({
      page,
    }, info) => {
      await addLateAnswers(page);
      const words = catalogs[language];
      const checkedAt = new Date().toISOString();
      const active: Common_Account = {
        ...own,
        label: "Juniper",
        overage: "none",
        limits: {
          source: "codex_app_server",
          verdict: "room",
          read_at: checkedAt,
          windows: [
            {
              name: "seven_day",
              used_percent: 99,
              resets_at: until,
              window_minutes: 10_080,
              reached: false,
            },
          ],
        },
      };
      const spare: Common_Account = {
        ...planned,
        label: "Willow",
        overage: "unknown",
        extra_charges: undefined,
      };
      const binding = { account_id: active.id, client: active.client };
      const blocked: Preview = {
        ...preview(null, "resume"),
        active: binding,
        reason: "metered",
        skipped: [{ account_id: spare.id, reason: "metered" }],
        charge_check: { account_id: spare.id, remaining_percent: 90 },
      };
      const view = await open(page, language, 390, {
        accounts: [active, spare],
        planOf: [active, spare],
        previews: { new: blocked, resume: blocked },
      });
      const notices = page.locator(".role-tab-limit");
      const check = notices.getByRole("button", {
        name: words.accounts.extraCharges.check,
        exact: true,
      });
      await holdAnswers(page, "account.read_limits");
      await check.click();
      await answerIsLate(page);
      await answerWith(page, "account.read_limits", {
        account_id: spare.id,
        reading: null,
      } satisfies Result<"account.read_limits">);
      await answerWith(page, "account.plan.preview", {
        ...preview(overage === "none" ? spare : null, "resume"),
        active: binding,
        reason: overage === "possible" ? "metered" : null,
        skipped:
          overage === "possible"
            ? [
                {
                  account_id: spare.id,
                  reason: "metered",
                  remaining_percent: 90,
                },
              ]
            : [],
      } satisfies Preview);
      await publishEvent(page, "account.updated", 10, {
        account: {
          ...spare,
          overage,
          extra_charges: {
            source: "codex_credits",
            checked_at: checkedAt,
            last_known: {
              checked_at: checkedAt,
              source: "codex_credits",
              overage,
            },
          },
        } satisfies Common_Account,
      });
      await releaseAnswers(page);
      const dialog = page.getByRole("dialog");
      await expect(
        dialog.getByText(
          overage === "possible"
            ? words.accounts.extraCharges.creditsMayBeSpent(checkedAt)
            : words.accounts.extraCharges.checked(checkedAt),
        ),
      ).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(dialog).toHaveCount(0);

      const line =
        overage === "none"
          ? language === "ru"
            ? "Продолжится на «Willow»"
            : "Continues on “Willow”"
          : language === "ru"
            ? "Лимит «Juniper» почти кончился. На «Willow» осталось 90 %, но возможна доплата."
            : "The limit on “Juniper” is nearly used up. 90% is left on “Willow”, but extra charges are possible.";
      const notice = notices.getByText(line, { exact: true });
      await expect(notice).toBeInViewport({ ratio: 1 });
      await expect(check).toHaveCount(0);
      expect(await view.changes()).toEqual([]);
      await shot(page, {
        path: info.outputPath(`ade-1021-${language}-390-move-${overage}.png`),
      });
    });
  }
}

function moveCheckReviewScene() {
  const active: Common_Account = {
    ...own,
    label: "Juniper",
    overage: "none",
    limits: {
      source: "codex_app_server",
      verdict: "room",
      read_at: new Date().toISOString(),
      windows: [
        {
          name: "seven_day",
          used_percent: 99,
          resets_at: until,
          window_minutes: 10_080,
          reached: false,
        },
      ],
    },
  };
  const spare: Common_Account = {
    ...planned,
    label: "Willow",
    overage: "unknown",
    extra_charges: undefined,
  };
  const blocked: Preview = {
    ...preview(null, "resume"),
    active: { account_id: active.id, client: active.client },
    reason: "metered",
    skipped: [{ account_id: spare.id, reason: "metered" }],
    charge_check: { account_id: spare.id, remaining_percent: 90 },
  };
  return { active, spare, blocked };
}

test(
  "ADE-1021 an expired program warning offers Check again for its measured spare",
  {
    annotation: {
      type: "why-engines",
      description:
        "The move notice and its Check button must return on desktop and phone.",
    },
  },
  async ({ page }) => {
    const { active, spare, blocked } = moveCheckReviewScene();
    const checkedAt = new Date(Date.now() - 6 * 60_000).toISOString();
    const stale: Common_Account = {
      ...spare,
      overage: "possible",
      extra_charges: {
        source: "codex_credits",
        last_known: {
          source: "codex_credits",
          checked_at: checkedAt,
          overage: "possible",
        },
      },
    };
    const fresh = {
      ...stale,
      extra_charges: {
        ...stale.extra_charges,
        checked_at: new Date().toISOString(),
      },
    };
    await addLateAnswers(page);
    await open(page, "en", 390, {
      accounts: [active, fresh],
      planOf: [active, fresh],
      previews: { new: blocked, resume: blocked },
    });
    const notice = page.locator(".role-tab-limit");
    const check = notice.getByRole("button", {
      name: en.accounts.extraCharges.check,
      exact: true,
    });
    await expect(page.locator(".role-tab-header")).toBeVisible();
    await expect(check).toHaveCount(0);
    await publishEvent(page, "account.updated", 10, { account: stale });
    await expect(
      notice.getByText(
        `${en.core.launchAccount.currentLimitNearlyUsed(active.label)} ${en.core.launchAccount.moveChecksProgram(spare.label, "90%")}`,
        { exact: true },
      ),
    ).toBeVisible();
    await expect(check).toHaveCount(1);
  },
);

test(
  "ADE-1021 the move notice uses the running role's observed model",
  {
    annotation: {
      type: "why-engines",
      description:
        "The same model window determines the desktop and phone tab notice.",
    },
  },
  async ({ page }) => {
    const { active, spare, blocked } = moveCheckReviewScene();
    const model = "gpt-5.6";
    const source = terminals[0]!;
    const agent = source.agent!;
    const scoped: Common_Account = {
      ...active,
      limits: {
        ...active.limits!,
        windows: [{ ...active.limits!.windows[0]!, model }],
      },
    };
    await open(page, "en", 390, {
      accounts: [scoped, spare],
      planOf: [scoped, spare],
      previews: { new: blocked, resume: blocked },
      terminal: {
        ...source,
        state: "running",
        accounts: [resolvedLaunch(scoped, "explicit").binding],
        agent: {
          ...agent,
          client: "codex",
          state: "waiting_input",
          model: null,
          observed_model: model,
          limit: null,
        },
      },
    });
    await expect(
      page
        .locator(".role-tab-limit")
        .getByText(
          `${en.core.launchAccount.currentLimitNearlyUsed(active.label)} ${en.core.launchAccount.moveChecksProgram(spare.label, "90%")}`,
          { exact: true },
        ),
    ).toBeVisible();
  },
);

const antigravitySubscription: Common_Account = {
  ...account("Antigravity Work", 8),
  client: "antigravity",
  overage: "unknown",
  sign_in: { ...claude.sign_in, method: null },
};

for (const kind of ["new role", "project agent"] as const)
  test(
    `ADE-1023 warns about Google Cloud on the ${kind} launch order account`,
    { tag: "@nightly-webkit" },
    async ({ context }) => {
      const googleCloud = {
        ...antigravitySubscription,
        antigravity_google_cloud: true,
      };
      for (const language of ["ru", "en"] as const) {
        const page = await context.newPage();
        try {
          const form = await openPlanForm(page, kind, language, {
            also: googleCloud,
            unplanned: true,
            previews: {
              new: preview(null, "start"),
              resume: preview(null, "resume"),
            },
            resolveAntigravity: {
              account: googleCloud,
              binding: {
                client: "antigravity",
                account_id: googleCloud.id,
                resolved_by: "client_default",
              },
            },
          });
          await form.pick(form.client, "Antigravity");
          await expect(
            page.getByText(catalogs[language].core.antigravityRoute.warning, {
              exact: true,
            }),
          ).toBeVisible();
        } finally {
          await page.close();
        }
      }
    },
  );

for (const kind of ["new role", "project agent"] as const)
  test(
    `ADE-1023 the ${kind} shows Google Cloud when the active account changes`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const agy = { ...antigravitySubscription, is_default: true };
      const form = await openPlanForm(page, kind, "ru", {
        also: agy,
        unplanned: true,
        previews: {
          new: preview(null, "start"),
          resume: preview(null, "resume"),
        },
        resolveAntigravity: resolvedLaunch(agy, "client_default"),
      });
      await form.pick(form.client, "Antigravity");
      const warning = page.getByText(ru.core.antigravityRoute.warning, {
        exact: true,
      });
      await expect(form.start).toBeEnabled();
      await expect(warning).toHaveCount(0);
      await publishEvent(page, "account.updated", 800, {
        account: { ...agy, antigravity_google_cloud: true },
      });
      await expect(warning).toBeVisible();
      await form.pick(form.client, "Codex");
      await expect(warning).toHaveCount(0);
    },
  );

test(
  "ADE-1023 a waiting role warns only for the picked Google Cloud account",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const google = {
      ...antigravitySubscription,
      antigravity_google_cloud: true,
    };
    const usual = {
      ...antigravitySubscription,
      id: chosen.id,
      label: "Antigravity Home",
      overage: "none" as const,
    };
    const role = { ...upperRole, client: google.client };
    const view = await open(
      page,
      "ru",
      800,
      {
        accounts: [usual, google],
        roles: [role],
        planOf: [usual, google],
        previews: {
          // A waiting role shows the picker when the plan cannot name an account.
          new: { ...preview(null, "start"), reason: "no_eligible_option" },
          resume: preview(usual, "resume"),
        },
        resolves: true,
        unusable: {},
      },
      "agents",
    );
    const { row } = waitingRow(page, "ru", role);
    const account = row.getByRole("combobox", {
      name: ru.wizard.core.pickAccount,
      exact: true,
    });
    const warning = row.getByText(ru.core.antigravityRoute.warning, {
      exact: true,
    });
    await expect(warning).toHaveCount(0);
    await account.click();
    await page.getByRole("option", { name: google.label, exact: true }).click();
    await expect(warning).toBeVisible();
    await account.click();
    await page.getByRole("option", { name: usual.label, exact: true }).click();
    await expect(warning).toHaveCount(0);
    expect(await view.changed()).toEqual([]);
  },
);

test(
  "ADE-1023 Replace warns for a Google Cloud account in the project plan",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const google = {
      ...antigravitySubscription,
      antigravity_google_cloud: true,
    };
    const usual = {
      ...antigravitySubscription,
      id: chosen.id,
      label: "Antigravity Home",
    };
    const view = await open(page, "ru", 800, {
      accounts: [own, google, usual],
      planOf: [own, google, usual],
      previews: byPlan,
    });
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    const panel = page.locator(".handover-panel");
    const warning = panel.getByText(ru.core.antigravityRoute.warning, {
      exact: true,
    });
    await expect(warning).toHaveCount(0);
    await panel
      .getByRole("combobox", { name: view.handover.client, exact: true })
      .click();
    await page.getByRole("option", { name: "Antigravity" }).click();
    const field = panel.getByRole("combobox", {
      name: view.handover.account,
      exact: true,
    });
    await field.click();
    await page.getByRole("option", { name: google.label, exact: true }).click();
    await expect(warning).toBeVisible();
    await field.click();
    await page.getByRole("option", { name: usual.label, exact: true }).click();
    await expect(warning).toHaveCount(0);
    expect(await view.changed()).toEqual([]);
  },
);

test(
  "ADE-1023 the palette restart question warns about the Google Cloud account",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const google = {
      ...antigravitySubscription,
      antigravity_google_cloud: true,
    };
    const view = await open(page, "en", 800, {
      accounts: [own, google],
      planOf: [own, google],
      previews: {
        new: preview(google, "start"),
        resume: preview(own, "resume"),
      },
    });
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: en.shell.palette.title });
    const label = en.actions.labels.roleRestart;
    await palette.getByRole("combobox").fill(label);
    await palette.getByRole("option", { name: label, exact: true }).click();
    const question = page.locator(".core-confirm");
    await expect(
      question.getByText(en.core.antigravityRoute.warning, { exact: true }),
    ).toBeVisible();
    await expect(
      question.getByRole("button", { name: view.role.cancel, exact: true }),
    ).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(question).toHaveCount(0);
    expect(await view.relaunches()).toEqual([]);
  },
);

const googleCloudRestart = {
  ...antigravitySubscription,
  label: "Google Cloud account",
  antigravity_google_cloud: true,
};

test(
  "ADE-1023 a menu New session warning focuses Cancel after a cancelled Stop",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await open(page, "ru", 800, {
      accounts: [own, googleCloudRestart],
      planOf: [own, googleCloudRestart],
      previews: {
        new: preview(googleCloudRestart, "start"),
        resume: preview(own, "resume"),
      },
    });
    const question = page.locator(".core-confirm");
    const cancel = question.getByRole("button", {
      name: view.role.cancel,
      exact: true,
    });
    await page
      .locator(".role-tab-lead")
      .getByRole("button", { name: view.role.stop, exact: true })
      .click();
    await cancel.click();
    await expect(question).toHaveCount(0);

    await view.openMenu();
    await view.menu.getByRole("button", { name: view.role.newSession }).click();
    await expect(
      question.getByText(ru.core.antigravityRoute.warning, { exact: true }),
    ).toBeVisible();
    await expect(cancel).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(question).toHaveCount(0);
    expect(await view.changed()).toEqual([]);
  },
);

async function runningAntigravity(
  page: Page,
  account?: Common_Account,
  newAccount: Common_Account = googleCloudRestart,
) {
  const stopped = legacyStopped(true);
  const terminal: Common_Terminal = {
    ...stopped,
    state: "running",
    accounts: account ? [resolvedLaunch(account, "role").binding] : [],
    agent: {
      ...stopped.agent,
      client: "antigravity",
      model: "gemini-4-neon-high",
      state: "waiting_input",
      session: { ...stopped.agent.session, client: "antigravity" },
    },
  };
  return open(page, "ru", 800, {
    terminal,
    previews: byPlan,
    unplanned: true,
    resolves: true,
    accounts: [
      own,
      newAccount,
      ...(account && account.id !== newAccount.id ? [account] : []),
    ],
    roles: [
      {
        ...savedLegacyRole(terminal),
        client: "antigravity",
        model: "gemini-4-neon-high",
      },
    ],
    resolveAntigravity: resolvedLaunch(newAccount, "role"),
  });
}

async function paletteRelaunch(page: Page, session: "new" | "resume") {
  await page.keyboard.press("Control+K");
  const palette = page.getByRole("dialog", { name: ru.shell.palette.title });
  const label =
    session === "new"
      ? ru.actions.labels.roleRestart
      : ru.terminal.role.restartSession;
  await palette.getByRole("combobox").fill(label);
  await palette.getByRole("option", { name: label, exact: true }).click();
  return page.locator(".core-confirm");
}

for (const session of ["new", "resume"] as const) {
  test(
    `ADE-1023 unplanned palette ${session} names the Google Cloud account before stopping`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      // A new session chooses a different account. Resuming uses the account already on the tab.
      const view = await runningAntigravity(
        page,
        session === "new"
          ? {
              ...antigravitySubscription,
              id: "12345678-0000-7000-8000-123456789abc",
            }
          : googleCloudRestart,
      );
      const question = await paletteRelaunch(page, session);
      await expect(
        question.getByText(ru.core.antigravityRoute.warning, { exact: true }),
      ).toBeVisible();
      await expect(
        question.getByText(
          session === "new"
            ? view.words.startsOn(
                googleCloudRestart.label,
                view.words.roleAccount,
              )
            : view.words.continuesOn(
                googleCloudRestart.label,
                view.words.roleAccount,
              ),
          { exact: true },
        ),
      ).toBeVisible();
      expect(await view.relaunches()).toEqual([]);
      await question
        .getByRole("button", {
          name: view.role.confirmYes(
            session === "new" ? view.role.newSession : view.role.restartSession,
          ),
        })
        .click();
      await expect
        .poll(view.relaunches)
        .toMatchObject([{ session, expect_account_id: googleCloudRestart.id }]);
    },
  );
}

test(
  "ADE-1023 an unplanned palette restart waits until the account is known",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addLateAnswers(page);
    const view = await runningAntigravity(page, antigravitySubscription);
    await holdAnswers(page, "account.resolve");
    const question = await paletteRelaunch(page, "new");
    const confirm = question.getByRole("button", {
      name: view.role.confirmYes(view.role.newSession),
    });
    await answerIsLate(page);
    await expect(confirm).toBeDisabled();
    expect(await view.relaunches()).toEqual([]);
    await releaseAnswers(page);
    await expect(
      question.getByText(ru.core.antigravityRoute.warning, { exact: true }),
    ).toBeVisible();
    await expect(confirm).toBeEnabled();
    await publishEvent(page, "account.updated", 800, {
      account: { ...googleCloudRestart, antigravity_google_cloud: false },
    });
    await expect(
      question.getByText(ru.core.antigravityRoute.warning, { exact: true }),
    ).toHaveCount(0);
    await expect(confirm).toBeEnabled();
    expect(await view.relaunches()).toEqual([]);
  },
);

test(
  "ADE-1023 plain Antigravity resume does not name the registered default",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await runningAntigravity(page);
    const question = await paletteRelaunch(page, "resume");
    await expect(question.getByText(googleCloudRestart.label)).toHaveCount(0);
    await expect(
      question.getByText(ru.core.antigravityRoute.warning, { exact: true }),
    ).toHaveCount(0);
    await question
      .getByRole("button", {
        name: view.role.confirmYes(view.role.restartSession),
      })
      .click();
    await expect.poll(view.relaunches).toHaveLength(1);
    const [request] = await view.relaunches();
    expect(request).toMatchObject({ session: "resume" });
    expect(request).not.toHaveProperty("account_id");
    expect(request).not.toHaveProperty("expect_account_id");
  },
);

test(
  "ADE-1023 unplanned replacement with Codex drops the outgoing Google Cloud warning",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const view = await runningAntigravity(page, googleCloudRestart);
    await view.openMenu();
    await view.menu
      .getByRole("button", {
        name: view.handover.menuWithoutAccount,
        exact: true,
      })
      .click();
    const panel = page.locator(".handover-panel");
    const warning = panel.getByText(ru.core.antigravityRoute.warning, {
      exact: true,
    });
    await expect(warning).toBeVisible();
    await panel
      .getByRole("combobox", { name: view.handover.client, exact: true })
      .click();
    await page.getByRole("option", { name: "Codex", exact: true }).click();
    await expect(warning).toHaveCount(0);
    expect(await view.relaunches()).toEqual([]);
  },
);

test(
  "ADE-1023 a late Google Cloud warning stays above Start without moving it during a press",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const googleCloud = {
      ...antigravitySubscription,
      antigravity_google_cloud: true,
    };
    const form = await openPlanForm(page, "new role", "ru", {
      also: googleCloud,
      unplanned: true,
      previews: {
        new: preview(null, "start"),
        resume: preview(null, "resume"),
      },
      resolveAntigravity: {
        account: googleCloud,
        binding: {
          client: "antigravity",
          account_id: googleCloud.id,
          resolved_by: "client_default",
        },
      },
    });
    const op = "account.resolve";
    await holdAnswers(page, op);
    await form.pick(form.client, "Antigravity");
    await answerIsLate(page);
    const answers = await receivedTimes(page, op);
    const warning = page.getByText(ru.core.antigravityRoute.warning, {
      exact: true,
    });
    const moved = await pressThroughAnswer(page, form.start, async () => {
      await expect.poll(() => receivedTimes(page, op)).toBeGreaterThan(answers);
      await expect(warning).toHaveCount(0);
    });
    expect(moved).toBeLessThan(1);
    expect(await form.view.changed()).toEqual([]);
    await expect(warning).toBeVisible();
    const notice = (await warning.boundingBox())!;
    const button = (await form.start.boundingBox())!;
    expect(notice.y + notice.height).toBeLessThanOrEqual(button.y);
    await form.start.click();
    await expect.poll(form.view.changed).toEqual(["agent.start"]);
  },
);

test(
  "ADE-1023 an unplanned waiting Antigravity role can check unanswered charges",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const agy = antigravitySubscription;
    const role = { ...legacySavedPm, client: agy.client, model: null };
    const text = ru.accounts.extraCharges;
    await open(
      page,
      "ru",
      800,
      {
        accounts: [agy],
        roles: [role],
        previews: byPlan,
        unplanned: true,
        resolves: true,
        resolveAntigravity: resolvedLaunch(agy, "role"),
      },
      "agents",
      false,
    );
    const card = waitingRow(page, "ru", role).row.locator(".saved-role-start");
    await expect(
      card.getByText(ru.core.launchAccount.overageUnknown(agy.label), {
        exact: true,
      }),
    ).toBeVisible();
    await card.getByRole("button", { name: text.check, exact: true }).click();
    const dialog = page.getByRole("dialog", { name: text.title });
    await expect(dialog.getByRole("group", { name: agy.label })).toBeVisible();
  },
);

test(
  "ADE-1023 a plan missing the Antigravity answer opens the extra charges dialog on a phone",
  { tag: "@nightly-webkit" },
  async ({ context }) => {
    const agy = antigravitySubscription;
    const role: Common_AdapterRole = { ...upperRole, client: agy.client };
    const unanswered: Preview = {
      ...preview(null, "start"),
      reason: "no_eligible_option",
      skipped: [{ account_id: agy.id, reason: "metered" }],
    };
    const allowed = preview(agy, "start");
    for (const language of ["ru", "en"] as const) {
      const page = await context.newPage();
      const text = catalogs[language].accounts.extraCharges;
      try {
        await addLateAnswers(page);
        const view = await open(
          page,
          language,
          390,
          {
            previews: { new: unanswered, resume: unanswered },
            accounts: [agy],
            planOf: [agy],
            roles: [role],
          },
          "agents",
        );
        const { row, start } = waitingRow(page, language, role);
        const card = row.locator(".saved-role-start");
        const check = card.getByRole("button", {
          name: text.check,
          exact: true,
        });
        await expect(check).toBeVisible();
        await expect(
          card.getByText(text.unchecked, { exact: true }),
        ).toBeVisible();
        expect(await view.changed()).toEqual([]);
        await answerWith(page, "account.read_limits", {
          account_id: agy.id,
          reading: null,
        });
        await check.click();
        const dialog = page.getByRole("dialog", { name: text.title });
        await expect(dialog).not.toContainText(
          catalogs[language].accounts.choice.unseen("Antigravity"),
        );
        const answers = dialog.getByRole("group", {
          name: agy.label,
          exact: true,
        });
        await expect(
          answers.getByRole("radio", { name: text.answers.unknown }),
        ).toBeChecked();
        await answers
          .getByRole("radio", { name: text.answers.none, exact: true })
          .check();
        const confirmed: Common_Account = { ...agy, overage: "none" };
        await answerWith(page, "account.update", { account: confirmed });
        await dialog
          .getByRole("button", { name: text.save, exact: true })
          .click();
        await expect(dialog).toHaveCount(0);
        expect(await view.changes()).toContainEqual({
          op: "account.update",
          args: { account_id: agy.id, overage: "none" },
        });
        await answerWith(page, "account.plan.preview", allowed);
        await publishEvent(page, "account.updated", 2, { account: confirmed });
        await expect(start).toBeEnabled();
        await start.click();
        await expect.poll(view.changed).toContain("agent.start");
        const request = (await view.changes()).find(
          ({ op }) => op === "agent.start",
        )!;
        expect(request.args).toMatchObject({ expect_account_id: agy.id });
        expect(request.args).not.toHaveProperty("account_id");
      } finally {
        await page.close();
      }
    }
  },
);

async function reviewedStoppedPayer(
  page: Page,
  single = false,
  refusals: Refusal[] = [],
) {
  const account: Common_Account = { ...legacyIncluded, overage: "possible" };
  await addLateAnswers(page, "account.resolve");
  const saved = legacyStopped(true);
  const terminal: Common_Terminal = {
    ...saved,
    agent: { ...saved.agent, state: "ended" },
  };
  const view = await open(
    page,
    "ru",
    390,
    {
      unplanned: true,
      previews: byPlan,
      accounts: [account],
      terminal,
      roles: [savedLegacyRole(terminal)],
      refusals,
      ...(single && { project: { ...teamProject, agent_mode: "single" } }),
    },
    single ? "overview" : "terminals",
    false,
  );
  await answerIsLate(page);
  await answerWith(
    page,
    "account.resolve",
    resolvedLaunch(account, "client_default"),
  );
  await releaseAnswers(page);
  const panel = page.locator(
    single
      ? ".project-panel-overview .role-tab-header"
      : ".role-view-terminal .stopped-role",
  );
  await expect(panel.locator(".role-launch-cost")).toHaveText(
    single
      ? view.words.overagePossible(account.label)
      : view.words.narrowOveragePossible,
  );
  return { ...view, account, panel };
}

async function chooseStoppedPalette(
  page: Page,
  action: "roleStart" | "roleRestart" | "roleResume",
) {
  await page.keyboard.press("Control+K");
  const palette = page.getByRole("dialog", { name: ru.shell.palette.title });
  const label = ru.actions.labels[action];
  await palette.getByRole("combobox").fill(label);
  await palette.getByRole("option", { name: label, exact: true }).click();
  await expect(palette).toBeHidden();
}

for (const surface of ["menu", "palette"] as const) {
  test(
    `ADE-1092 r6 a refused start keeps the charge warning in the ${surface}`,
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      const view = await reviewedStoppedPayer(page, false, [
        { code: "account_unusable", details: { reason: "account_held" } },
      ]);
      const start = stoppedCardActions(page).start;
      await start.click();
      await expect(
        page.locator(".stopped-answer").getByRole("alert"),
      ).toBeVisible();
      await expect.poll(view.relaunches).toHaveLength(1);
      if (surface === "menu") {
        await view.openMenu();
        const newSession = view.menu.getByRole("button", {
          name: view.role.newSession,
          exact: true,
        });
        await expect(newSession).toBeEnabled();
        await expect(
          newSession
            .locator("..")
            .getByText(view.words.overagePossible(view.account.label), {
              exact: true,
            }),
          "A launch refusal cannot hide the menu's charge warning",
        ).toBeVisible();
      } else {
        await chooseStoppedPalette(page, "roleRestart");
        await settled(page);
        expect(
          await view.relaunches(),
          "The palette cannot relaunch on a refused card without disclosure",
        ).toHaveLength(1);
        const fresh = view.panel.getByRole("button", {
          name: view.role.newSession,
          exact: true,
        });
        await expect(fresh).toBeFocused();
        await expect(view.panel.locator(".role-launch-cost")).toHaveText(
          view.words.narrowOveragePossible,
        );
        await fresh.click();
        await expect
          .poll(view.relaunches)
          .toMatchObject([
            { session: "resume" },
            { session: "new", expect_account_id: view.account.id },
          ]);
      }
    },
  );
}

for (const [action, session] of [
  ["roleStart", "resume"],
  ["roleRestart", "new"],
  ["roleResume", "resume"],
] as const) {
  test(
    `ADE-1092 r6 single-agent Overview keeps the ${action} payer and session`,
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      const view = await reviewedStoppedPayer(page, true);
      await chooseStoppedPalette(page, action);
      await settled(page);
      await expect(
        page,
        "The palette must keep the single agent on Overview",
      ).toHaveURL(
        (url) =>
          url.searchParams.get("project") === teamProject.id &&
          (url.searchParams.get("tab") ?? "overview") === "overview",
      );
      await expect(
        view.panel,
        "The palette must leave the Overview account and Start in view",
      ).toBeVisible();
      await expect(view.panel.locator(".role-launch-cost")).toHaveText(
        view.words.overagePossible(view.account.label),
      );
      const start = view.panel.getByRole("button", {
        name: session === "new" ? view.role.newSession : view.role.start,
        exact: true,
      });
      await expect(start).toBeFocused();
      expect(await view.relaunches()).toEqual([]);
      await start.click();
      await expect
        .poll(view.relaunches)
        .toMatchObject([{ session, expect_account_id: view.account.id }]);
    },
  );
}

for (const action of ["roleStart", "roleResume"] as const) {
  test(
    `ADE-1092 r6 abandoning a paid New session does not steer ${action}`,
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      const view = await reviewedStoppedPayer(page);
      await chooseStoppedPalette(page, "roleRestart");
      await expect(
        view.panel.getByRole("button", {
          name: view.role.newSession,
          exact: true,
        }),
      ).toBeFocused();
      expect(await view.relaunches()).toEqual([]);
      if (action === "roleResume") {
        await publishEvent(page, "account.updated", 800, {
          account: { ...view.account, overage: "none" },
        });
        await expect(view.panel.locator(".role-launch-cost")).toHaveCount(0);
      }
      await chooseStoppedPalette(page, action);
      if (action === "roleStart") {
        const start = stoppedCardActions(page).start;
        await expect(
          start,
          "An abandoned New session cannot choose the next Start's session",
        ).toBeFocused();
        expect(await view.relaunches()).toEqual([]);
        await start.click();
      }
      await expect
        .poll(view.relaunches, "The next Resume keeps the account it resolved")
        .toMatchObject([
          { session: "resume", expect_account_id: view.account.id },
        ]);
    },
  );
}

for (const client of ["qwen_code", "open_code2"] as const) {
  for (const session of ["new", "resume"] as const) {
    test(
      `ADE-1092 r6 ${client} ${session} waits and names the paid account`,
      { annotation: stoppedCardChargeCoverage },
      async ({ page }) => {
        const account: Common_Account = {
          ...legacyIncluded,
          client,
          kind: "api_key",
          label: client === "qwen_code" ? "Qwen account" : "OpenCode account",
        };
        const model =
          client === "qwen_code"
            ? "qwen3-coder"
            : "anthropic/claude-sonnet-4-6";
        const saved = legacyStopped(true);
        const terminal: Common_Terminal = {
          ...saved,
          state: "running",
          exit: null,
          accounts: [resolvedLaunch(account, "client_default").binding],
          agent: {
            ...saved.agent,
            client,
            model,
            state: "waiting_input",
            session: { ...saved.agent.session, client },
          },
        };
        await addLateAnswers(page, "account.resolve");
        const view = await open(page, "ru", 390, {
          previews: byPlan,
          unplanned: true,
          accounts: [account],
          terminal,
          roles: [{ ...savedLegacyRole(terminal), client, model }],
        });
        await view.openMenu();
        await answerIsLate(page);
        const label =
          session === "new" ? view.role.newSession : view.role.restartSession;
        const item = view.menu.getByRole("button", {
          name: label,
          exact: true,
        });
        await expect
          .soft(item, "The running menu waits until the payer is known")
          .toBeDisabled();
        expect(await view.relaunches()).toEqual([]);
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(account, "client_default"),
        );
        await releaseAnswers(page);
        await item.click();
        const question = page.locator(".core-confirm");
        await expect
          .soft(
            question.getByText(view.words.paidStart, { exact: true }),
            "The confirmation names the paid account before Yes",
          )
          .toBeVisible();
        const cancel = question.getByRole("button", {
          name: view.role.cancel,
          exact: true,
        });
        await expect(
          cancel,
          "A paid restart opens with focus on Cancel",
        ).toBeFocused();
        await page.keyboard.press("Enter");
        await expect(question).toHaveCount(0);
        expect(await view.relaunches()).toEqual([]);
      },
    );
  }
}

test(
  "ADE-1092 Antigravity Resume keeps its own warning while New session is open",
  { annotation: stoppedCardChargeCoverage },
  async ({ page }) => {
    const free = { ...antigravitySubscription, overage: "none" as const };
    const view = await runningAntigravity(page, undefined, free);
    const question = await paletteRelaunch(page, "new");
    await expect(
      question.getByText(
        view.words.startsOn(free.label, view.words.roleAccount),
        {
          exact: true,
        },
      ),
    ).toBeVisible();
    await expect(
      question.getByText(view.words.maybePaidStart, { exact: true }),
    ).toHaveCount(0);
    await view.openMenu();
    const resume = view.menu.getByRole("button", {
      name: view.role.restartSession,
      exact: true,
    });
    await expect(resume).toBeEnabled();
    await expect(
      resume
        .locator("..")
        .getByText(view.words.maybePaidStart, { exact: true }),
      "Resume's menu warning belongs to its own session",
    ).toBeVisible();

    await resume.click();
    await expect(
      question.getByRole("button", {
        name: view.role.confirmYes(view.role.restartSession),
        exact: true,
      }),
    ).toBeEnabled();
    await expect(
      question.getByText(view.words.maybePaidStart, { exact: true }),
    ).toBeVisible();
    await expect(
      question.getByRole("button", { name: view.role.cancel, exact: true }),
    ).toBeFocused();
    expect(await view.relaunches()).toEqual([]);
  },
);

for (const reply of ["known", "error", "timeout"] as const) {
  test(
    `ADE-1092 r6 Antigravity confirmation handles a pending payer then ${reply}`,
    { annotation: stoppedCardChargeCoverage },
    async ({ page }) => {
      await page.clock.install();
      const op = "account.resolve";
      await addLateAnswers(page);
      if (reply === "error") await refuseFromLoad(page, [op]);
      const view = await runningAntigravity(page);
      await expect(
        page.getByRole("list", { name: ru.accounts.start.title, exact: true }),
      ).toBeVisible();
      await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
      await holdAnswers(page, op);
      const question = await paletteRelaunch(page, "new");
      // The palette hands the action to the visible header on an animation frame.
      await page.clock.runFor(100);
      await expect(
        question,
        "The Antigravity restart opens its question",
      ).toBeVisible();
      await answerIsLate(page);
      const yes = question.getByRole("button", {
        name: view.role.confirmYes(view.role.newSession),
        exact: true,
      });
      await expect
        .soft(yes, "Antigravity cannot confirm while finding the account")
        .toBeDisabled();
      await expect(
        question.getByText(ru.terminal.single.limitsLoading, { exact: true }),
        "Antigravity shows that it is finding the account",
      ).toBeVisible();
      await expect(
        question.getByText(view.words.checkingCharges, { exact: true }),
      ).toHaveCount(0);
      await yes.dispatchEvent("click");
      expect(await view.relaunches()).toEqual([]);
      if (reply === "timeout") {
        await page.clock.runFor(4_899);
        await expect(yes).toBeDisabled();
        expect(await view.relaunches()).toEqual([]);
        await page.clock.runFor(101);
      } else {
        await releaseAnswers(page);
      }
      await page.clock.resume();
      const warning =
        reply === "known"
          ? ru.core.antigravityRoute.warning
          : view.words.maybePaidStart;
      await expect(
        question.getByText(warning, { exact: true }),
        "The Antigravity confirmation shows the payer answer or the bounded fallback",
      ).toBeVisible();
      await expect(yes).toBeEnabled();
      await expect(
        question.getByRole("button", { name: view.role.cancel, exact: true }),
      ).toBeFocused();
      expect(await view.relaunches()).toEqual([]);
      if (reply === "known") {
        const renamed = { ...googleCloudRestart, label: "New account name" };
        await publishEvent(page, "account.updated", 800, { account: renamed });
        await expect(
          question.getByText(
            view.words.startsOn(renamed.label, view.words.roleAccount),
            { exact: true },
          ),
          "The question names the live account",
        ).toBeVisible();
        await expect(
          question.getByText(warning, { exact: true }),
        ).toBeVisible();
      }
      await yes.click();
      await expect.poll(view.relaunches).toMatchObject([{ session: "new" }]);
      const [request] = await view.relaunches();
      if (reply === "known")
        expect(request?.expect_account_id).toBe(googleCloudRestart.id);
      else expect(request).not.toHaveProperty("expect_account_id");
      await settled(page);
      expect(await view.relaunches()).toHaveLength(1);
    },
  );
}
