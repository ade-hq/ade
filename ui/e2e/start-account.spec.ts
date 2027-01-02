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
import { expectModelLabel } from "./support/model-label";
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
  resolutionRequests,
  resumePreviewTimes,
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
  unknownLimit?: true;
  /** The previews after the first refusal, when it changes them. */
  after?: Previews;
  /** `hold`: the previews wait for `ADE_NAME_ACCOUNTS`; `refuse`: there are none. */
  naming?: "hold" | "refuse";
  /** Of two reads of the plan sent together the second fails. */
  secondPlanRead?: "refuse";
  limitPolicy?: true;
  /** The core names an account for a client asked about by itself. */
  resolves?: true;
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
  fullLimit?: true;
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
      case "account.limit_policy.get": {
        if (!setup.limitPolicy) throw new Error("Limit policy was not offered");
        const common = { used_percent: 80, action: "move" };
        const isProject = Boolean(
          (args as Args<"account.limit_policy.get">).project_id,
        );
        return result({
          revision: isProject ? 0 : 1,
          default_revision: 1,
          override: isProject ? null : common,
          effective: common,
        });
      }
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
                  "accounts",
                  "account_plan",
                  "agents",
                  ...(setup.fullLimit &&
                  frame.features.includes("confirm_full_limit")
                    ? ["confirm_full_limit"]
                    : []),
                  ...(setup.unknownLimit &&
                  frame.features.includes("confirm_unknown_limit")
                    ? ["confirm_unknown_limit"]
                    : []),
                  ...(setup.usageLimits ? ["usage"] : []),
                  ...(setup.control ? ["control"] : []),
                  ...(setup.models ? ["account_model_catalog"] : []),
                  ...(setup.limitPolicy &&
                  frame.features.includes("account_limit_policy")
                    ? ["account_limit_policy"]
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
        | "usageLimits"
        | "limitPolicy"
        | "fullLimit"
        | "unknownLimit"
      >
    > & { withoutSavedModel?: true },
  /** A tab of the project, or the common «Агенты». */
  tab: "terminals" | "agents" | "common list" = "terminals",
  running = true,
) {
  const source = terminals[0]!;
  const agent = source.agent!;
  const { withoutSavedModel, ...fixture } = scene;
  await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
  await addCoreBridge<Setup>(page, bridge, {
    language,
    project: teamProject,
    accounts: [own, planned, chosen],
    roles: roles
      .filter((role) => role.id === agent.role_id)
      .map((role) => (withoutSavedModel ? { ...role, model: null } : role)),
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
        model: withoutSavedModel ? null : "gpt-5.6",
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
    ...fixture,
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
  { tag: "@nightly-webkit" },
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
        const byDefault =
          catalogs[language].modelPicker.namedDefault("GPT-5.6");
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
      const withoutCatalogue = codex("Codex 4", 4);
      await addLateAnswers(page);
      const view = await open(page, "ru", width, {
        previews: byPlan,
        accounts: [own, planned, chosen, withoutCatalogue],
        models: {
          [own.id]: listed(own),
          [planned.id]: listed(planned),
          [chosen.id]: modelsOf(chosen, { id: "gpt-5.6" }),
        },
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
      await expect(line).toHaveCount(0);
      await expect(model).toHaveText(words.modelPicker.namedDefault("GPT-5.6"));
      await expectModelLabel(model, "GPT-5.6");
      await model.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`ade-582-replacement-ru-${width}.png`),
      });

      // A named account supplies its own default for a new handover.
      await account.click();
      await page.getByRole("option", { name: chosen.label }).click();
      await expect(line).toHaveCount(0);
      await expect(model).toHaveText(words.modelPicker.namedDefault("GPT-5.6"));
      await account.click();
      await page
        .getByRole("option", { name: planned.label, exact: true })
        .click();
      await expect(model).toHaveText(words.modelPicker.namedDefault("GPT-5.5"));
      await expectModelLabel(model, "GPT-5.5");
      await model.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(
          `ade-1140-other-account-saved-model-${width}.png`,
        ),
      });

      const catalogues = await receivedTimes(page, "account.model_options");
      await account.click();
      await page
        .getByRole("option", { name: withoutCatalogue.label, exact: true })
        .click();
      await expect
        .poll(() => receivedTimes(page, "account.model_options"))
        .toBeGreaterThan(catalogues);
      await expect(model).toHaveText(words.modelPicker.default);

      await account.click();
      await page
        .getByRole("option", { name: view.words.byPlan(planned.label) })
        .click();
      await expect(line).toHaveCount(0);
      await expect(model).toHaveText(words.modelPicker.namedDefault("GPT-5.6"));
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

  test(`@webkit Replace names the chosen account's default when the role has no model, ${width}`, async ({
    page,
  }, info) => {
    const words = catalogs.ru;
    const view = await open(page, "ru", width, {
      previews: byPlan,
      withoutSavedModel: true,
      models: {
        [planned.id]: modelsOf(planned, { id: "gpt-5.6" }),
        [chosen.id]: modelsOf(chosen, { id: "gpt-5.5" }),
      },
    });
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.handover.menu, exact: true })
      .click();
    await page
      .getByRole("radio", { name: view.handover.fresh, exact: true })
      .click();
    const account = page.getByRole("combobox", {
      name: view.handover.account,
      exact: true,
    });
    const model = page.getByRole("combobox", {
      name: words.modelPicker.model,
      exact: true,
    });
    await expect(model).toHaveText(words.modelPicker.namedDefault("GPT-5.6"));
    await account.click();
    await page.getByRole("option", { name: chosen.label }).click();
    await expect(account).toContainText(chosen.label);
    await expect(model).toHaveText(words.modelPicker.namedDefault("GPT-5.5"));
    await expect(model.locator(".dropdown-value")).toHaveCSS(
      "text-overflow",
      "clip",
    );
    await expectModelLabel(model, "GPT-5.5");
    await model.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-1140-account-default-${width}.png`),
    });
    await view.submitReplacement();
    await expect.poll(view.relaunches).toHaveLength(1);
    expect((await view.relaunches())[0]).toMatchObject({
      session: "new",
      account_id: chosen.id,
      model: null,
    });
    await shot(page, {
      path: info.outputPath(`ade-1140-account-default-after-${width}.png`),
    });
  });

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
        ...(unplanned ? { unplanned, unusable: { claude_code: refusal } } : {}),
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

  // ADE-1174: news of an account can come while the button is down on a row of an open list.
  for (const [news, when] of [
    [true, "an account's news comes before the release"],
    [false, "nothing comes, the control"],
  ] as const)
    test(
      `A held press on the plan's item of the client list chooses it, ${when}, new role 390`,
      {
        annotation: {
          type: "why-engines",
          description:
            "each engine decides for itself where a click goes when the pressed row is redrawn",
        },
      },
      async ({ page }) => {
        const form = await openPlanForm(page, "new role", "ru", {
          previews: { ...byPlan, new: claudeByPlan },
          byClient: {
            codex: { ...preview(null, "start"), retry_at: today.next },
          },
        });
        const { view, client, account } = form;
        const item = ru.terminal.single.clientByPlan;
        const planLine = form.line("Claude Code", "Opus 5.6");
        await form.pick(client, "Codex");
        await expect(account).toContainText(view.words.byPlanNone);
        await expect(planLine).toHaveCount(0);

        // The closed account list is drawn from the same accounts as the client list.
        const spare = page.locator(
          `.start-account [data-value="${chosen.id}"]`,
        );
        await expect(spare).toContainText(chosen.label);

        await client.click();
        const list = page.getByRole("listbox", {
          name: ru.terminal.single.client,
          exact: true,
        });
        const row = list.getByRole("option", { name: item, exact: true });
        const middle = async () => {
          const box = (await row.boundingBox())!;
          return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
        };
        await row.hover();
        const before = await middle();
        await page.mouse.down();
        if (news) {
          const renamed = { ...chosen, label: "Codex 3 renamed" };
          await publishEvent(page, "account.updated", 2, { account: renamed });
          await expect(spare).toContainText(renamed.label);
        }
        // The item stands where it was pressed, so the release is over it.
        const after = await middle();
        expect(Math.hypot(after.x - before.x, after.y - before.y)).toBeLessThan(
          1,
        );
        await page.mouse.up();

        await expect(client).toHaveText(item);
        await expect(list).toBeHidden();
        await expect(planLine).toBeVisible();
        expect(await view.changed()).toEqual([]);
      },
    );

  test(
    "ADE-1174 a held press on a client icon survives account news, new role 390",
    {
      annotation: {
        type: "why-engines",
        description:
          "each engine decides whether a click survives a replaced press target",
      },
    },
    async ({ page }) => {
      const form = await openPlanForm(page, "new role", "ru", {
        previews: { ...byPlan, new: claudeByPlan },
        byClient: {
          codex: { ...preview(null, "start"), retry_at: today.next },
          claude_code: claudeByPlan,
        },
      });
      const { client, account, view } = form;
      await form.pick(client, "Codex");
      await expect(account).toContainText(view.words.byPlanNone);
      const spare = page.locator(`.start-account [data-value="${chosen.id}"]`);
      await expect(spare).toContainText(chosen.label);
      await client.click();
      const list = page.getByRole("listbox", {
        name: ru.terminal.single.client,
        exact: true,
      });
      const row = list.getByRole("option", {
        name: "Claude Code",
        exact: true,
      });
      const icon = row.locator(".dropdown-icon");
      await expect(icon).toBeVisible();
      const box = (await icon.boundingBox())!;
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await page.mouse.down();
      const renamed = { ...chosen, label: "Codex 3 renamed" };
      await publishEvent(page, "account.updated", 2, { account: renamed });
      await expect(spare).toContainText(renamed.label);
      await page.mouse.up();

      await expect(client).toHaveText("Claude Code");
      await expect(list).toBeHidden();
      expect(await view.changed()).toEqual([]);
    },
  );

  // The list keeps the order in which the accounts came: one removed and added again goes last in
  // its client's group. The sheet of a phone stands on its bottom edge.
  for (const [news, outcome] of [
    ["moved", "chooses it though another account stands under the pointer"],
    ["removed", "chooses nothing and leaves the list open"],
  ] as const)
    test(
      `A held press on an account that is ${news} before the release ${outcome}, new role 390`,
      {
        annotation: {
          type: "why-engines",
          description:
            "each engine decides for itself where a click goes when rows move or leave under the pointer",
        },
      },
      async ({ page }) => {
        const form = await openPlanForm(page, "new role", "ru", {
          previews: byPlan,
        });
        const { view, client, account } = form;
        const item = view.words.byPlan(planned.label);
        await expect(account).toHaveText(item);
        const pressed = news === "moved" ? planned : chosen;

        await account.click();
        const list = page.getByRole("listbox", {
          name: ru.terminal.single.account,
          exact: true,
        });
        const row = (label: string) =>
          list.getByRole("option", { name: label, exact: true });
        const codexRows = () =>
          list
            .getByRole("group", { name: "Codex", exact: true })
            .getByRole("option")
            .evaluateAll((rows) =>
              rows.map((each) => (each as HTMLElement).dataset.value),
            );
        await expect.poll(codexRows).toEqual([own.id, planned.id, chosen.id]);
        await row(pressed.label).hover();
        const box = (await row(pressed.label).boundingBox())!;
        const point = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
        await page.mouse.down();

        const gone = news === "moved" ? own : chosen;
        await publishEvent(page, "account.removed", 2, { account_id: gone.id });
        if (news === "moved")
          await publishEvent(page, "account.added", 3, { account: gone });
        await expect
          .poll(codexRows)
          .toEqual(
            news === "moved"
              ? [planned.id, chosen.id, own.id]
              : [own.id, planned.id],
          );
        // Another account stands where the button went down.
        const under = () =>
          page.evaluate(
            ({ x, y }) =>
              document
                .elementFromPoint(x, y)
                ?.closest<HTMLElement>('[role="option"]')?.dataset.value,
            point,
          );
        await expect
          .poll(under)
          .toBe(news === "moved" ? chosen.id : planned.id);
        await page.mouse.up();

        if (news === "removed") {
          await expect(list).toBeVisible();
          await expect(account).toHaveText(item);
          // The list still takes the next press.
          await row(planned.label).click();
        }
        await expect(list).toBeHidden();
        await expect(account).toHaveText(planned.label);
        await expect(client).toHaveText("Codex");
        expect(await view.changed()).toEqual([]);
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

  // ADE-1125: the client's window stands over the page, so a refusal is said inside it.
  test(
    "ADE-1125 a refused client choice says why inside its window",
    {
      tag: "@webkit",
      annotation: [
        {
          type: "why-widths",
          description: "the window is placed by the width, and frames of both",
        },
      ],
    },
    async ({ context }, info) => {
      for (const width of [390, 1440]) {
        const page = await context.newPage();
        await addLateAnswers(page);
        await refuseFromLoad(page, ["role.set_profile"]);
        await open(page, "ru", width, waits("claude_code"));
        const { panel, field, atLimit } = setting(page, "ru");
        await atLimit.click();
        await field.click();
        await page
          .getByRole("option", {
            name: catalogs.ru.terminal.single.clientByPlan,
            exact: true,
          })
          .click();
        // The words the late answers refuse with.
        const refused = { hasText: "the read failed" };
        const said = page.getByRole("alert").filter(refused);
        await expect(panel.getByRole("alert").filter(refused)).toBeInViewport({
          ratio: 1,
        });
        await expect(said).toHaveCount(1);
        await fits(page, width);
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await shot(page, {
          path: info.outputPath(`ade-1125-client-ru-${width}.png`),
          animations: "disabled",
        });
        // Once the window is closed the page says it.
        await field.press("Escape");
        await expect(panel).toHaveCount(0);
        await expect(said).toHaveCount(1);
        await expect(said).toBeVisible();
        await page.close();
      }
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

  test(
    "ADE-1010 a full account refuses a fresh handover and keeps its account picker",
    { tag: "@chromium" },
    async ({ page }) => {
      const { view, form, account, submit } = await replace(
        page,
        { accounts: [own, planned, chosen], refusals: [refusedChoice] },
        true,
      );
      await form.getByRole("radio", { name: view.handover.fresh }).click();
      await account.click();
      await page
        .getByRole("option", { name: chosen.label, exact: true })
        .click();
      await submit.click();
      await page
        .getByRole("button", {
          name: view.role.confirmYes(view.handover.submit),
          exact: true,
        })
        .click();

      const refusal = form.getByRole("alert");
      await expect(refusal).toContainText(
        view.words.refusedRunning(
          chosen.label,
          view.words.reasons.limitUntil(until),
          true,
        ),
      );
      await expect(page.locator(".full-limit-dialog[open]")).toHaveCount(0);
      await account.click();
      await expect(
        page.getByRole("option", { name: planned.label, exact: true }),
      ).toBeVisible();
      expect(await view.changed()).toEqual(["agent.relaunch"]);
      const request = (await view.relaunches())[0];
      expect(request).toMatchObject({
        session: "new",
        account_id: chosen.id,
        handover: {},
      });
      expect(request).not.toHaveProperty("confirm_full_limit");
    },
  );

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
async function refused(
  page: Page,
  language: Language,
  options: Result<"account.model_options">,
) {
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
  const fetched = options.catalog?.fetched_at;
  const day = fetched ? new Date(fetched) : undefined;
  const dated =
    day &&
    new Intl.DateTimeFormat(catalogs[language].locale, {
      timeStyle: "short",
      ...(day.toDateString() === new Date().toDateString()
        ? {}
        : { dateStyle: "short" }),
      timeZone: await page.evaluate(
        () => Intl.DateTimeFormat().resolvedOptions().timeZone,
      ),
    }).format(day);
  const failure = dated ? words.refreshFailedFrom(dated) : words.refreshFailed;
  await expect(failed).toHaveText(failure);
  await expect(failed).toBeInViewport({ ratio: 1 });
  expect(
    await failed.evaluate(
      (line) =>
        line.scrollWidth <= line.clientWidth &&
        line.scrollHeight <= line.clientHeight,
    ),
    "the sentence is not cut",
  ).toBe(true);
  await expect(page.getByText(failure)).toHaveCount(1);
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
        const snapshot = options();
        const list = await openSmallList(page, language, snapshot, width);
        // Under a listed default, two lines high, the smallest window shows two
        // rows whole and ends in the middle of the next (ADE-884).
        const whole = width === 800 && held !== "the documented names" ? 2 : 3;
        await expect
          .poll(() => list.evaluate(wholeRows))
          .toBeGreaterThanOrEqual(whole);
        expect(
          await refused(page, language, snapshot),
          "in the open menu",
        ).toBeLessThan(1);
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
          if (held === "the documented names") {
            await expect(list.getByRole("option")).toHaveCount(6);
            await expect.poll(() => list.evaluate(wholeRows)).toBe(6);
          } else {
            await expect(list.getByRole("option")).toHaveCount(10);
            await expect
              .poll(() => list.evaluate(wholeRows))
              .toBeGreaterThanOrEqual(6);
          }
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
        const snapshot = options();
        const list = await openSmallList(page, language, snapshot, width);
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
        expect(await refused(page, language, snapshot)).toBeLessThan(1);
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
        await list.evaluate(standsWhole, '[role="option"][data-value="other"]'),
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
    // Default, the family, its exact version and «Другая модель…» all fit.
    await expect(list.getByRole("option")).toHaveCount(4);
    await expect(
      list.getByRole("option", { name: "Claude Opus 5.6", exact: true }),
    ).toHaveAttribute("title", "claude-opus-5-6");
    expect(await list.evaluate((box) => box.style.maxBlockSize)).toBe("");
    // The page's next look at the list, and the press below, bring them all.
    await answerWith(page, "account.model_options", rows);
    await answerWith(page, "account.model_options_refresh", rows);
    await expect(list.getByRole("option")).toHaveCount(12);
    await endsMidRow(list);
    // A refresh that brings nothing adds a sentence under the list.
    await refused(page, "ru", rows);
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
    const model = { ...rows.models[0]!, id: "fixture-provider-model" };
    const more = {
      ...rows,
      default_model: null,
      models: [{ ...model, resolved_id: model.id }, ...rows.models],
    };
    await answerWith(page, "account.model_options", more);
    await expect(list.getByRole("option")).toHaveCount(13);
    await expect(
      list.getByRole("option", { name: model.id, exact: true }),
    ).toHaveAttribute("title", model.id);
    await framesPassed(page);
    expect(await list.evaluate(firstWhole)).toEqual(place);
    // A refresh that is refused adds its sentence, which takes the list's room.
    await answerWith(page, "account.model_options_refresh", more);
    await refused(page, "ru", more);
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
  await scrollForm(page, 120);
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
  await refused(page, "ru", rows);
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

for (const [language, width, overage] of [
  ["ru", 390, "possible"],
  ["ru", 1440, "possible"],
  ["en", 390, "possible"],
  ["ru", 390, "unknown"],
] as const) {
  test(
    `ADE-1226 Show output stays under the pointer ${language} ${width} ${overage}`,
    {
      annotation: [
        {
          type: "why-widths",
          description:
            "A narrow card wraps the cost, a wide one wraps a long account name.",
        },
        {
          type: "why-languages",
          description:
            "Russian and English have different line breaks under the buttons.",
        },
        {
          type: "why-engines",
          description:
            "The pointer must hit Show output after the late answer in both engines.",
        },
      ],
    },
    async ({ page }, info) => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      const account: Common_Account = {
        ...legacyIncluded,
        label:
          width === 1440
            ? "Подписка для длительной работы над проектом и проверки изменений во всех рабочих ветках"
            : legacyIncluded.label,
        overage,
      };
      await addLateAnswers(page, "account.resolve");
      const saved = legacyStopped(false);
      const terminal = {
        ...saved,
        agent: { ...saved.agent, state: "ended" },
      } satisfies Common_Terminal;
      const view = await open(
        page,
        language,
        width,
        {
          previews: byPlan,
          unplanned: true,
          terminal,
          accounts: [account],
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      await answerIsLate(page);
      const tab = page.locator(".project-terminals");
      const card = tab.locator(".role-view-terminal .stopped-role");
      const output = card.getByRole("button", {
        name: catalogs[language].terminal.transcript.show,
        exact: true,
      });
      const start = card.getByRole("button", {
        name: view.role.start,
        exact: true,
      });
      const accountLine = tab.locator("[data-launch-account]");
      const cost = tab.locator(".role-launch-cost");
      const check = tab.getByRole("button", {
        name: catalogs[language].accounts.extraCharges.check,
        exact: true,
      });
      const warning =
        overage === "unknown"
          ? view.words.overageUnknown(account.label)
          : view.words.overagePossible(account.label);
      await expect(accountLine).toHaveCount(0);
      await expect(cost).toHaveCount(0);
      await expect(check).toHaveCount(0);
      await output.scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready);
      const box = (button: Locator) =>
        button.evaluate((element: HTMLButtonElement) => {
          const bounds = element.getBoundingClientRect();
          return {
            x: bounds.x + bounds.width / 2,
            y: bounds.y + bounds.height / 2,
            width: element.offsetWidth,
            height: element.offsetHeight,
          };
        });
      const before = await box(output);
      const startBefore = await box(start);
      const frame = (stage: string) =>
        shot(page, {
          path: info.outputPath(
            `ade-1226-${language}-${width}-${overage}-${stage}.png`,
          ),
        });
      await frame("before");
      await page.mouse.move(before.x, before.y);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(account, "client_default"),
      );
      await releaseAnswers(page);
      await expect(accountLine).toContainText(account.label);
      await expect(cost).toHaveText(warning);
      await expect(check).toHaveCount(overage === "unknown" ? 1 : 0);
      await frame(width === 1440 ? "long-account" : "known");
      expect
        .soft(await box(output), "Show output stays under the pointer")
        .toEqual(before);
      expect
        .soft(await box(start), "Start stays in place")
        .toEqual(startBefore);
      await page.mouse.down();
      await page.mouse.up();
      await expect
        .soft(
          card.getByRole("button", {
            name: catalogs[language].terminal.transcript.hide,
            exact: true,
          }),
        )
        .toHaveAttribute("aria-expanded", "true");
      expect(await view.relaunches()).toEqual([]);
      await expect.soft(card.locator("[data-launch-account]")).toHaveCount(1);
      await expect.soft(card.locator(".role-launch-cost")).toHaveCount(1);
      if (overage === "unknown") {
        await expect
          .soft(card.locator(".role-launch-cost + button").and(check))
          .toBeVisible();
        await expect
          .soft(
            tab.locator(".role-tab-header").getByRole("button", {
              name: catalogs[language].accounts.extraCharges.check,
              exact: true,
            }),
          )
          .toHaveCount(0);
      }
      await expect(
        tab
          .locator(".role-tab-header")
          .locator("[data-launch-account], .role-launch-cost"),
      ).toHaveCount(0);
      await expect(start).toHaveAccessibleDescription(new RegExp(warning));
    },
  );
}

test(
  "ADE-1226 the stopped tab opens with room for a late cost and account at 390px",
  {
    annotation: {
      type: "why-engines",
      description:
        "Both engines must leave the controls in place as the price arrives.",
    },
  },
  async ({ page }) => {
    const account = {
      ...legacyKey,
      label:
        "Ключ для работы над проектом и проверки изменений во всех рабочих ветках",
    };
    await addLateAnswers(page, "account.resolve");
    const terminal = legacyStopped(false);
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
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    const card = page.locator(".role-view-terminal .stopped-role");
    const start = card.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    const cost = card.locator(".role-launch-cost");
    const line = card.locator("[data-launch-account]");
    const checking = page.getByText(ru.accounts.plan.checking, { exact: true });
    await expect(checking).toHaveCount(1);
    await expect(
      card.getByText(ru.accounts.plan.checking, { exact: true }),
    ).toBeVisible();
    await expect(cost).toHaveCount(0);
    await expect(line).toHaveCount(0);
    await page.evaluate(() => document.fonts.ready);
    await expect(start).toBeInViewport({ ratio: 1 });
    const position = () =>
      start.evaluate((button) => ({
        scrollY,
        top: button.getBoundingClientRect().top,
        left: button.getBoundingClientRect().left,
      }));
    const before = await position();
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(account, "client_default"),
    );
    await releaseAnswers(page);
    await expect(cost).toHaveText(view.words.paidStart);
    await expect(line).toContainText(account.label);
    await expect(start).toBeInViewport({ ratio: 1 });
    await expect(cost).toBeInViewport({ ratio: 1 });
    await expect(line).toBeInViewport({ ratio: 1 });
    expect(await position()).toEqual(before);
    expect(await view.relaunches()).toEqual([]);
  },
);

const stoppedPayerEngines = {
  type: "why-engines",
  description:
    "The stopped controls keep their position and focus in both engines.",
};

async function stoppedControls(
  page: Page,
  view: Awaited<ReturnType<typeof open>>,
) {
  const tab = page.locator(".project-terminals");
  const card = tab.locator(".role-view-terminal .stopped-role");
  const start = card.locator(
    ":scope > div:not(.stopped-role-notes) .role-tab-action > button",
  );
  const output = card.getByRole("button", {
    name: ru.terminal.transcript.show,
    exact: true,
  });
  await expect(start).toBeVisible();
  const switcher = tab.locator(".role-views");
  const neighbour = (await switcher.isVisible())
    ? switcher
    : tab.locator(".role-view-dialogue");
  await expect(neighbour).toBeVisible();
  await output.scrollIntoViewIfNeeded();
  await page.evaluate(() => document.fonts.ready);
  const boxes = async () => {
    const switches = await switcher.getByRole("button").all();
    const [startBox, outputBox, beside, switchBoxes] = await Promise.all([
      start.boundingBox(),
      output.boundingBox(),
      neighbour.boundingBox(),
      Promise.all(switches.map((button) => button.boundingBox())),
    ]);
    expect(startBox).not.toBeNull();
    expect(outputBox).not.toBeNull();
    expect(beside).not.toBeNull();
    return {
      start: startBox!,
      output: outputBox!,
      beside: { x: beside!.x, y: beside!.y },
      switchButtons: switchBoxes,
    };
  };
  const before = await boxes();
  const point = {
    x: before.output.x + before.output.width / 2,
    y: before.output.y + before.output.height / 2,
  };
  await page.mouse.move(point.x, point.y);
  expect(
    await output.evaluate(
      (button, { x, y }) => button.contains(document.elementFromPoint(x, y)),
      point,
    ),
    "The original point belongs to Show output",
  ).toBe(true);
  return {
    card,
    tab,
    point,
    async staysPut(pressOutput: boolean) {
      const after = await boxes();
      expect
        .soft(after.start, "The late header must not move Start")
        .toEqual(before.start);
      expect
        .soft(after.output, "The late header must not move Show output")
        .toEqual(before.output);
      expect
        .soft(after.beside, "The switch or split dialogue stays put")
        .toEqual(before.beside);
      expect
        .soft(after.switchButtons, "Both view switch buttons stay put")
        .toEqual(before.switchButtons);
      if (pressOutput) {
        await page.mouse.down();
        await page.mouse.up();
        await expect
          .soft(
            card.getByRole("button", {
              name: ru.terminal.transcript.hide,
              exact: true,
            }),
          )
          .toHaveAttribute("aria-expanded", "true");
      }
      expect(await view.relaunches()).toEqual([]);
    },
  };
}

for (const width of [390, 1200]) {
  for (const status of ["ready", "next", "blocked", "error"] as const) {
    test(
      `ADE-1092 late header plan ${status} keeps stopped actions fixed at ${width}`,
      { annotation: stoppedPayerEngines },
      async ({ page }) => {
        await addLateAnswers(page, planOp);
        if (status === "error") await refuseFromLoad(page, [planOp]);
        const terminal = legacyStopped(false);
        const saved = {
          ...terminal,
          agent: { ...terminal.agent, state: "ended" as const },
        };
        const next = { ...planned, overage: "none" } satisfies Common_Account;
        const choice = { ...chosen, overage: "none" } satisfies Common_Account;
        const plan: Preview = preview(
          status === "blocked" ? null : next,
          "start",
          {
            applies: true,
            reason:
              status === "next" || status === "blocked"
                ? "account_held"
                : undefined,
          },
        );
        if (status === "blocked") plan.reason = "account_held";
        if (status === "ready") {
          plan.outcome = {
            id: "01a254bc-f780-7004-8004-5eed00000490",
            from_account_id: choice.id,
            to_account_id: next.id,
            transition: "handover",
            done: true,
            share_percent: null,
            failure: null,
            model: { from: "gpt-5.4", to: "gpt-5.6" },
          };
        }
        const view = await open(
          page,
          "ru",
          width,
          {
            previews: { new: plan, resume: plan },
            terminal: saved,
            planOf: [choice, next],
            accounts: [choice, next],
            roles: [savedLegacyRole(saved)],
          },
          "terminals",
          false,
        );
        await answerIsLate(page);
        const { card, tab, staysPut } = await stoppedControls(page, view);
        const text = ru.accounts.plan;
        const checking = tab.getByText(text.checking, { exact: true });
        await expect(checking.first()).toBeVisible();
        const statusPanel = tab.locator(".account-plan-status");
        const switched = tab.getByText(
          text.switched(next.label, choice.label),
          {
            exact: true,
          },
        );
        const model = tab.getByText(text.modelChanged("GPT-5.4", "GPT-5.6"), {
          exact: true,
        });
        await expect(switched).toHaveCount(0);
        await expect(model).toHaveCount(0);

        await releaseAnswers(page);
        if (status === "ready") {
          await expect(card.locator("[data-launch-account]")).toContainText(
            choice.label,
          );
          await expect(switched).toBeVisible();
          await expect(model).toBeVisible();
        } else if (status === "next") {
          await expect(
            statusPanel.getByText(text.next, { exact: true }),
          ).toBeVisible();
          await expect(statusPanel).toContainText(next.label);
        } else if (status === "blocked") {
          await expect(
            statusPanel.getByText(text.blocked(terminal.title, text.held), {
              exact: false,
            }),
          ).toBeVisible();
        } else {
          await expect(statusPanel.getByRole("alert")).toContainText(
            "Внутренняя ошибка ядра",
          );
        }
        await expect(checking).toHaveCount(0);
        await staysPut(width === 390);
      },
    );
  }

  test(
    `ADE-1092 a stopped role drops its running move offer and keeps Start fixed at ${width}`,
    { annotation: stoppedPayerEngines },
    async ({ page }) => {
      await addLateAnswers(page);
      const { active, spare, blocked } = moveCheckReviewScene();
      const current = { ...active, label: own.label };
      const target = { ...spare, label: planned.label };
      const terminal = legacyStopped(true);
      const saved = {
        ...terminal,
        agent: {
          ...terminal.agent,
          model: "gpt-5.6",
          limit: null,
          state: "ended",
        },
      } satisfies Common_Terminal;
      const view = await open(page, "ru", width, {
        previews: { new: blocked, resume: preview(current, "resume") },
        terminal: {
          ...saved,
          state: "running",
          agent: { ...saved.agent, state: "waiting_input" },
        },
        planOf: [current, target],
        accounts: [current, target],
        roles: [savedLegacyRole(saved)],
      });
      const tab = page.locator(".project-terminals");
      const limit = tab.getByText(
        ru.terminal.role.limitLine(current.label, until),
        { exact: false },
      );
      const notice = tab.getByText(
        view.words.currentLimitNearlyUsed(current.label),
        { exact: false },
      );
      const check = tab.locator(".role-tab-limit").getByRole("button", {
        name: ru.accounts.extraCharges.check,
        exact: true,
      });
      await expect(limit).toHaveCount(0);
      await expect(notice).toContainText(target.label);
      await expect(check).toBeVisible();

      await holdAnswers(page, planOp);
      await publishEvent(page, "account.updated", 799, { account: current });
      await answerIsLate(page);
      await publishEvent(page, "terminal.updated", 800, { terminal: saved });
      const controls = await stoppedControls(page, view);
      await expect(notice).toHaveCount(0);
      await expect(check).toHaveCount(0);
      await expect(limit).toHaveCount(0);
      await publishEvent(page, "terminal.updated", 801, {
        terminal: {
          ...saved,
          agent: {
            ...saved.agent,
            limit: {
              kind: "usage_limit",
              resets_at: until,
              source: "session_file",
            },
          },
        },
      });
      await expect(limit).toBeVisible();
      const received = await receivedTimes(page, planOp);
      await releaseNextAnswer(page);
      await expect
        .poll(() => receivedTimes(page, planOp))
        .toBeGreaterThan(received);
      await expect(notice).toHaveCount(0);
      await expect(check).toHaveCount(0);

      const included = { ...target, overage: "none" } satisfies Common_Account;
      await publishEvent(page, "account.updated", 802, { account: included });
      await answerWith(page, planOp, preview(included, "resume"));
      await releaseAnswers(page);
      await expect(
        controls.card.locator("[data-launch-account]"),
      ).toContainText(target.label);
      await expect(limit).toBeVisible();
      await expect(notice).toHaveCount(0);
      await expect(check).toHaveCount(0);
      await controls.staysPut(width === 390);
      expect(await sentTimes(page, "account.move")).toBe(0);
      expect(await sentTimes(page, "account.read_limits")).toBe(0);
    },
  );
}

test(
  "ADE-1092 a stopped role keeps Start fixed as its limit appears and resets at 390",
  { annotation: stoppedPayerEngines },
  async ({ page }) => {
    await addLateAnswers(page);
    const { active, spare } = moveCheckReviewScene();
    const current = { ...active, label: own.label, limits: null };
    const terminal = legacyStopped(true);
    const saved = {
      ...terminal,
      agent: {
        ...terminal.agent,
        model: "gpt-5.6",
        limit: null,
        state: "ended",
      },
    } satisfies Common_Terminal;
    const view = await open(page, "ru", 390, {
      previews: {
        new: preview(spare, "start"),
        resume: preview(current, "resume"),
      },
      terminal: saved,
      planOf: [current, spare],
      accounts: [current, spare],
      roles: [savedLegacyRole(saved)],
    });
    const { tab, point, staysPut } = await stoppedControls(page, view);
    const header = tab.locator(".role-tab-header");
    const details = header.getByRole("button", { name: /^Об агенте(?:$|,)/ });
    const facts = tab.locator(".role-details .role-tab-who .role-tab-facts");
    const limit = facts.locator("div").filter({
      has: page.getByText("Лимит", { exact: true }),
    });
    await expect(facts).toBeHidden();
    await expect(limit).toHaveCount(0);
    const before = await header.boundingBox();
    expect(before).not.toBeNull();
    await details.click();
    await expect(facts).toBeVisible();
    await expect(facts).toContainText(current.label);
    await expect(limit).toHaveCount(0);
    await details.click();
    await page.mouse.move(point.x, point.y);

    await publishEvent(page, "terminal.updated", 800, {
      terminal: {
        ...saved,
        agent: {
          ...saved.agent,
          limit: {
            kind: "usage_limit",
            resets_at: until,
            source: "session_file",
          },
        },
      },
    });
    expect((await header.boundingBox())?.height).toBe(before!.height);
    await staysPut(false);
    await details.click();
    await expect(limit.locator("dd")).toBeVisible();
    await expect(limit.locator("dd")).toHaveText("Достигнут");
    await details.click();
    await page.mouse.move(point.x, point.y);

    await publishEvent(page, "account.updated", 801, {
      account: { ...active, label: current.label },
    });
    await publishEvent(page, "terminal.updated", 802, { terminal: saved });
    expect((await header.boundingBox())?.height).toBe(before!.height);
    await staysPut(true);
    await details.click();
    await expect(limit.locator("dd")).toBeVisible();
    await expect(limit.locator("dd")).toHaveText("неделя: осталось 1 %");
    await details.click();
  },
);

for (const reply of [
  "paid",
  "error",
  "unsupported",
  "paid during press",
] as const) {
  test(
    `ADE-1092 first Start waits for a legacy payer (${reply})`,
    { annotation: stoppedPayerEngines },
    async ({ page }) => {
      const op = "account.resolve";
      const terminal = legacyStopped(false);
      const paid = { ...legacyKey, label: "Paid Codex account" };
      await page.clock.install();
      await addLateAnswers(page, op);
      if (reply === "error") await refuseFromLoad(page, [op]);
      const view = await open(
        page,
        "en",
        390,
        {
          previews: byPlan,
          terminal: {
            ...terminal,
            agent: { ...terminal.agent, state: "ended" },
          },
          accounts: [paid],
          roles: [savedLegacyRole(terminal)],
          unplanned: true,
          ...(reply === "unsupported" && {
            unusable: { codex: { code: "unknown_op", details: { op } } },
          }),
        },
        "terminals",
        false,
      );
      await answerIsLate(page);
      const card = page.locator(".role-view-terminal .stopped-role");
      const start = card.getByRole("button", {
        name: view.role.start,
        exact: true,
      });
      const cost = card.locator(".role-launch-cost");
      await page.evaluate(() => document.fonts.ready);
      await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
      await start.focus();
      const box = (await start.boundingBox())!;
      await page.keyboard.press("Enter");
      await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
      expect(
        await view.relaunches(),
        "No Start before the payer answer",
      ).toEqual([]);
      await expect(start).toHaveAttribute("aria-disabled", "true");
      await expect(start).toBeFocused();
      await expect(
        card.getByText(en.accounts.plan.checking, { exact: true }),
      ).toBeVisible();
      await expect(start).toHaveAccessibleDescription(
        en.accounts.plan.checking,
      );
      await expect(cost).toHaveCount(0);
      await start.evaluate((button) => {
        const notes = button
          .closest(".stopped-role")!
          .querySelector(".stopped-role-notes")!;
        new MutationObserver(() => {
          if (
            !button.hasAttribute("disabled") &&
            button.getAttribute("aria-disabled") !== "true" &&
            !notes.querySelector(".role-launch-cost")
          )
            button.setAttribute("data-enabled-before-cost", "");
        }).observe(button, {
          attributes: true,
          attributeFilter: ["disabled", "aria-disabled"],
        });
      });

      if (reply === "paid during press") {
        await page.clock.runFor(5_000);
        await expect(cost).toHaveText(view.words.maybePaidStart);
        await expect(start).toBeEnabled();
        await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
        await page.mouse.down();
      }
      const namesPaid = reply === "paid" || reply === "paid during press";
      if (namesPaid)
        await answerWith(page, op, resolvedLaunch(paid, "client_default"));
      await releaseAnswers(page);
      await page.clock.runFor(100);
      await expect(cost).toHaveText(
        namesPaid ? view.words.paidStart : view.words.maybePaidStart,
      );
      if (reply === "paid during press") {
        await expect(card.locator("[data-launch-account]")).toContainText(
          paid.label,
        );
        await page.mouse.up();
        await page.clock.runFor(100);
        expect(
          await view.relaunches(),
          "The held press cannot accept the new payer",
        ).toEqual([]);
        await expect(cost).toHaveText(view.words.paidStart);
        await expect(card.locator("[data-launch-account]")).toContainText(
          paid.label,
        );
      }
      await expect(start).toBeEnabled();
      await expect(start).toBeFocused();
      await expect(start).not.toHaveAttribute("data-enabled-before-cost");
      await expect.poll(() => start.boundingBox()).toEqual(box);
      expect(await view.relaunches()).toEqual([]);
      await page.keyboard.press("Enter");
      await expect.poll(view.relaunches).toMatchObject([{ session: "new" }]);
      const [sent] = await view.relaunches();
      if (namesPaid) expect(sent?.expect_account_id).toBe(paid.id);
      else expect(sent).not.toHaveProperty("expect_account_id");
    },
  );
}

test(
  "ADE-1092 a Start press cannot accept a late payer after the window loses focus",
  { annotation: stoppedPayerEngines },
  async ({ page }) => {
    const op = "account.resolve";
    const saved = legacyStopped(false);
    const terminal = {
      ...saved,
      agent: { ...saved.agent, state: "ended" as const },
    };
    await page.clock.install();
    await addLateAnswers(page, op);
    const view = await open(
      page,
      "en",
      390,
      {
        previews: byPlan,
        terminal,
        accounts: [legacyKey],
        roles: [savedLegacyRole(terminal)],
        unplanned: true,
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    const card = page.locator(".role-view-terminal .stopped-role");
    const start = card.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    const account = card.locator("[data-launch-account]");
    const cost = card.locator(".role-launch-cost");
    await expect(start).toBeDisabled();
    await page.clock.fastForward(5_000);
    await expect(cost).toHaveText(view.words.maybePaidStart);
    await expect(account).toHaveCount(0);
    await expect(start).toBeEnabled();
    expect(await receivedTimes(page, op)).toBe(0);

    await start.scrollIntoViewIfNeeded();
    const box = (await start.boundingBox())!;
    const point = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
    expect(
      await start.evaluate(
        (button, { x, y }) => button.contains(document.elementFromPoint(x, y)),
        point,
      ),
    ).toBe(true);
    await start.evaluate((button) => {
      button.addEventListener(
        "click",
        () => document.documentElement.setAttribute("data-start-click", ""),
        { once: true },
      );
    });
    await page.mouse.move(point.x, point.y);
    await page.mouse.down();
    try {
      await page.evaluate(
        () =>
          new Promise<void>((resolve) => {
            window.dispatchEvent(new Event("blur"));
            // Run the blur handler's deferred cleanup before the payer arrives.
            setTimeout(resolve, 0);
          }),
      );
      await answerWith(page, op, resolvedLaunch(legacyKey, "client_default"));
      await releaseAnswers(page);
      await expect(account).toContainText(legacyKey.label);
      await expect(cost).toHaveText(view.words.paidStart);
    } finally {
      await page.mouse.up();
    }
    await expect(
      page.locator("html"),
      "The release clicked Start",
    ).toHaveAttribute("data-start-click", "");
    expect(
      await view.relaunches(),
      "The blurred Start press sends nothing on the late paid terms",
    ).toEqual([]);
    await expect(account).toContainText(legacyKey.label);
    await expect(cost).toHaveText(view.words.paidStart);
    await start.focus();
    await page.keyboard.press("Enter");
    await expect.poll(view.relaunches).toEqual([
      {
        role_id: terminal.agent.role_id,
        expect_generation: terminal.generation,
        session: "new",
        expect_account_id: legacyKey.id,
      },
    ]);
  },
);

test(
  "ADE-1092 first Start gives a late plan and its silent preview one five-second budget",
  { annotation: stoppedPayerEngines },
  async ({ page }) => {
    await page.clock.install();
    await addLateAnswers(page, "account.plan.get");
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        planOf: [planned],
        accounts: [planned],
        terminal,
        roles: [savedLegacyRole(terminal)],
      },
      "terminals",
      false,
    );
    await answerIsLate(page);
    const card = page.locator(".role-view-terminal .stopped-role");
    const start = card.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
    await expect(start).toBeDisabled();
    await page.clock.runFor(3_000);
    await expect(start).toBeDisabled();
    await start.evaluate((button) => {
      new MutationObserver(() => {
        if (
          !button.hasAttribute("disabled") &&
          button.getAttribute("aria-disabled") !== "true"
        )
          button.setAttribute("data-enabled-between-reads", "");
      }).observe(button, {
        attributeFilter: ["aria-disabled", "disabled"],
      });
    });
    await holdAnswers(page, planOp);
    const planRequests = await sentTimes(page, "account.plan.get");
    for (let index = 0; index < planRequests; index++)
      await releaseNextAnswer(page);
    await page.clock.runFor(100);
    await expect.poll(() => sentTimes(page, planOp)).toBeGreaterThan(0);
    expect(await receivedTimes(page, planOp)).toBe(0);
    await start.dispatchEvent("click");
    expect(await view.relaunches()).toEqual([]);
    await expect(start).toBeDisabled();
    await expect(start).not.toHaveAttribute("data-enabled-between-reads");

    await page.clock.runFor(2_000);
    await expect(
      card.locator(".role-launch-cost"),
      "The fallback uses the first wait's deadline",
    ).toHaveText(view.words.maybePaidStart);
    await expect(start).toBeEnabled();
    expect(await view.relaunches()).toEqual([]);
    await page.clock.resume();
    await start.click();
    await expect.poll(view.relaunches).toHaveLength(1);
    const [sent] = await view.relaunches();
    expect(sent?.session).toBe("new");
    expect(sent).not.toHaveProperty("expect_account_id");
    expect(await receivedTimes(page, planOp)).toBe(0);
  },
);

for (const reply of ["error", "timeout"] as const) {
  test(
    `ADE-1092 stopped menu New session waits for the legacy payer (${reply})`,
    { annotation: stoppedPayerEngines },
    async ({ page }) => {
      const op = "account.resolve";
      const saved = legacyStopped(true);
      const terminal = {
        ...saved,
        agent: { ...saved.agent, state: "ended" as const },
      };
      await page.clock.install();
      await addLateAnswers(page, op);
      if (reply === "error") await refuseFromLoad(page, [op]);
      const view = await open(
        page,
        "ru",
        390,
        {
          previews: byPlan,
          unplanned: true,
          accounts: [legacyIncluded],
          terminal,
          roles: [savedLegacyRole(terminal)],
        },
        "terminals",
        false,
      );
      await view.openMenu();
      await answerIsLate(page);
      await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
      const item = view.menu.getByRole("button", {
        name: view.role.newSession,
        exact: true,
      });
      await item.dispatchEvent("click");
      expect(
        await view.relaunches(),
        "Stopped menu New session sends nothing while the payer is unknown",
      ).toEqual([]);
      await expect(item).toBeDisabled();
      if (reply === "error") await releaseAnswers(page);
      else {
        await page.clock.fastForward(5_000);
        expect(await receivedTimes(page, op)).toBe(0);
      }
      await page.clock.resume();
      await expect(item).toHaveAccessibleDescription(view.words.maybePaidStart);
      await expect(item).toBeEnabled();
      expect(await view.relaunches()).toEqual([]);
      await item.click();
      await expect.poll(view.relaunches).toMatchObject([{ session: "new" }]);
      expect((await view.relaunches())[0]).not.toHaveProperty(
        "expect_account_id",
      );
    },
  );
}

for (const reply of ["included", "timeout at the limit"] as const) {
  test(
    `ADE-1092 palette New session waits for the legacy payer (${reply})`,
    { annotation: stoppedPayerEngines },
    async ({ page }) => {
      const op = "account.resolve";
      const account = legacyIncluded;
      const saved = legacyStopped(true);
      const terminal: Common_Terminal = {
        ...saved,
        agent: {
          ...saved.agent,
          state: "ended",
          ...(reply === "timeout at the limit" && {
            limit: {
              kind: "usage_limit",
              resets_at: null,
              source: "session_file",
            },
          }),
        },
      };
      await page.clock.install();
      await addLateAnswers(page, op);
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
      await page.keyboard.press("Control+K");
      const palette = page.getByRole("dialog", {
        name: ru.shell.palette.title,
      });
      const label = ru.actions.labels.roleRestart;
      const input = palette.getByRole("combobox");
      await input.fill(label);
      const entry = palette.getByRole("option", { name: label, exact: true });
      await answerIsLate(page);
      await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
      await entry.dispatchEvent("click");
      await page.clock.runFor(100);
      expect(
        await view.relaunches(),
        "Palette New session sends nothing while the payer is unknown",
      ).toEqual([]);
      await expect(entry).toBeDisabled();

      if (reply === "included") {
        await answerWith(page, op, resolvedLaunch(account, "client_default"));
        await releaseAnswers(page);
        await page.clock.resume();
        await expect(entry).toBeEnabled();
        await entry.click();
        await expect
          .poll(view.relaunches)
          .toMatchObject([{ session: "new", expect_account_id: account.id }]);
        return;
      }

      await page.clock.fastForward(5_000);
      expect(await receivedTimes(page, op)).toBe(0);
      await page.clock.resume();
      await expect(entry).toBeEnabled();
      await expect(input).toHaveAttribute(
        "aria-activedescendant",
        (await entry.getAttribute("id"))!,
      );
      await page.keyboard.down("Enter");
      try {
        await expect(palette).toBeHidden();
        const card = page.locator(".role-view-terminal .stopped-role");
        const start = card.getByRole("button", {
          name: view.role.newSession,
          exact: true,
        });
        await expect(start).toBeFocused();
        const cost = card.locator(".role-launch-cost");
        await expect(cost).toHaveText(view.words.maybePaidStart);
        await expect(cost).toBeInViewport({ ratio: 1 });
        await page.keyboard.down("Enter");
        expect(
          await view.relaunches(),
          "The Enter that closed the palette cannot authorize Start",
        ).toEqual([]);
      } finally {
        await page.keyboard.up("Enter");
      }
      await page.keyboard.press("Enter");
      await expect.poll(view.relaunches).toMatchObject([{ session: "new" }]);
      expect((await view.relaunches())[0]).not.toHaveProperty(
        "expect_account_id",
      );
    },
  );
}

test(
  "ADE-1092 a palette start discloses an unknown payer after a refusal",
  { annotation: stoppedPayerEngines },
  async ({ page }) => {
    const saved = legacyStopped(true);
    const terminal = {
      ...saved,
      agent: { ...saved.agent, state: "ended" as const },
    };
    await addLateAnswers(page);
    await refuseFromLoad(page, ["account.resolve"]);
    const view = await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        unplanned: true,
        terminal,
        accounts: [legacyIncluded],
        roles: [savedLegacyRole(terminal)],
        refusals: [
          { code: "account_unusable", details: { reason: "account_held" } },
        ],
      },
      "terminals",
      false,
    );
    const card = page.locator(".role-view-terminal .stopped-role");
    const cost = card.locator(".role-launch-cost");
    await expect(cost).toHaveText(view.words.maybePaidStart);
    await card
      .getByRole("button", { name: view.role.start, exact: true })
      .click();
    await expect(
      page.locator(".stopped-answer").getByRole("alert"),
    ).toBeVisible();
    const target = {
      role_id: terminal.agent.role_id,
      expect_generation: terminal.generation,
    };
    const refused = { ...target, session: "resume" };
    expect(await view.relaunches()).toEqual([refused]);

    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: ru.shell.palette.title });
    const label = ru.actions.labels.roleRestart;
    await palette.getByRole("combobox").fill(label);
    await palette.getByRole("option", { name: label, exact: true }).click();
    await expect(palette).toBeHidden();
    const start = card.getByRole("button", {
      name: view.role.newSession,
      exact: true,
    });
    await expect(start).toBeFocused();
    expect(await view.relaunches()).toEqual([refused]);
    await expect(
      cost,
      "The focused Start discloses the unknown payer",
    ).toHaveText(view.words.maybePaidStart);
    await expect(cost).toBeInViewport({ ratio: 1 });
    await expect(start).toHaveAccessibleDescription(view.words.maybePaidStart);
    await page.keyboard.press("Enter");
    await expect
      .poll(view.relaunches)
      .toEqual([refused, { ...target, session: "new" }]);
  },
);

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
    const card = page.locator(".role-view-terminal .stopped-role");
    await expect(
      card.getByRole("button", {
        name: en.accounts.extraCharges.check,
        exact: true,
      }),
    ).toHaveCount(0);
    await expect(card.locator(".role-launch-cost")).toHaveCount(0);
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
    await expect(
      page.getByText(
        `Not checked: whether “${unchecked.label}” charges extra once the plan's limit is used up.`,
        { exact: true },
      ),
    ).toBeVisible();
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
    const cost = page.locator(
      ".role-view-terminal .stopped-role .role-launch-cost",
    );
    await expect(cost).toHaveText(view.words.overagePossible(unchecked.label));
    await expect(header).toBeFocused();

    for (const [sequence, extra_charges] of [
      [11, { ask_codex_top_up: true }],
      [12, { codex_top_up: "dont_know" }],
    ] as const) {
      await publishEvent(page, "account.updated", sequence, {
        account: { ...unchecked, extra_charges } satisfies Common_Account,
      });
      await expect(cost).toHaveText(view.words.overageUnknown(unchecked.label));
    }
    expect(await view.changes()).toEqual([]);
  },
);

test(
  "ADE-913 resolves a legacy saved role before first Start and sends the shown account",
  { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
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
    const card = page.locator(".stopped-role");
    const start = card.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await start.dispatchEvent("click");
    expect(
      await view.relaunches(),
      "Start before five seconds sends nothing",
    ).toEqual([]);
    await expect(start).toBeDisabled();
    await expect(card).toContainText(en.accounts.plan.checking);
    await expect(start).toHaveAccessibleDescription(en.accounts.plan.checking);
    await page.clock.fastForward(5_000);
    await expect(card.locator(".role-launch-cost")).toHaveText(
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
  { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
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
  "ADE-913 a held account refresh explains the refusal and holds Start until the new account stands",
  { tag: "@nightly-webkit" },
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
        refusals: [accountChanged(legacyIncluded, legacyKey)],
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
    await expect(start).toHaveAttribute("aria-disabled", "true");
    await expect(start).toBeFocused();
    await expect(start).not.toHaveAccessibleDescription(/the default account/);
    const card = page.locator(".stopped-role");
    await expect(card).not.toContainText(legacyIncluded.label);
    await page.keyboard.press("Enter");
    expect(await view.relaunches()).toMatchObject([
      { expect_account_id: legacyIncluded.id },
    ]);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyKey, "project"),
    );
    await releaseAnswers(page);
    await expect(card.locator("[data-launch-account]")).toContainText(
      legacyKey.label,
    );
    await expect(card.locator(".role-launch-cost")).toHaveText(
      view.words.paidStart,
    );
    await expect(start).toBeEnabled();
    expect(await view.relaunches()).toHaveLength(1);
    await start.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([
        { expect_account_id: legacyIncluded.id },
        { expect_account_id: legacyKey.id },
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
  { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { card, retry } = await openSavedAccountCheck(page, { refuse: true });
    await releaseAnswers(page);
    await expect(card.getByRole("alert")).toBeVisible();
    await expect(retry).toBeEnabled();
  },
);

test(
  "ADE-887 a new saved-account check starts the wait again and ignores the old answer",
  { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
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
      `${view.words.startsOn(renamed.label, view.words.defaultAccount)} ${view.words.overagePossible(renamed.label)}`,
    );
    await start.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ expect_account_id: renamed.id }]);
  },
);

test("@webkit ADE-1170 Continue names the threshold-stopped session account at 390", async ({
  page,
}) => {
  const stopped = legacyStopped(true);
  const held = preview(planned, "resume", {
    applies: true,
    reason: "project_threshold_reached",
  });
  const terminal: Common_Terminal = {
    ...stopped,
    agent: {
      ...stopped.agent,
      gate_stop: {
        gate: "project_threshold",
        limit_percent: 99,
        percent: 99,
        window: "five_hour",
        resets_at: until,
      },
    },
  };
  const view = await open(
    page,
    "ru",
    390,
    {
      limitPolicy: true,
      terminal,
      roles: [savedLegacyRole(terminal)],
      previews: {
        new: byPlan.new,
        resume: {
          ...held,
          choice: { ...held.choice!, account_id: own.id },
        },
      },
    },
    "terminals",
    false,
  );

  const card = page
    .getByRole("tabpanel", { name: /Saved worker/ })
    .locator(".stopped-role");
  const press = card
    .getByRole("button", { name: view.role.resume, exact: true })
    .or(card.getByRole("button", { name: view.role.start, exact: true }));
  await expect(press).toHaveCount(1);
  await expect(press).toBeVisible();
  await expect(press).toBeEnabled();
  await press.click();
  await expect
    .poll(view.relaunches)
    .toMatchObject([{ session: "resume", expect_account_id: own.id }]);
  const [sent] = await view.relaunches();
  expect(sent).not.toHaveProperty("account_id");
  expect(sent).not.toHaveProperty("by_plan");
  expect(sent).not.toHaveProperty("go_on");
  expect(sent).not.toHaveProperty("confirm_full_limit");
});

test("ADE-1170 Continue checks charges on the threshold-stopped account at 390 @webkit", async ({
  page,
}, info) => {
  await addLateAnswers(page, "account.read_limits");
  const account: Common_Account = {
    ...own,
    overage: "unknown",
    extra_charges: undefined,
    limits: {
      source: "codex_app_server",
      verdict: "room",
      read_at: new Date().toISOString(),
      windows: [
        {
          name: "five_hour",
          used_percent: 99,
          resets_at: until,
          window_minutes: 300,
          reached: false,
        },
      ],
    },
  };
  const stopped = legacyStopped(true);
  const terminal: Common_Terminal = {
    ...stopped,
    agent: {
      ...stopped.agent,
      gate_stop: {
        gate: "project_threshold",
        limit_percent: 99,
        percent: 99,
        window: "five_hour",
        resets_at: until,
      },
    },
  };
  const view = await open(
    page,
    "en",
    390,
    {
      limitPolicy: true,
      terminal,
      accounts: [account, planned],
      roles: [savedLegacyRole(terminal)],
      previews: {
        new: byPlan.new,
        resume: {
          ...preview(planned, "resume"),
          charge_check: { account_id: planned.id, remaining_percent: 90 },
          choice: {
            account_id: account.id,
            client: account.client,
            applies: true,
            reason: "project_threshold_reached",
            retry_at: null,
          },
        },
      },
    },
    "terminals",
    false,
  );
  const panel = page.getByRole("tabpanel", { name: /Saved worker/ });
  const card = panel.locator(".stopped-role");
  const press = card
    .getByRole("button", { name: view.role.resume, exact: true })
    .or(card.getByRole("button", { name: view.role.start, exact: true }));
  await expect(press).toBeEnabled();
  const warning = view.words.overageUnknown(account.label);
  await expect(card.getByText(warning, { exact: true })).toBeVisible();
  await expect(press).toHaveAccessibleDescription(
    /Not checked: whether “Codex 1” charges extra/,
  );
  await expect(
    card.getByRole("button", {
      name: en.accounts.extraCharges.check,
      exact: true,
    }),
  ).toBeEnabled();

  await shot(page, {
    path: info.outputPath("ade-1170-continue-charges-390.png"),
  });
  await press.click();
  await answerIsLate(page);
  await expect(
    card.getByRole("button", { name: view.words.checkingCharges, exact: true }),
  ).toBeDisabled();
  expect(await view.relaunches()).toEqual([]);

  await answerWith(page, "account.read_limits", {
    account_id: account.id,
    reading: null,
  } satisfies Result<"account.read_limits">);
  await releaseAnswers(page);
  const reads = () =>
    page.evaluate(() =>
      (
        window as unknown as { ADE_CHARGE_READS: () => unknown[] }
      ).ADE_CHARGE_READS(),
    );
  await expect.poll(reads).toEqual([{ account_id: account.id }]);
  await expect.poll(view.relaunches).toEqual([
    {
      role_id: terminal.agent!.role_id,
      expect_generation: terminal.generation,
      session: "resume",
      expect_account_id: account.id,
    },
  ]);
});

test("ADE-1170 threshold Continue asks about extra charges from the stopped card at 390 @webkit", async ({
  page,
}, info) => {
  const account = { ...own, overage: "unknown" as const };
  const stopped = legacyStopped(true);
  const terminal: Common_Terminal = {
    ...stopped,
    agent: {
      ...stopped.agent,
      gate_stop: {
        gate: "project_threshold",
        limit_percent: 99,
        percent: 99,
        window: "five_hour",
        resets_at: until,
      },
    },
  };
  const offerId = "019eded1-299a-7f22-a355-976debe51417";
  const view = await open(
    page,
    "ru",
    390,
    {
      limitPolicy: true,
      unknownLimit: true,
      terminal,
      accounts: [account, planned],
      roles: [savedLegacyRole(terminal)],
      previews: {
        new: byPlan.new,
        resume: {
          ...preview(account, "resume"),
          choice: {
            account_id: account.id,
            client: account.client,
            applies: true,
            reason: "project_threshold_reached",
            retry_at: null,
          },
        },
      },
      refusals: [
        {
          code: "account_unusable",
          details: {
            account_id: account.id,
            client: account.client,
            reason: "vendor_limit_unknown",
            confirm_unknown_limit: {
              offer_id: offerId,
              account_name: account.label,
              may_charge_extra: true,
              used_percent: 99,
            },
          },
        },
      ],
    },
    "terminals",
    false,
  );
  const card = page
    .getByRole("tabpanel", { name: /Saved worker/ })
    .locator(".stopped-role");
  await card
    .getByRole("button", { name: view.role.resume, exact: true })
    .or(card.getByRole("button", { name: view.role.start, exact: true }))
    .click();
  const dialog = page.getByRole("dialog", {
    name: `Аккаунт «${account.label}» использовал 99 % лимита.`,
  });
  await expect(
    dialog.getByText(ru.core.launchAccount.overageStart, { exact: true }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", {
      name: ru.core.launchAccount.fullLimit.cancel,
      exact: true,
    }),
  ).toBeFocused();
  await shot(page, {
    path: info.outputPath("ade-1170-continue-extra-charges-ru-390.png"),
  });
  const sent = {
    role_id: terminal.agent!.role_id,
    expect_generation: terminal.generation,
    session: "resume",
    expect_account_id: account.id,
  };
  await expect.poll(view.relaunches).toEqual([sent]);
  await dialog
    .getByRole("button", {
      name: ru.core.launchAccount.fullLimit.resume,
      exact: true,
    })
    .click();
  await expect.poll(view.relaunches).toEqual([
    sent,
    {
      ...sent,
      by_plan: false,
      confirm_unknown_limit: { offer_id: offerId, confirm_extra_charge: true },
    },
  ]);
});

test(
  "ADE-913 starting through the palette carries the account shown on the stopped tab",
  { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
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
    { tag: "@nightly-webkit" },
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
      await expect(start).toHaveAttribute("aria-disabled", "true");
      await expect(start).toBeFocused();
      await expect(start).not.toHaveAccessibleDescription(oldLine);
      await page.keyboard.press("Enter");
      expect(await view.relaunches()).toHaveLength(1);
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
      await expect(
        page.locator(".stopped-role [data-launch-account]"),
      ).toContainText(next.label);
      if (paid)
        await expect(
          page.locator(".stopped-role .role-launch-cost"),
        ).toHaveText(view.words.paidStart);
      await expect(start).toBeEnabled();
      await start.click();
      await expect.poll(view.relaunches).toHaveLength(2);
      const attempts = await view.relaunches();
      expect(attempts[0]).toMatchObject({
        session: "resume",
        expect_account_id: legacyIncluded.id,
      });
      expect(attempts[1]).toMatchObject({
        session: "resume",
        expect_account_id: next.id,
      });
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
    { tag: "@nightly-webkit" },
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
  { tag: "@nightly-webkit" },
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
  "ADE-913 the waiting-role palette opens the checking row and a fresh press starts on the shown account",
  { tag: "@nightly-webkit" },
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
    const { row, start } = waitingRow(page, "en", lead);
    const checking = row.getByText(en.accounts.plan.checking, { exact: true });
    await expect(row).toContainText(en.accounts.plan.checking);
    await expect(start).toBeDisabled();
    await page
      .getByRole("tab", { name: en.projectTabs.tabs.overview, exact: true })
      .click();
    await expect(row).toBeHidden();

    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: en.shell.palette.title });
    const search = palette.getByRole("combobox");
    const label = en.actions.labels.roleStart;
    const options = palette.getByRole("option", { name: label, exact: true });
    await search.fill(label);
    await options.click();
    await search.fill(lead.title);
    await expect(options.filter({ hasText: lead.title })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await page.keyboard.down("Enter");
    await expect(palette).toBeHidden();
    await expect(row).toBeInViewport();
    await expect(checking).toBeInViewport();
    await expect(start).toBeDisabled();
    expect(await view.changes()).toEqual([]);

    await view.nameAccounts();
    await expect(row).toContainText(view.words.newByPlan(planned.label));
    await expect(start).toBeEnabled();
    await expect(start).toBeFocused();
    await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");
    expect(await view.changes()).toEqual([]);

    await page.keyboard.press("Enter");
    await expect.poll(view.changes).toMatchObject([
      {
        op: "agent.start",
        args: { role: { key: lead.key }, expect_account_id: planned.id },
      },
    ]);
  },
);

for (const gesture of ["double click", "held Enter"] as const) {
  test(
    gesture === "double click"
      ? "ADE-1010 a double click while the account answer is pending sends only one launch"
      : "ADE-1010 a held Enter cannot confirm a newly shown paid key",
    {
      annotation: {
        type: "why-engines",
        description:
          "Chromium and WebKit dispatch repeated button activation differently.",
      },
    },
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
      if (gesture === "double click") {
        await start.dblclick();
      } else {
        await start.focus();
        await page.keyboard.down("Enter");
      }
      await answerIsLate(page);
      await expect.poll(view.relaunches).toEqual([
        expect.objectContaining({
          session: "new",
          expect_account_id: own.id,
        }),
      ]);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(legacyKey, "project"),
      );
      await releaseAnswers(page);
      await expect(start).toHaveAccessibleDescription(
        `Starts on “${legacyKey.label}”, the project's account This account is paid: work costs money.`,
      );
      if (gesture === "held Enter") {
        for (let repeat = 0; repeat < 5; repeat += 1)
          await page.keyboard.down("Enter");
        await page.keyboard.up("Enter");
      }
      expect(
        await view.relaunches(),
        gesture === "double click"
          ? "both clicks finished while the account answer was pending"
          : "the original gesture must not submit the newly shown paid key",
      ).toEqual([
        expect.objectContaining({ session: "new", expect_account_id: own.id }),
      ]);

      if (gesture === "held Enter") await start.press("Enter");
      else await start.click();
      await expect.poll(view.relaunches).toMatchObject([
        { session: "new", expect_account_id: own.id },
        { session: "new", expect_account_id: legacyKey.id },
      ]);
    },
  );
}

for (const step of [
  "held press",
  "later press",
  "new answer",
  "error",
  "timeout",
] as const) {
  test(
    `ADE-1226 account changed during Start: ${step}`,
    {
      annotation: {
        type: "why-engines",
        description:
          "Both engines must keep focus and reject a press across a payer change, including failed and late replies.",
      },
    },
    async ({ page }) => {
      if (step === "timeout") await page.clock.install();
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
      const first = { session: "new", expect_account_id: own.id };
      const aim = async () => {
        const box = await start.boundingBox();
        if (!box) throw new Error("Start is missing");
        await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      };
      await holdAnswers(page, "agent.relaunch");
      await start.click();
      await answerIsLate(page);
      await holdAnswers(page, "account.resolve");
      if (step === "held press") {
        await aim();
        await page.mouse.down();
      }
      await releaseNextAnswer(page);
      await answerIsLate(page);
      if (step === "held press") {
        await aim();
        await page.mouse.up();
      } else if (step === "later press") {
        await aim();
        await page.mouse.down();
        await page.mouse.up();
      }
      expect(await view.relaunches()).toMatchObject([first]);
      const pressed = step === "held press" || step === "later press";
      if (pressed) {
        await expect(start).toHaveAttribute("aria-disabled", "true");
        await expect(start).toBeFocused();
        expect(await view.relaunches()).toMatchObject([first]);
      }
      if (step === "timeout") {
        await expect(start).toHaveAttribute("aria-disabled", "true");
        await page.clock.fastForward(5_000);
      } else {
        const reads = await receivedTimes(page, "account.resolve");
        if (step === "error")
          await page.evaluate(() => {
            const answers: { refused?: string[] } = Reflect.get(
              window,
              "ADE_LATE_ANSWERS",
            );
            answers.refused = ["account.resolve"];
          });
        else
          await answerWith(
            page,
            "account.resolve",
            resolvedLaunch(legacyKey, "project"),
          );
        await releaseAnswers(page);
        await expect
          .poll(() => receivedTimes(page, "account.resolve"))
          .toBeGreaterThan(reads);
      }
      await expect(start).toBeEnabled();
      await expect(
        page.locator(".stopped-role [data-launch-account]"),
      ).toContainText(legacyKey.label);
      await expect(page.locator(".stopped-role .role-launch-cost")).toHaveText(
        view.words.paidStart,
      );
      if (step !== "error" && step !== "timeout") {
        await expect(start).toHaveAccessibleDescription(
          `Starts on “${legacyKey.label}”, the project's account This account is paid: work costs money.`,
        );
      }
      if (pressed) {
        expect(await view.relaunches()).toMatchObject([first]);
        return;
      }
      await start.click();
      await expect
        .poll(view.relaunches)
        .toMatchObject([
          first,
          { session: "new", expect_account_id: legacyKey.id },
        ]);
    },
  );
}

test(
  "ADE-1226 the next plan preview replaces the account named by the refusal",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addLateAnswers(page);
    const terminal = legacyStopped(false);
    const next = { ...legacyKey, id: chosen.id };
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        after: { ...byPlan, new: preview(next, "start") },
        accounts: [own, planned, next],
        terminal,
        roles: [savedLegacyRole(terminal)],
        refusals: [accountChanged(planned, own)],
      },
      "terminals",
      false,
    );
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    const line = page.locator(".stopped-role [data-launch-account]");
    await expect(line).toContainText(planned.label);
    await holdAnswers(page, planOp);
    await start.click();
    await answerIsLate(page);
    await expect(start).toHaveAttribute("aria-disabled", "true");
    const first = { session: "new", expect_account_id: planned.id };
    await page.keyboard.press("Enter");
    expect(await view.relaunches()).toMatchObject([first]);
    await releaseAnswers(page);
    await expect(line).toContainText(next.label);
    await expect(page.locator(".stopped-role .role-launch-cost")).toHaveText(
      view.words.paidStart,
    );
    await expect(start).toBeEnabled();
    expect(await view.relaunches()).toMatchObject([first]);
    await start.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([first, { session: "new", expect_account_id: next.id }]);
  },
);

test(
  "ADE-1226 a plan changes client during a press and its next preview fails",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addLateAnswers(page);
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        after: { ...byPlan, new: claudeByPlan },
        accounts: [own, planned, claude],
        terminal,
        roles: [savedLegacyRole(terminal)],
        refusals: [accountChanged(planned, claude)],
      },
      "terminals",
      false,
    );
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await expect(
      page.locator(".stopped-role [data-launch-account]"),
    ).toContainText(planned.label);
    await holdAnswers(page, "agent.relaunch");
    await start.click();
    await answerIsLate(page);
    const first = { session: "new", expect_account_id: planned.id };
    await holdAnswers(page, planOp);
    const point = await start.boundingBox();
    if (!point) throw new Error("Start is missing");
    await page.mouse.move(
      point.x + point.width / 2,
      point.y + point.height / 2,
    );
    await page.mouse.down();
    await releaseNextAnswer(page);
    await answerIsLate(page);
    await expect(page.locator(".launch-refusal")).toContainText(claude.label);
    await page.mouse.up();
    await expect(start).toHaveAttribute("aria-disabled", "true");
    expect(await view.relaunches()).toMatchObject([first]);
    await page.evaluate((op) => {
      const answers: { refused?: string[] } = Reflect.get(
        window,
        "ADE_LATE_ANSWERS",
      );
      answers.refused = [op];
    }, planOp);
    await releaseAnswers(page);
    await expect(start).toBeEnabled();
    const reads = await receivedTimes(page, planOp);
    await start.click();
    await expect.poll(() => receivedTimes(page, planOp)).toBeGreaterThan(reads);
    expect(await view.relaunches()).toMatchObject([first]);
  },
);

test(
  "ADE-1226 a fresh full plan still takes the ordinary limit question",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.clock.setFixedTime(today.now);
    const terminal = legacyStopped(false);
    const view = await open(
      page,
      "en",
      800,
      {
        previews: byPlan,
        after: allSpent,
        fullLimit: true,
        accounts: [own, planned],
        terminal,
        roles: [savedLegacyRole(terminal)],
        refusals: [
          accountChanged(planned, own),
          {
            code: "no_account",
            details: {
              reason: "vendor_limit_reached",
              account_id: own.id,
              client: own.client,
              confirm_full_limit: {
                read_at: today.now.toISOString(),
                fresh: true,
              },
            },
          },
        ],
      },
      "terminals",
      false,
    );
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    const line = page.locator(".stopped-role [data-launch-account]");
    await expect(line).toContainText(planned.label);
    await start.click();
    await expect(line).toHaveText(
      `No account of the project has room now.${startable.en}`,
    );
    await expect(start).toBeEnabled();
    await start.click();
    await expect(page.locator("dialog.full-limit-dialog[open]")).toContainText(
      own.label,
    );
    const sends = await view.relaunches();
    expect(sends).toMatchObject([
      { session: "new", expect_account_id: planned.id },
      { session: "new" },
    ]);
    expect(sends[1]).not.toHaveProperty("expect_account_id");
    expect(sends[1]).not.toHaveProperty("confirm_full_limit");
  },
);

test(
  "ADE-1226 a refusal without an account or a previous answer asks again on the next press",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    await refuseFromLoad(page, ["account.resolve"]);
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
        refusals: [
          {
            code: "conflict",
            details: { reason: "account_changed", account_id: null },
          },
        ],
      },
      "terminals",
      false,
    );
    const start = page.getByRole("button", {
      name: view.role.start,
      exact: true,
    });
    await answerIsLate(page);
    await expect(
      page.locator(".stopped-role [data-launch-account]"),
    ).toHaveCount(0);
    await releaseAnswers(page);
    await expect
      .poll(async () => {
        const received = await receivedTimes(page, "account.resolve");
        return (
          received > 0 &&
          received === (await sentTimes(page, "account.resolve"))
        );
      })
      .toBe(true);
    await expect(start).toBeEnabled();
    await refuseNoMore(page, "account.resolve");
    await holdAnswers(page, "account.resolve");
    const reads = await sentTimes(page, "account.resolve");
    await start.click();
    await expect(page.getByRole("alert")).toContainText(
      "Response code: conflict · refused · account_changed",
    );
    const first = { session: "new" };
    expect(await view.relaunches()).toMatchObject([first]);
    expect((await view.relaunches())[0]).not.toHaveProperty(
      "expect_account_id",
    );
    expect(await sentTimes(page, "account.resolve")).toBe(reads);
    await expect(start).toBeEnabled();
    await start.click();
    await answerIsLate(page);
    await expect(start).toHaveAttribute("aria-disabled", "true");
    expect(await view.relaunches()).toMatchObject([first]);
    await answerWith(
      page,
      "account.resolve",
      resolvedLaunch(legacyKey, "project"),
    );
    await releaseAnswers(page);
    await expect(start).toHaveAccessibleDescription(
      `Starts on “${legacyKey.label}”, the project's account This account is paid: work costs money.`,
    );
    expect(await view.relaunches()).toMatchObject([first]);
    await start.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([
        first,
        { session: "new", expect_account_id: legacyKey.id },
      ]);
  },
);

test(
  "ADE-1226 a threshold resume checks the new account named after refusal",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const stopped = legacyStopped(true);
    const terminal: Common_Terminal = {
      ...stopped,
      agent: {
        ...stopped.agent,
        gate_stop: {
          gate: "project_threshold",
          limit_percent: 99,
          percent: 99,
          window: "five_hour",
          resets_at: until,
        },
      },
    };
    const checkedAt = new Date(Date.now() - 600_000).toISOString();
    const next: Common_Account = {
      ...chosen,
      overage: "possible",
      extra_charges: {
        source: "codex_credits",
        checked_at: checkedAt,
        last_known: {
          source: "codex_credits",
          checked_at: checkedAt,
          overage: "possible",
        },
      },
    };
    const view = await open(
      page,
      "en",
      800,
      {
        limitPolicy: true,
        previews: byPlan,
        unplanned: true,
        terminal,
        accounts: [legacyIncluded, next],
        roles: [savedLegacyRole(terminal)],
        refusals: [accountChanged(legacyIncluded, next)],
      },
      "terminals",
      false,
    );
    const card = page.locator(".stopped-role");
    const start = card.getByRole("button", {
      name: view.role.resume,
      exact: true,
    });
    const line = card.locator("[data-launch-account]");
    await expect(line).toContainText(legacyIncluded.label);
    await start.click();
    await expect(page.locator(".launch-refusal")).toBeVisible();
    await answerWith(page, "account.resolve", resolvedLaunch(next, "project"));
    await releaseAnswers(page);
    await expect(line).toContainText(next.label);
    await expect(card.locator(".role-launch-cost")).toHaveText(
      view.words.overagePossible(next.label),
    );
    await holdAnswers(page, "account.read_limits");
    await start.click();
    await answerIsLate(page);
    const first = { session: "resume", expect_account_id: legacyIncluded.id };
    expect(await view.relaunches()).toMatchObject([first]);
    const reads = () =>
      page.evaluate(() =>
        (
          window as unknown as { ADE_CHARGE_READS: () => unknown[] }
        ).ADE_CHARGE_READS(),
      );
    expect(await reads()).toEqual([]);
    await answerWith(page, "account.read_limits", {
      account_id: next.id,
      reading: null,
    } satisfies Result<"account.read_limits">);
    await releaseAnswers(page);
    await expect
      .poll(view.relaunches)
      .toMatchObject([
        first,
        { session: "resume", expect_account_id: next.id },
      ]);
    expect(await reads()).toEqual([{ account_id: next.id }]);
  },
);

for (const refused of [
  "new",
  "resume",
  "replace",
  "replace without a pack",
] as const) {
  test(
    `ADE-1226 a refused ${refused} launch leaves the other start on its own payer`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await addLateAnswers(page, "account.resolve");
      const terminal = legacyStopped(true);
      const saved: Common_Account = {
        ...legacyIncluded,
        kind: "api_key",
        sign_in: { ...legacyIncluded.sign_in, method: "apiKey" },
      };
      const replacement: Common_Account = {
        ...claude,
        overage: "none",
        sign_in: { ...claude.sign_in, method: "claude.ai" },
      };
      const next: Common_Account = {
        ...legacyKey,
        ...(refused === "replace" && {
          client: "claude_code",
          sign_in: { ...replacement.sign_in, method: "api_key" },
        }),
      };
      const first = refused === "replace" ? replacement : saved;
      const view = await open(
        page,
        "en",
        800,
        {
          previews: byPlan,
          unplanned: true,
          accounts: [saved, next, replacement],
          terminal,
          roles: [savedLegacyRole(terminal)],
          refusals: [accountChanged(first, next)],
        },
        "terminals",
        false,
      );
      await answerIsLate(page);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(saved, "client_default"),
      );
      await releaseAnswers(page);
      const card = page.locator(".stopped-role");
      const line = card.locator("[data-launch-account]");
      const cost = card.locator(".role-launch-cost");
      const start = card.getByRole("button", {
        name: view.role.start,
        exact: true,
      });
      const fresh = view.menu.getByRole("button", {
        name: view.role.newSession,
        exact: true,
      });
      await expect(line).toContainText(saved.label);
      await expect(cost).toHaveText(view.words.paidStart);
      if (refused === "replace") {
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(replacement, "client_default"),
        );
        await view.openMenu();
        await view.menu
          .getByRole("button", { name: view.handover.menu, exact: true })
          .click();
        const form = page.locator(".handover-panel");
        await form
          .getByRole("combobox", { name: view.handover.client, exact: true })
          .click();
        await page.getByRole("option", { name: "Claude Code" }).click();
        await expect(
          form.getByRole("radio", { name: view.handover.fresh, exact: true }),
        ).toBeChecked();
        const submit = form.getByRole("button", {
          name: view.handover.submit,
          exact: true,
        });
        await expect(submit).toHaveAccessibleDescription(
          new RegExp(replacement.label),
        );
        await holdAnswers(page, "account.resolve");
        await submit.click();
        await expect(form.locator(".handover-refusal")).toContainText(
          next.label,
        );
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(next, "project"),
        );
        await releaseAnswers(page);
        await form
          .getByRole("button", { name: view.role.cancel, exact: true })
          .click();
        await expect(form).toHaveCount(0);
      } else if (refused === "replace without a pack") {
        await view.openMenu();
        await view.menu
          .getByRole("button", { name: view.handover.menu, exact: true })
          .click();
        const form = page.locator(".handover-panel");
        await expect(
          form.getByRole("radio", { name: view.handover.fresh, exact: true }),
        ).not.toBeChecked();
        const submit = form.getByRole("button", {
          name: view.handover.submit,
          exact: true,
        });
        await expect(submit).toHaveAccessibleDescription(
          new RegExp(saved.label),
        );
        await holdAnswers(page, "account.resolve");
        await submit.click();
        await expect(form.locator(".handover-refusal")).toContainText(
          next.label,
        );
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(next, "project"),
        );
        await releaseAnswers(page);
        await form
          .getByRole("button", { name: view.role.cancel, exact: true })
          .click();
        await expect(form).toHaveCount(0);
      } else {
        if (refused === "new") {
          await view.openMenu();
          await expect(fresh).toHaveAccessibleDescription(
            new RegExp(saved.label),
          );
        }
        await holdAnswers(page, "account.resolve");
        await (refused === "new" ? fresh : start).click();
        await answerIsLate(page);
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(next, "project"),
        );
        await releaseAnswers(page);
        await expect(page.locator(".launch-refusal")).toContainText(
          view.words.resolvedChanged(saved.label, next.label),
        );
      }
      const firstLaunch = {
        session:
          refused === "resume" || refused === "replace without a pack"
            ? "resume"
            : "new",
        expect_account_id: first.id,
        ...(refused === "replace" && { client: "claude_code" }),
      };
      expect(await view.relaunches()).toMatchObject([firstLaunch]);
      if (refused === "replace without a pack")
        expect((await view.relaunches())[0]).not.toHaveProperty("handover");
      if (refused === "resume") {
        await expect(line).toContainText(next.label);
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(saved, "client_default"),
        );
        await view.openMenu();
        await expect(fresh).toHaveAccessibleDescription(
          `Starts on “${saved.label}”, the default account ${view.words.paidStart}`,
        );
        await fresh.click();
      } else {
        await expect(line).toContainText(saved.label);
        await expect(cost).toHaveText(view.words.paidStart);
        await start.click();
      }
      await expect.poll(view.relaunches).toMatchObject([
        firstLaunch,
        {
          session: refused === "resume" ? "new" : "resume",
          expect_account_id: saved.id,
        },
      ]);
      expect((await view.relaunches())[1]).not.toHaveProperty("client");
    },
  );
}

for (const paid of [true, false]) {
  test(
    paid
      ? "ADE-1010 a paid interruption initially focuses Cancel"
      : "ADE-1010 a stop-only interruption still focuses its action",
    { tag: "@webkit" },
    async ({ page }) => {
      const next: Common_Account = {
        ...planned,
        overage: "none",
        ...(paid
          ? {
              kind: "api_key",
              sign_in: { ...planned.sign_in, method: "apiKey" },
            }
          : {}),
      };
      const view = await open(page, "en", 800, {
        accounts: [own, next],
        previews: { ...byPlan, new: preview(next, "start") },
      });

      await view.openMenu();
      const action = view.menu.getByRole("button", {
        name: view.role.newSession,
        exact: true,
      });
      if (paid)
        await expect(action).toHaveAccessibleDescription(
          new RegExp(view.words.paidStart),
        );
      await action.click();

      const question = page.getByRole("group", {
        name: view.role.confirmRunning,
      });
      const cancel = question.getByRole("button", {
        name: view.role.cancel,
        exact: true,
      });
      const accept = question.getByRole("button", {
        name: view.role.confirmYes(view.role.newSession),
        exact: true,
      });
      await expect(paid ? cancel : accept).toBeFocused();
      await expect(
        question.getByText(view.words.paidStart, { exact: true }),
      ).toHaveCount(paid ? 1 : 0);
      if (paid) await page.keyboard.press("Enter");
      else await cancel.click();
      await expect(question).toHaveCount(0);
      expect(await view.relaunches()).toEqual([]);
    },
  );
}

test(
  "89b a new charge warning moves focus from Restart to Cancel",
  {
    annotation: {
      type: "why-engines",
      description:
        "Focus and Enter must follow the changed terms in both engines.",
    },
  },
  async ({ page }) => {
    const account: Common_Account = { ...planned, overage: "none" };
    await addLateAnswers(page);
    const view = await open(page, "en", 800, {
      accounts: [own, account],
      previews: { ...byPlan, new: preview(account, "start") },
    });
    await view.openMenu();
    await view.menu
      .getByRole("button", { name: view.role.newSession, exact: true })
      .click();
    const question = page.getByRole("group", {
      name: view.role.confirmRunning,
    });
    const accept = question.getByRole("button", {
      name: view.role.confirmYes(view.role.newSession),
      exact: true,
    });
    const cancel = question.getByRole("button", {
      name: view.role.cancel,
      exact: true,
    });
    await expect(accept).toBeFocused();
    await publishEvent(page, "account.updated", 800, {
      account: { ...account, overage: "possible" },
    });
    await expect(
      question.getByText(view.words.overagePossible(account.label), {
        exact: true,
      }),
    ).toBeVisible();
    await expect(cancel, "A changed cost moves focus to Cancel").toBeFocused();
    await page.keyboard.press("Enter");
    await expect(question).toHaveCount(0);
    expect(await view.relaunches()).toEqual([]);
  },
);

for (const focus of ["Restart", "elsewhere"] as const) {
  test(
    `89b a changed charge warning with focus on ${focus}`,
    {
      annotation: {
        type: "why-engines",
        description: "Both engines must preserve or move focus as appropriate.",
      },
    },
    async ({ page }) => {
      const account: Common_Account = { ...planned, overage: "possible" };
      await addLateAnswers(page);
      const view = await open(page, "en", 800, {
        accounts: [own, account],
        previews: { ...byPlan, new: preview(account, "start") },
      });
      await view.openMenu();
      await view.menu
        .getByRole("button", { name: view.role.newSession, exact: true })
        .click();
      const question = page.getByRole("group", {
        name: view.role.confirmRunning,
      });
      const accept = question.getByRole("button", {
        name: view.role.confirmYes(view.role.newSession),
        exact: true,
      });
      const cancel = question.getByRole("button", {
        name: view.role.cancel,
        exact: true,
      });
      const elsewhere = page.locator(".role-tab-more");
      await expect(
        question.getByText(view.words.overagePossible(account.label), {
          exact: true,
        }),
      ).toBeVisible();
      const focused = focus === "Restart" ? accept : elsewhere;
      await focused.focus();
      await expect(focused).toBeFocused();
      await publishEvent(page, "account.updated", 800, {
        account: { ...account, overage: "unknown" },
      });
      await expect(
        question.getByText(view.words.overageUnknown(account.label), {
          exact: true,
        }),
      ).toBeVisible();
      if (focus === "Restart") {
        await expect(cancel).toBeFocused();
        await page.keyboard.press("Enter");
        await expect(question).toHaveCount(0);
      } else {
        await expect(elsewhere).toBeFocused();
        await cancel.click();
      }
      expect(await view.relaunches()).toEqual([]);
    },
  );
}

for (const answer of ["before", "after"] as const) {
  test(
    `89b restart charges: payer answer ${answer} the press`,
    {
      annotation: {
        type: "why-engines",
        description:
          "The phone restart focused the spending button in Chromium and Cancel in WebKit with the same account.",
      },
    },
    async ({ page }) => {
      const account: Common_Account = {
        ...legacyIncluded,
        sign_in: { ...legacyIncluded.sign_in, method: null },
      };
      await addLateAnswers(page, "account.resolve");
      const view = await open(page, "ru", 390, {
        accounts: [account],
        roles: [savedLegacyRole(legacyStopped(true))],
        previews: byPlan,
        resolves: true,
        unplanned: true,
      });

      await view.openMenu();
      await answerIsLate(page);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(account, "client_default"),
      );
      const restart = view.menu.getByRole("button", {
        name: view.role.newSession,
        exact: true,
      });
      if (answer === "before") {
        await releaseAnswers(page);
        await expect(restart).toHaveAccessibleDescription(
          new RegExp(view.words.maybePaidStart),
        );
      }
      await restart.click();

      const question = page.getByRole("group", {
        name: view.role.confirmRunning,
      });
      const cancel = question.getByRole("button", {
        name: view.role.cancel,
        exact: true,
      });
      const accept = question.getByRole("button", {
        name: view.role.confirmYes(view.role.newSession),
        exact: true,
      });
      await expect(question).toBeVisible();
      if (answer === "after") {
        const checking = question.getByRole("button", {
          name: view.words.checkingCharges,
          exact: true,
        });
        await expect
          .soft(
            checking,
            "Restart cannot be confirmed while its payer answer is held",
          )
          .toBeDisabled({ timeout: 1_000 });
        await expect.soft(cancel).toBeFocused({ timeout: 1_000 });
        expect(await view.relaunches()).toEqual([]);
        await releaseAnswers(page);
      }
      await expect(
        question.getByText(view.words.maybePaidStart, { exact: true }),
      ).toBeVisible();
      await expect(accept).toBeEnabled();
      await expect(cancel).toBeFocused();
      expect(await view.relaunches()).toEqual([]);
      await accept.click();
      await expect
        .poll(view.relaunches)
        .toMatchObject([{ session: "new", expect_account_id: account.id }]);
    },
  );
}

for (const reply of ["none", "error", "timeout"] as const) {
  test(
    `89b restart charges: the ${reply} answer allows a fresh confirmation`,
    {
      annotation: {
        type: "why-engines",
        description:
          "Verify the asynchronous restart button and focus in both phone browser engines.",
      },
    },
    async ({ page }) => {
      await addLateAnswers(page, "account.resolve");
      if (reply === "error") await refuseFromLoad(page, ["account.resolve"]);
      const view = await open(page, "ru", 390, {
        accounts: reply === "error" ? [] : [legacyIncluded],
        roles: [savedLegacyRole(legacyStopped(true))],
        previews: byPlan,
        unplanned: true,
      });

      await view.openMenu();
      await answerIsLate(page);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(legacyIncluded, "client_default"),
      );
      const action =
        reply === "error" ? view.role.restartSession : view.role.newSession;
      await view.menu
        .getByRole("button", { name: action, exact: true })
        .click();

      const question = page.getByRole("group", {
        name: view.role.confirmRunning,
      });
      const cancel = question.getByRole("button", {
        name: view.role.cancel,
        exact: true,
      });
      await expect(
        question.getByRole("button", {
          name: view.words.checkingCharges,
          exact: true,
        }),
      ).toBeDisabled();
      await expect(cancel).toBeFocused();
      const more = page.getByRole("button", {
        name: view.role.more,
        exact: true,
      });
      await more.focus();

      if (reply !== "timeout") await releaseAnswers(page);
      const accept = question.getByRole("button", {
        name: view.role.confirmYes(action),
        exact: true,
      });
      await expect(accept).toBeEnabled({ timeout: 8_000 });
      await expect(
        question.getByText(view.words.maybePaidStart, { exact: true }),
      ).toHaveCount(reply === "none" ? 0 : 1);
      await expect(more).toBeFocused();
      expect(await view.relaunches()).toEqual([]);

      if (reply === "error") {
        await accept.click();
        await expect
          .poll(view.relaunches)
          .toMatchObject([
            { session: "resume", expect_account_id: legacyIncluded.id },
          ]);
        return;
      }
      await cancel.click();
      await expect(question).toHaveCount(0);
      if (reply === "timeout") {
        await releaseAnswers(page);
        await expect(question).toHaveCount(0);
        expect(await view.relaunches()).toEqual([]);
      }
    },
  );
}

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
          await expect(row.locator(line)).toHaveText(amount);
          const fraction = await row
            .locator(`[data-window="${week.name}"] .ov-bar-fill`)
            .evaluate((fill) => {
              const track = fill.parentElement;
              if (!track) throw new Error("Missing Limits bar track");
              return (
                fill.getBoundingClientRect().width /
                track.getBoundingClientRect().width
              );
            });
          expect(fraction, "the Limits fill retains all 57.5%").toBeCloseTo(
            0.575,
            3,
          );
          const spentWindow = page.locator(
            `[data-account="${spent.id}"] [data-window="${week.name}"]`,
          );
          await expect(spentWindow.locator(".usage-percent")).toHaveText(
            language === "ru" ? "0 %" : "0%",
          );
          const spentReset = spentWindow.locator("time");
          await expect(spentReset).toHaveText(
            language === "ru" ? "31 дек., 08:00" : "Dec 31, 08:00",
          );
          await expect(
            spentWindow.locator(".limits-window-number"),
          ).toContainText(language === "ru" ? "Кончился" : "Used up");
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
          await expect(row.locator(line)).toHaveText(amount);
          await expect(detail.locator(".usage-detail-name")).toHaveText(
            measured.label,
          );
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
          "Занято 24 % недели (Sonnet) из 30 %, отведённых проекту. Работа вне adehq тоже считается.",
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
      const roleLimit = page
        .locator(".role-tab-facts")
        .getByText("неделя (Sonnet): осталось меньше 1 %", { exact: true });
      await expect(roleLimit).toBeHidden();
      await page
        .locator(".project-terminals .role-tab-header")
        .getByRole("button", { name: /^Об агенте(?:$|,)/ })
        .click();
      await expect(roleLimit).toBeVisible();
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
      await expect(remaining.locator(".usage-percent")).toHaveText("1 %");
      await expect(remaining.locator("[data-account-status]")).toHaveText(
        "Почти кончился",
      );
      await expect(remaining.locator(".limits-window-number")).toContainText(
        "Почти кончился",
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
      "color-mix(in srgb, var(--text) 10%, transparent)",
    );
    const note = exhausted.getByText("Кончился", { exact: true });
    await expect(note).toBeVisible();
    const zero = exhausted.locator(".usage-percent");
    await expect(zero).toHaveText("0 %");
    await expectTone(zero, "color", "var(--danger)");
    await expect(exhausted.locator(".limits-period time")).toHaveText(
      "31 дек., 08:00",
    );
    for (const { account, left, tone } of toneAccounts.slice(0, 2)) {
      const limit = row(account.id);
      await expect(limit.locator(".usage-percent")).toHaveText(`${left} %`);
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
  language: Language = "ru",
  restoreLimit?: Common_Terminal["restore_limit"],
) {
  const stopped = legacyStopped(true);
  const terminal: Common_Terminal = {
    ...stopped,
    state: "running",
    ...(restoreLimit && { restore_limit: restoreLimit }),
    accounts: account ? [resolvedLaunch(account, "role").binding] : [],
    agent: {
      ...stopped.agent,
      client: "antigravity",
      model: "gemini-4-neon-high",
      state: "waiting_input",
      session: { ...stopped.agent.session, client: "antigravity" },
    },
  };
  return open(page, language, 800, {
    terminal,
    previews: byPlan,
    unplanned: true,
    resolves: true,
    accounts: [
      own,
      googleCloudRestart,
      ...(account && account.id !== googleCloudRestart.id ? [account] : []),
    ],
    roles: [
      {
        ...savedLegacyRole(terminal),
        client: "antigravity",
        model: "gemini-4-neon-high",
      },
    ],
    resolveAntigravity: resolvedLaunch(googleCloudRestart, "role"),
  });
}

test(
  "89b restart charges: Replace waits for its payer answer",
  {
    annotation: {
      type: "why-engines",
      description:
        "Both engines must keep the spending action disabled and Cancel focused while the answer is held.",
    },
  },
  async ({ page }) => {
    await addLateAnswers(page);
    const view = await runningAntigravity(page);
    await holdAnswers(page, "account.resolve");
    await view.openMenu();
    await view.menu
      .getByRole("button", {
        name: view.handover.menuWithoutAccount,
        exact: true,
      })
      .click();
    const panel = page.locator(".handover-panel");
    await panel
      .getByRole("radio", { name: view.handover.fresh, exact: true })
      .click();
    await answerIsLate(page);
    await panel
      .getByRole("button", { name: view.handover.submit, exact: true })
      .click();

    const question = page.getByRole("group", {
      name: view.role.confirmRunning,
    });
    const cancel = question.getByRole("button", {
      name: view.role.cancel,
      exact: true,
    });
    await expect(
      question.getByRole("button", {
        name: view.words.checkingCharges,
        exact: true,
      }),
      "Replace cannot be confirmed while its payer answer is held",
    ).toBeDisabled();
    await expect(cancel).toBeFocused();
    expect(await view.relaunches()).toEqual([]);

    await releaseAnswers(page);
    await expect(
      question.getByText(ru.core.antigravityRoute.warning, { exact: true }),
    ).toBeVisible();
    await expect(
      question.getByRole("button", {
        name: view.role.confirmYes(view.handover.submit),
        exact: true,
      }),
    ).toBeEnabled();
    await expect(cancel).toBeFocused();
    await cancel.click();
    await expect(question).toHaveCount(0);
    expect(await view.relaunches()).toEqual([]);
  },
);

async function paletteRelaunch(
  page: Page,
  session: "new" | "resume",
  language: Language = "ru",
) {
  const words = catalogs[language];
  await page.keyboard.press("Control+K");
  const palette = page.getByRole("dialog", { name: words.shell.palette.title });
  const label =
    session === "new"
      ? words.actions.labels.roleRestart
      : words.terminal.role.restartSession;
  await palette.getByRole("combobox").fill(label);
  await palette.getByRole("option", { name: label, exact: true }).click();
  return page.locator(".core-confirm");
}

const consentVisitCoverage = [
  {
    type: "why-engines",
    description:
      "Tab visits and browser history must dismiss spending consent in Chromium and WebKit.",
  },
  {
    type: "why-languages",
    description:
      "Both locales must reach the same consent from their translated action names and show their own warning.",
  },
];

async function switchConsentTabs(page: Page, language: Language) {
  const labels = catalogs[language].projectTabs.tabs;
  const tabs = page.locator(".project-tabs");
  const agents = tabs.getByRole("tab", { name: labels.agents, exact: true });
  const terminals = tabs.getByRole("tab", {
    name: labels.terminals,
    exact: true,
  });
  await agents.click();
  await expect(agents).toHaveAttribute("aria-selected", "true");
  await terminals.click();
  await expect(terminals).toHaveAttribute("aria-selected", "true");
}

for (const language of ["ru", "en"] as const) {
  for (const visit of ["tabs", "history"] as const) {
    for (const action of ["palette", "replace", "restore-limit"] as const) {
      test(
        `ADE-1073 B1 ${action} spending question ends on ${visit} (${language})`,
        { annotation: consentVisitCoverage },
        async ({ page }) => {
          const words = catalogs[language];
          if (action === "replace") await addLateAnswers(page);
          const ordinary = {
            ...antigravitySubscription,
            id: "12345678-0000-7000-8000-123456789abc",
            overage: "none" as const,
          };
          const view = await runningAntigravity(
            page,
            action === "restore-limit" ? googleCloudRestart : ordinary,
            language,
            // The core records the restore limit on a stopped generation.
            // Keep it on a running fixture to exercise the account-ID-only guard.
            action === "restore-limit" ? { resets_at: null } : undefined,
          );
          const address = page.url();
          const away = new URL(address);
          away.searchParams.set("tab", "agents");
          away.searchParams.delete("terminal");
          if (visit === "history") {
            await page.evaluate(
              ({ address, away }) => {
                history.replaceState(null, "", away);
                history.pushState(null, "", address);
              },
              { address, away: away.href },
            );
          }

          const question = page.locator(".core-confirm");
          const label =
            action === "replace" ? view.handover.submit : view.role.newSession;
          if (action === "replace") {
            // Submit while the form has no account resolution. The confirmation
            // requests its own resolution and can then show the Cloud warning.
            await holdAnswers(page, "account.resolve");
            await view.openMenu();
            await view.menu
              .getByRole("button", {
                name: view.handover.menuWithoutAccount,
                exact: true,
              })
              .click();
            await answerIsLate(page);
            await page
              .locator(".handover-panel")
              .getByRole("button", { name: view.handover.submit, exact: true })
              .click();
            await expect(question).toBeVisible();
            await releaseAnswers(page);
          } else {
            await paletteRelaunch(page, "new", language);
          }
          await expect(
            question.getByText(words.core.antigravityRoute.warning, {
              exact: true,
            }),
          ).toBeVisible();
          await expect(
            question.getByRole("button", {
              name: view.role.confirmYes(label),
              exact: true,
            }),
          ).toBeEnabled();
          expect(await view.changed()).toEqual([]);

          if (visit === "tabs") {
            await switchConsentTabs(page, language);
          } else {
            await page.goBack();
            await expect(page).toHaveURL(away.href);
            await page.goForward();
            await expect(page).toHaveURL(address);
          }
          await expect(page.locator(".role-tab-lead")).toBeVisible();
          expect(await view.changed()).toEqual([]);
          await expect(
            question,
            "spending question must be dismissed when revisiting the page",
          ).toHaveCount(0);
        },
      );
    }
  }

  test(
    `ADE-1073 B1 Stop question survives a tab visit (${language})`,
    { annotation: consentVisitCoverage },
    async ({ page }) => {
      const view = await runningAntigravity(page, googleCloudRestart, language);
      const question = page.locator(".core-confirm");
      const stop = question.getByRole("button", {
        name: view.role.confirmYes(view.role.stop),
        exact: true,
      });
      await page
        .locator(".role-tab-lead")
        .getByRole("button", { name: view.role.stop, exact: true })
        .click();
      await expect(stop).toBeVisible();
      await switchConsentTabs(page, language);
      await expect(stop).toBeVisible();
      expect(await view.changed()).toEqual([]);
      await question
        .getByRole("button", { name: view.role.cancel, exact: true })
        .click();
      await expect(question).toHaveCount(0);
    },
  );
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
    await expect(
      question.getByRole("button", {
        name: ru.core.launchAccount.checkingCharges,
        exact: true,
      }),
    ).toBeDisabled();
    await expect(confirm).toHaveCount(0);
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
  "89b a press that begins while charges are checked cannot restart",
  {
    annotation: {
      type: "why-engines",
      description:
        "Disabled buttons route pointer input differently in Chromium and WebKit.",
    },
  },
  async ({ page }) => {
    const free: Common_Account = {
      ...antigravitySubscription,
      id: "01a254bc-f780-7004-8004-5eed00000490",
      overage: "none",
    };
    await addLateAnswers(page);
    const view = await runningAntigravity(page, free);
    await holdAnswers(page, "account.resolve");
    const question = await paletteRelaunch(page, "new");
    const checking = question.getByRole("button", {
      name: view.words.checkingCharges,
      exact: true,
    });
    await answerIsLate(page);
    await expect(checking).toBeDisabled();
    await answerWith(page, "account.resolve", resolvedLaunch(free, "role"));
    const before = await receivedTimes(page, "account.resolve");
    const button = await checking.boundingBox();
    if (!button) throw new Error("The charge check has no pointer target");
    await page.mouse.move(
      button.x + button.width / 2,
      button.y + button.height / 2,
    );
    await page.mouse.down();
    try {
      await releaseAnswers(page);
      await expect
        .poll(() => receivedTimes(page, "account.resolve"))
        .toBeGreaterThan(before);
      await expect(
        checking,
        "The checking button stays disabled during the press",
      ).toBeDisabled();
    } finally {
      await page.mouse.up();
    }
    expect(await view.relaunches()).toEqual([]);
    await question
      .getByRole("button", { name: view.role.confirmYes(view.role.newSession) })
      .click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "new", expect_account_id: free.id }]);
  },
);

test(
  "89b a question opened during a press checks charges before confirming",
  {
    annotation: {
      type: "why-engines",
      description:
        "A pointer held across a keyboard action must block confirmation.",
    },
  },
  async ({ page }) => {
    const free: Common_Account = {
      ...antigravitySubscription,
      id: "01a254bc-f780-7004-8004-5eed00000490",
      overage: "none",
    };
    await addLateAnswers(page);
    const view = await runningAntigravity(page, free);
    await view.openMenu();
    await holdAnswers(page, "account.resolve");
    const menuButton = view.menu.getByRole("button", {
      name: view.role.newSession,
      exact: true,
    });
    const target = await menuButton.boundingBox();
    if (!target) throw new Error("The restart menu has no pointer target");
    await page.mouse.move(
      target.x + target.width / 2,
      target.y + target.height / 2,
    );
    await page.mouse.down();
    const question = page.locator(".core-confirm");
    const yes = question.locator("button.danger");
    try {
      await page.keyboard.press("Control+K");
      const palette = page.getByRole("dialog", {
        name: ru.shell.palette.title,
      });
      const label = ru.actions.labels.roleRestart;
      await palette.getByRole("combobox").fill(label);
      await expect(
        palette.getByRole("option", { name: label, exact: true }),
      ).toBeVisible();
      await page.keyboard.press("Enter");
      await answerIsLate(page);
      await expect(
        yes,
        "A question opened during a press cannot confirm",
      ).toBeDisabled();
      await expect(yes).toHaveText(view.words.checkingCharges);
      await page.locator(".role-tab-header").focus();
      await yes.press("Enter");
      await yes.dispatchEvent("click");
      expect(await view.relaunches()).toEqual([]);
    } finally {
      await page.mouse.move(1, 1);
      await page.mouse.up();
    }
    await answerWith(page, "account.resolve", resolvedLaunch(free, "role"));
    await releaseAnswers(page);
    await expect(yes).toHaveText(view.role.confirmYes(view.role.newSession));
    await yes.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "new", expect_account_id: free.id }]);
  },
);

test(
  "ADE-1168 the first enabled restart confirmation relaunches once",
  {
    annotation: {
      type: "why-engines",
      description:
        "A keyboard restart during a pointer press must be answerable in Chromium and WebKit.",
    },
  },
  async ({ page }) => {
    const free: Common_Account = {
      ...antigravitySubscription,
      id: "01a254bc-f780-7004-8004-5eed00000490",
      overage: "none",
    };
    await page.clock.install();
    await addLateAnswers(page);
    const view = await runningAntigravity(page, free);
    await view.openMenu();
    const menuButton = view.menu.getByRole("button", {
      name: view.role.newSession,
      exact: true,
    });

    await holdAnswers(page, "account.resolve");
    const gestures = await menuButton.evaluateHandle((menu) => {
      const events: { type: string; trusted: boolean; target: string }[] = [];
      for (const type of [
        "pointerdown",
        "pointerup",
        "pointercancel",
        "click",
        "blur",
      ]) {
        window.addEventListener(
          type,
          (event) => {
            const button =
              event.target instanceof Element && event.target.closest("button");
            events.push({
              type,
              trusted: event.isTrusted,
              target:
                button === menu
                  ? "menu"
                  : button && button.matches(".core-confirm button.danger")
                    ? "yes"
                    : "away",
            });
          },
          type !== "blur",
        );
      }
      return events;
    });
    const question = page.locator(".core-confirm");
    const yes = question.locator("button.danger");
    const target = await menuButton.boundingBox();
    if (!target) throw new Error("The restart menu has no pointer target");
    await page.mouse.move(
      target.x + target.width / 2,
      target.y + target.height / 2,
    );
    await page.mouse.down();
    try {
      await page.keyboard.press("Control+K");
      const palette = page.getByRole("dialog", {
        name: ru.shell.palette.title,
      });
      const label = ru.actions.labels.roleRestart;
      await palette.getByRole("combobox").fill(label);
      await expect(
        palette.getByRole("option", { name: label, exact: true }),
      ).toBeVisible();
      await page.keyboard.press("Enter");
      await answerIsLate(page);
      await expect(yes).toBeDisabled();
      await expect(yes).toHaveText(view.words.checkingCharges);
      await expect(menuButton).toHaveCount(0);
      await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
    } finally {
      await page.mouse.move(1, 1);
      await page.mouse.up();
    }
    const release = await gestures.jsonValue();
    expect(
      release,
      "Releasing away must leave the hold on its pointerup timer",
    ).toEqual([
      { type: "pointerdown", trusted: true, target: "menu" },
      { type: "pointerup", trusted: true, target: "away" },
    ]);

    await page.clock.runFor(399);
    await answerWith(page, "account.resolve", resolvedLaunch(free, "role"));
    const before = await receivedTimes(page, "account.resolve");
    await releaseAnswers(page);
    await expect
      .poll(() => receivedTimes(page, "account.resolve"))
      .toBeGreaterThan(before);
    expect(await view.relaunches()).toEqual([]);

    // Click as soon as consent is enabled.
    const checkingAt399 = !(await yes.isEnabled());
    if (checkingAt399) {
      await expect(yes).toHaveText(view.words.checkingCharges);
      await page.clock.runFor(1);
    }
    await expect(yes).toBeEnabled();
    await expect(yes).toHaveText(view.role.confirmYes(view.role.newSession));
    const payer = question.getByText(
      view.words.startsOn(free.label, view.words.roleAccount),
      { exact: true },
    );
    const showedFreeAccount = await payer.isVisible();
    const button = await yes.boundingBox();
    if (!button) throw new Error("The confirmation has no pointer target");
    await page.mouse.click(
      button.x + button.width / 2,
      button.y + button.height / 2,
    );
    expect((await gestures.jsonValue()).slice(release.length)).toEqual([
      { type: "pointerdown", trusted: true, target: "yes" },
      { type: "pointerup", trusted: true, target: "yes" },
      { type: "click", trusted: true, target: "yes" },
    ]);
    await expect
      .poll(view.relaunches, {
        message: "The first enabled Yes relaunches once",
      })
      .toMatchObject([{ session: "new", expect_account_id: free.id }]);
    expect(showedFreeAccount, "Yes showed the account it authorized").toBe(
      true,
    );
    expect(checkingAt399, "Yes waits for the held account at 399 ms").toBe(
      true,
    );
  },
);

test(
  "ADE-1168 a changed payer during a Yes press waits for fresh consent",
  {
    annotation: {
      type: "why-engines",
      description:
        "A press on changed terms must keep keyboard focus in Chromium and WebKit.",
    },
  },
  async ({ page }, info) => {
    const previous = legacyIncluded;
    const next: Common_Account = { ...planned, overage: "none" };
    const role = savedLegacyRole(legacyStopped(true));
    const op = "account.plan.preview";
    await addLateAnswers(page);
    const view = await open(page, "ru", 1200, {
      accounts: [previous, next],
      roles: [role],
      previews: {
        new: preview(previous, "start"),
        resume: preview(previous, "resume"),
      },
    });
    await askCodexRestartFromPalette(page);
    const question = page.getByRole("group", {
      name: view.role.confirmRunning,
    });
    const yes = question.locator("button.danger");
    const previousLine = question.getByText(previous.label);
    const nextLine = question.getByText(next.label);
    await expect(previousLine).toBeVisible();
    await expect(yes).toBeEnabled();
    await yes.focus();
    await expect(yes).toBeFocused();

    const button = await yes.boundingBox();
    if (!button) throw new Error("The confirmation has no pointer target");
    await page.mouse.move(
      button.x + button.width / 2,
      button.y + button.height / 2,
    );
    await page.mouse.down();
    try {
      await holdAnswers(page, op);
      await answerWith(page, op, preview(next, "resume"));
      const reads = await resumePreviewTimes(page, role.id);
      await publishEvent(page, "account.updated", 800, {
        account: { ...previous, updated_at: new Date().toISOString() },
      });
      await expect
        .poll(() => resumePreviewTimes(page, role.id))
        .toBeGreaterThan(reads);
      const before = await receivedTimes(page, op);
      await releaseAnswers(page);
      await expect.poll(() => receivedTimes(page, op)).toBeGreaterThan(before);
      await expect(yes).toBeDisabled();
      await expect(yes).toHaveText(view.words.checkingCharges);
      await expect(previousLine).toBeVisible();
      await expect(nextLine).toHaveCount(0);
      await expect(yes).toBeFocused();
      await shot(page, {
        path: info.outputPath("ade-1168-checking-ru-1200.png"),
      });
      expect(await view.relaunches()).toEqual([]);
    } finally {
      await page.mouse.up();
    }

    await expect(nextLine).toBeVisible();
    await expect(previousLine).toHaveCount(0);
    await expect(yes).toBeEnabled();
    await expect(yes).toBeFocused();
    expect(await view.relaunches()).toEqual([]);
    await page.keyboard.press("Enter");
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "resume", expect_account_id: next.id }]);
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
    await expect(form.start).toBeEnabled({ timeout: 6_500 });
    const moved = await pressThroughAnswer(page, form.start, async () => {
      await expect.poll(() => receivedTimes(page, op)).toBeGreaterThan(answers);
      await expect(warning).toHaveCount(0);
    });
    expect(moved).toBeLessThan(1);
    await expect.poll(form.view.changed).toEqual(["agent.start"]);
    await expect(warning).toBeVisible();
    const notice = (await warning.boundingBox())!;
    const button = (await form.start.boundingBox())!;
    expect(notice.y + notice.height).toBeLessThanOrEqual(button.y);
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

const codexPayer = { kind: "way" } as const;
const codexPayerLine = ru.waiting.payer.unknown(codexPayer);
const codexPayerWarning = `${codexPayerLine} ${ru.waiting.payer.resumeCodex}`;
const payerEngines = {
  type: "why-engines",
  description:
    "Both engines must hold confirmation while the payer is unknown and put focus on Cancel when the warning appears.",
};

async function askCodexRestartFromPalette(page: Page) {
  await page.keyboard.press("Control+K");
  const palette = page.getByRole("dialog", { name: ru.shell.palette.title });
  const label = ru.terminal.role.restartSession;
  await palette.getByRole("combobox").fill(label);
  const restart = palette.getByRole("option", { name: label, exact: true });
  await expect(
    restart,
    "The palette opens the restart question while the payer is being checked",
  ).toBeEnabled();
  await restart.click();
}

for (const route of [
  "planned menu",
  "unplanned menu",
  "unplanned palette",
] as const) {
  test(
    `89b payer review: the ${route} warns before restarting a Codex conversation`,
    { annotation: payerEngines },
    async ({ page }) => {
      const account: Common_Account = {
        ...legacyIncluded,
        overage: "possible",
      };
      const planned = route === "planned menu";
      const palette = route === "unplanned palette";
      if (!planned) await addLateAnswers(page, "account.resolve");
      const cost = ru.core.launchAccount.overagePossible(account.label);
      const view = await open(page, "ru", 1200, {
        accounts: [account],
        roles: [savedLegacyRole(legacyStopped(true))],
        previews: {
          new: preview(account, "start"),
          resume: { ...preview(account, "resume"), paid_elsewhere: codexPayer },
        },
        ...(planned ? {} : { unplanned: true, resolves: true }),
      });
      const question = page.getByRole("group", {
        name: view.role.confirmRunning,
      });
      if (palette) {
        await answerWith(page, "account.resolve", {
          ...resolvedLaunch(account, "role"),
          paid_elsewhere: codexPayer,
        });
        await askCodexRestartFromPalette(page);
        await expect(
          question.locator("button.danger"),
          "Unknown payer disables Restart",
        ).toBeDisabled();
        await releaseAnswers(page);
      } else {
        await view.openMenu();
        if (!planned) {
          await answerIsLate(page);
          await answerWith(page, "account.resolve", {
            ...resolvedLaunch(account, "role"),
            paid_elsewhere: codexPayer,
          });
          await releaseAnswers(page);
        }
        await expect(view.menu).toContainText(codexPayerLine);
        await view.menu
          .getByRole("button", { name: view.role.restartSession, exact: true })
          .click();
      }
      await expect(
        question.locator(".role-launch-cost"),
        "Restart names the conversation's payer before the account cost",
      ).toHaveText(`${codexPayerWarning} ${cost}`);
      await expect(
        question.getByRole("button", { name: view.role.cancel, exact: true }),
      ).toBeFocused();
      expect(await view.relaunches()).toEqual([]);
      await question.locator("button.danger").click();
      await expect
        .poll(view.relaunches)
        .toMatchObject([{ session: "resume", expect_account_id: account.id }]);
    },
  );
}

test(
  "89b payer review: a planned new session shows only the account cost",
  { annotation: payerEngines },
  async ({ page }) => {
    const account: Common_Account = { ...legacyIncluded, overage: "possible" };
    const view = await open(page, "ru", 1200, {
      accounts: [account],
      previews: {
        new: preview(account, "start"),
        resume: { ...preview(account, "resume"), paid_elsewhere: codexPayer },
      },
    });
    await view.openMenu();
    await expect(view.menu).toContainText(codexPayerLine);
    await view.menu
      .getByRole("button", { name: view.role.newSession, exact: true })
      .click();
    const question = page.getByRole("group", {
      name: view.role.confirmRunning,
    });
    await expect(question.locator(".role-launch-cost")).toHaveText(
      ru.core.launchAccount.overagePossible(account.label),
    );
    await expect(
      question.getByText(codexPayerLine, { exact: false }),
    ).toHaveCount(0);
    await question.locator("button.danger").click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "new", expect_account_id: account.id }]);
  },
);

for (const [planned, answer] of [
  [true, "pending"],
  [true, "error"],
  [true, "timeout"],
  [false, "error"],
  [false, "timeout"],
] as const) {
  test(
    `89b payer review: Codex restart while the ${planned ? "planned" : "unplanned"} payer check is ${answer}`,
    { annotation: payerEngines },
    async ({ page }) => {
      if (answer === "timeout") await page.clock.install();
      const op = planned ? "account.plan.preview" : "account.resolve";
      await addLateAnswers(page, answer === "error" ? undefined : op);
      if (answer === "error") await refuseFromLoad(page, [op]);
      const account = legacyIncluded;
      const view = await open(page, "ru", 1200, {
        accounts: [account],
        roles: [savedLegacyRole(legacyStopped(true))],
        previews: {
          new: preview(account, "start"),
          resume: preview(account, "resume"),
        },
        ...(planned ? {} : { unplanned: true, resolves: true }),
      });
      const question = page.getByRole("group", {
        name: view.role.confirmRunning,
      });
      const yes = question.locator("button.danger");
      await askCodexRestartFromPalette(page);
      if (answer !== "error") {
        await expect(yes, "Unknown payer disables Restart").toBeDisabled();
        await expect(yes).toHaveText(view.words.checkingCharges);
        await expect(
          question.getByRole("button", { name: view.role.cancel, exact: true }),
        ).toBeFocused();
        await yes.dispatchEvent("click");
        expect(await view.relaunches()).toEqual([]);
        if (answer === "pending") {
          await answerWith(page, op, {
            ...preview(account, "resume"),
            paid_elsewhere: codexPayer,
          });
          await releaseAnswers(page);
        } else await page.clock.fastForward(5_000);
      }
      const warning =
        answer === "pending" ? codexPayerWarning : view.words.maybePaidStart;
      await expect(
        question.locator(".role-launch-cost"),
        "Restart shows the payer result or fallback before it can confirm",
      ).toHaveText(warning);
      await expect(yes).toBeEnabled();
      expect(await view.relaunches()).toEqual([]);
      await yes.click();
      await expect.poll(view.relaunches).toHaveLength(1);
    },
  );
}

test(
  "89b payer review: a changed Codex payer cancels a press already under way",
  { annotation: payerEngines },
  async ({ page }) => {
    await addLateAnswers(page);
    const account = legacyIncluded;
    const view = await open(page, "ru", 1200, {
      accounts: [account],
      roles: [savedLegacyRole(legacyStopped(true))],
      previews: {
        new: preview(account, "start"),
        resume: preview(account, "resume"),
      },
    });
    await view.openMenu();
    await expect(view.menu).toContainText(account.label);
    await view.menu
      .getByRole("button", { name: view.role.restartSession, exact: true })
      .click();
    const question = page.getByRole("group", {
      name: view.role.confirmRunning,
    });
    const yes = question.locator("button.danger");
    await expect(yes).toBeFocused();
    const box = await yes.boundingBox();
    if (!box) throw new Error("Restart has no pointer target");
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    try {
      const received = await receivedTimes(page, "account.plan.preview");
      await answerWith(page, "account.plan.preview", {
        ...preview(account, "resume"),
        paid_elsewhere: codexPayer,
      });
      await publishEvent(page, "account.updated", 800, {
        account: { ...account, updated_at: new Date().toISOString() },
      });
      await expect
        .poll(() => receivedTimes(page, "account.plan.preview"))
        .toBeGreaterThan(received);
      await expect(
        question.getByRole("button", { name: view.role.cancel, exact: true }),
        "A changed conversation payer moves focus to Cancel",
      ).toBeFocused();
      await yes.dispatchEvent("click");
      expect(await view.relaunches()).toEqual([]);
    } finally {
      await page.mouse.move(1, 1);
      await page.mouse.up();
    }
    await expect(question.locator(".role-launch-cost")).toHaveText(
      codexPayerWarning,
    );
    await yes.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "resume", expect_account_id: account.id }]);
  },
);

for (const gesture of ["pointer after blur", "held Space"] as const) {
  test(
    `ADE-1092 restart confirmation requires a fresh press (${gesture})`,
    { annotation: payerEngines },
    async ({ page }) => {
      const pointer = gesture === "pointer after blur";
      const account = legacyIncluded;
      const next: Common_Account = pointer
        ? legacyKey
        : { ...chosen, overage: "none" };
      await addLateAnswers(page);
      const view = await open(page, "ru", 1200, {
        accounts: [account, next],
        roles: [savedLegacyRole(legacyStopped(true))],
        previews: {
          new: preview(account, "start"),
          resume: preview(account, "resume"),
        },
      });
      await view.openMenu();
      await expect(view.menu).toContainText(account.label);
      await view.menu
        .getByRole("button", { name: view.role.restartSession, exact: true })
        .click();
      const question = page.getByRole("group", {
        name: view.role.confirmRunning,
      });
      const yes = question.locator("button.danger");
      const cost = question.locator(".role-launch-cost");
      await expect(yes).toBeFocused();
      await expect(yes).toBeEnabled();
      await expect(cost).toHaveCount(0);
      if (pointer) {
        await yes.hover();
        await page.mouse.down();
        await page.evaluate(() => window.dispatchEvent(new Event("blur")));
      } else {
        await page.keyboard.down("Space");
      }

      const received = await receivedTimes(page, "account.plan.preview");
      await answerWith(page, "account.plan.preview", preview(next, "resume"));
      await publishEvent(page, "account.updated", 800, {
        account: { ...next, updated_at: new Date().toISOString() },
      });
      await expect
        .poll(() => receivedTimes(page, "account.plan.preview"))
        .toBeGreaterThan(received);
      if (pointer) {
        await expect(cost).toHaveText(view.words.paidStart);
        await expect(yes).toBeEnabled();
        await yes.hover();
        await page.mouse.up();
      } else {
        await expect(cost).toHaveCount(0);
        await page.keyboard.up("Space");
      }

      expect(
        await view.relaunches(),
        "the original press sent a restart",
      ).toEqual([]);
      await expect(question).toBeVisible();
      await expect(question).toContainText(next.label);
      if (pointer) await expect(cost).toHaveText(view.words.paidStart);
      else await expect(cost).toHaveCount(0);
      await yes.click();
      await expect
        .poll(view.relaunches)
        .toMatchObject([{ session: "resume", expect_account_id: next.id }]);
    },
  );
}

test(
  "89b payer freshness: stable terminal updates leave the open menu's account reads alone",
  { annotation: payerEngines },
  async ({ page }) => {
    await addLateAnswers(page, "account.resolve");
    const terminal: Common_Terminal = {
      ...legacyStopped(true),
      state: "running",
      generation: 2,
    };
    const account = legacyIncluded;
    const view = await open(page, "ru", 1200, {
      accounts: [account],
      roles: [savedLegacyRole(terminal)],
      terminal,
      previews: byPlan,
      unplanned: true,
      resolves: true,
    });
    const beforeMenu = await resolutionRequests(page);
    await view.openMenu();
    await answerIsLate(page);
    await answerWith(page, "account.resolve", {
      ...resolvedLaunch(account, "role"),
      paid_elsewhere: codexPayer,
    });
    await releaseAnswers(page);
    await expect(view.menu).toContainText(codexPayerLine);
    const initial = await resolutionRequests(page);
    console.info("Account resolutions at menu opening", {
      beforeMenu,
      initial,
    });
    const openingReads = initial.length;
    expect(openingReads).toBeGreaterThan(0);
    await expect
      .poll(() => receivedTimes(page, "account.resolve"))
      .toBe(openingReads);
    for (const update of [1, 2, 3]) {
      const title = `Codex worker ${update}`;
      await publishEvent(page, "terminal.updated", 800 + update, {
        terminal: { ...terminal, title },
      });
      await expect(
        page.locator(".role-tab-header").getByRole("heading", { name: title }),
      ).toHaveText(title);
    }
    expect(
      await sentTimes(page, "account.resolve"),
      "Terminal updates leave the account lookup count unchanged",
    ).toBe(openingReads);
  },
);

test(
  "89b payer freshness: a stale plan preview cannot confirm a Codex restart",
  { annotation: payerEngines },
  async ({ page }) => {
    await page.clock.install();
    await addLateAnswers(page);
    const account = legacyIncluded;
    const view = await open(page, "ru", 1200, {
      accounts: [account],
      previews: {
        new: preview(account, "start"),
        resume: preview(account, "resume"),
      },
    });
    const op = "account.plan.preview";
    await expect.poll(() => receivedTimes(page, op)).toBeGreaterThanOrEqual(2);
    await page.clock.fastForward(5_001);
    await holdAnswers(page, op);
    await answerWith(page, op, {
      ...preview(account, "resume"),
      paid_elsewhere: codexPayer,
    });
    await askCodexRestartFromPalette(page);
    const question = page.getByRole("group", {
      name: view.role.confirmRunning,
    });
    const yes = question.locator("button.danger");
    await expect(
      yes,
      "A stale plan preview cannot confirm Restart",
    ).toBeDisabled();
    await expect(yes).toHaveText(view.words.checkingCharges);
    await expect(
      question.getByRole("button", { name: view.role.cancel, exact: true }),
    ).toBeFocused();
    await answerIsLate(page);
    await yes.dispatchEvent("click");
    expect(await view.relaunches()).toEqual([]);
    await releaseAnswers(page);
    await expect(question.locator(".role-launch-cost")).toHaveText(
      codexPayerWarning,
    );
    await expect(yes).toBeEnabled();
    expect(await view.relaunches()).toEqual([]);
    await yes.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "resume", expect_account_id: account.id }]);
  },
);

test(
  "89b payer freshness: a newer pending plan request takes precedence over a recent answer",
  { annotation: payerEngines },
  async ({ page }) => {
    await page.clock.install();
    await addLateAnswers(page);
    const account = legacyIncluded;
    const view = await open(page, "ru", 1200, {
      accounts: [account],
      previews: {
        new: preview(account, "start"),
        resume: preview(account, "resume"),
      },
    });
    const op = "account.plan.preview";
    await expect.poll(() => receivedTimes(page, op)).toBeGreaterThanOrEqual(2);
    const roleId = terminals[0]!.agent!.role_id;
    const resumeReads = () => resumePreviewTimes(page, roleId);
    const initialReads = await resumeReads();
    await holdAnswers(page, op);
    await answerWith(page, op, {
      ...preview(account, "resume"),
      paid_elsewhere: codexPayer,
    });
    await publishEvent(page, "account.updated", 801, {
      account: { ...account, updated_at: new Date().toISOString() },
    });
    await expect.poll(resumeReads).toBeGreaterThan(initialReads);
    const asked = await resumeReads();
    await askCodexRestartFromPalette(page);
    const question = page.getByRole("group", {
      name: view.role.confirmRunning,
    });
    const yes = question.locator("button.danger");
    await expect(
      yes,
      "A newer plan request keeps Restart disabled",
    ).toBeDisabled();
    await expect(yes).toHaveText(view.words.checkingCharges);
    await yes.dispatchEvent("click");
    expect(await view.relaunches()).toEqual([]);
    // The palette also reads the role's plan status without a session.
    expect(await resumeReads()).toBe(asked);
    await releaseAnswers(page);
    await expect(question.locator(".role-launch-cost")).toHaveText(
      codexPayerWarning,
    );
    await expect(yes).toBeEnabled();
    expect(await view.relaunches()).toEqual([]);
    await yes.click();
    await expect
      .poll(view.relaunches)
      .toMatchObject([{ session: "resume", expect_account_id: account.id }]);
  },
);

test("@webkit ADE-1170 a threshold refusal opens project limit settings at 390", async ({
  page,
}, info) => {
  const policy = ru.accounts.limitPolicy;
  const view = await open(page, "ru", 390, {
    previews: byPlan,
    limitPolicy: true,
    refusals: [
      {
        code: "account_unusable",
        details: {
          reason: "project_threshold_reached",
          percent: 83,
          limit_percent: 80,
          window: "five_hour",
          project_id: teamProject.id,
          account_id: planned.id,
          settings: "account_limit_policy",
        },
      },
    ],
  });
  await view.openMenu();
  await view.press(view.role.newSession);
  const refusal = page.getByRole("alert").filter({
    hasText: policy.refusedAt(83, 80),
  });
  await expect(refusal).toBeVisible();
  await shot(page, {
    path: info.outputPath("ade-1170-threshold-refusal-390.png"),
  });
  await refusal.getByRole("link", { name: policy.openSettings }).click();
  await expect(page).toHaveURL(/tab=settings#project-limit-policy$/);
  const block = page.getByRole("region", { name: policy.title });
  await expect(block).toBeFocused();
  await expect(block.getByLabel(policy.percent)).toHaveValue("80");
  expect(await view.relaunches()).toHaveLength(1);
});

for (const choice of ["launch order", "picked account"] as const) {
  test(`A single-agent start without a plan keeps the ${choice} shown in its form`, async ({
    page,
  }) => {
    const defaultAccount = { ...legacyIncluded, is_default: true };
    const nextAccount = {
      ...planned,
      is_default: false,
      overage: "none" as const,
    };
    const byDefault = choice === "launch order";
    const text = ru.terminal.single;
    await addLateAnswers(page);
    const view = await open(
      page,
      "ru",
      1024,
      {
        project: { ...teamProject, agent_mode: "single" },
        previews: byPlan,
        unplanned: true,
        resolves: true,
        control: true,
        roles: [],
        terminal: terminals[1]!,
        accounts: [defaultAccount, nextAccount],
        ...(byDefault
          ? { refusals: [accountChanged(defaultAccount, nextAccount)] }
          : {}),
      },
      "agents",
    );
    await page.goto(`/?project=${teamProject.id}`);
    await page.getByRole("button", { name: text.open, exact: true }).click();
    const form = page.locator(".single-agent-start");
    await form
      .getByRole("combobox", { name: text.client, exact: true })
      .click();
    await page.getByRole("option", { name: "Codex", exact: true }).click();
    const account = form.getByRole("combobox", {
      name: text.account,
      exact: true,
    });
    const start = form.locator('button[type="submit"]');
    const shownDefault = text.launchOrderAccount(defaultAccount.label);
    await expect(account).toHaveText(shownDefault);

    if (byDefault) {
      // The default has changed in the fixture before Start. Keep the lookup of
      // the new default in flight, so the form still shows the old one.
      await holdAnswers(page, "account.resolve");
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch({ ...nextAccount, is_default: true }, "client_default"),
      );
      await page.evaluate(() => window.dispatchEvent(new Event("focus")));
      await answerIsLate(page);
      await expect(account).toHaveText(shownDefault);
    } else {
      await account.click();
      await page
        .getByRole("option", { name: nextAccount.label, exact: true })
        .click();
      await expect(account).toHaveText(nextAccount.label);
    }

    expect(await view.changed()).toEqual([]);
    await start.click();
    await expect.poll(view.changed).toEqual(["agent.start"]);
    const [sent] = await view.changes();
    expect(sent?.args).toMatchObject({
      project_id: teamProject.id,
      role: { key: "agent" },
      client: "codex",
      ...(byDefault
        ? { expect_account_id: defaultAccount.id }
        : { account_id: nextAccount.id }),
    });
    expect(sent?.args).not.toHaveProperty(
      byDefault ? "account_id" : "expect_account_id",
    );
    if (byDefault) {
      await expect(page.getByRole("alert")).toContainText(
        view.words.changed(defaultAccount.label, nextAccount.label),
      );
      await releaseAnswers(page);
      await expect(account).toHaveText(
        text.launchOrderAccount(nextAccount.label),
      );
      expect(await view.changed()).toEqual(["agent.start"]);
    }
  });
}
