// S3-H5: the «Заменить агента» panel (handover.md 5.1, 5.2). It opens under
// the role tab's header, as the move form does, and asks the core what a
// target gets before the owner starts (`agent.handover_pack`, 4.2).
import { isTauri } from "@tauri-apps/api/core";
import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  untrack,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { SettingsSwitch } from "../components/SettingsSwitch";
import { RoleFieldRow } from "./RoleFieldRow";
import {
  accountLimitLeft,
  hasAccountLimitDetail,
  previewLimitLeft,
} from "../accounts/limit-left";
import { createMinuteClock } from "../team/stop";
import { LocalServerField } from "./LocalServerField";
import { createClientChoice } from "../clients/ClientChoice";
import { ClientMark } from "../clients/ClientMark";
import { HooksQuestion } from "../clients/HooksQuestion";
import {
  ModelPicker,
  createModelOptions,
  heldModelOptions,
} from "../clients/ModelPicker";
import type { Args } from "../ipc/wire";
import type {
  Common_AccountClient,
  Common_AdapterHandoverFile,
  Common_AdapterHandoverPackPreview,
  Common_AdapterHandoverTarget,
  Common_Terminal,
} from "../ipc/wire.generated";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { createPress, requireFreshEnter } from "../shell/press";
import { strings } from "../strings";
import { usePlanRead } from "../accounts/AccountPlanStatus";
import {
  accountCostHint,
  antigravityCloudWarning,
  accountName,
  changedAccount,
  clientAtLimit,
  createLaunchPreview,
  createUnnamedPress,
  isPaused,
  launchLine,
  limitDetails,
  previewAccountHint,
  overloadedLine,
  planItem,
  planModelName,
  refusedBeforePress,
  shownAccount,
  shownArgs,
  startsNobody,
  unnamedReason,
  usesAccountLaunchOrder,
  type LaunchPreview,
} from "./launch-account";
import {
  createEarlyChargeCheck,
  previewChargeAccounts,
} from "./launch-charge-check";
import {
  createLegacyResolution,
  describeResolution,
  type ShownResolution,
} from "./legacy-launch";
import { ClientStays } from "./RoleControl";
import {
  OWNER_NOTE_MAX,
  WAIT_MS,
  noteReason,
  packIsThin,
  packRows,
  resumeReasons,
} from "./handover";
import { createClientPrompts, type ClientPrompts } from "./client-prompts";
import { PackView } from "./HandoverPack";
import {
  clientReason,
  createReplaceTargets,
  mayStart,
  soleAccount,
} from "./replace-target";
import { ProfileRecovery, profileProblem } from "./ProfileRecovery";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import type { createReplaceDraft } from "./start-draft";
import "./handover.css";

const text = strings.handover;

type ReplaceDraft = ReturnType<typeof createReplaceDraft>;

/** What the panel asks the header to send, after its own question if any. */
export type HandoverSubmit = {
  args: Omit<Args<"agent.relaunch">, "role_id" | "expect_generation">;
  /** A new session with the pack, rather than the session continued. */
  pack: boolean;
  /** The chosen account cannot start: shown at once, and nothing is sent. */
  refusal?: unknown;
  resolution?: ShownResolution;
  accountLine?: string;
  accountCost?: string;
  /** «Остановить и применить сейчас» on a working agent: ask first. */
  interrupts: boolean;
};

type Preview = Common_AdapterHandoverPackPreview;
type Previewed =
  /** `last` is the estimate before this one, for the same client. */
  | { state: "loading"; last?: Preview }
  | { state: "ready"; preview: Preview }
  | { state: "failed" };

function isPreview(value: unknown): value is Preview {
  return (
    typeof value === "object" &&
    value !== null &&
    "estimate" in value &&
    value.estimate === true
  );
}

export function HandoverPanel(props: {
  /** Kept outside: the header around the form leaves the page without a connection. */
  draft: ReplaceDraft;
  terminal: Common_Terminal;
  controls: ProjectTerminalActions;
  /** The built-in demo; the agent's own sandbox is `worktreeSandbox`. */
  sandbox?: true;
  /** «Песочница рабочей копии», one of the panel's fields. */
  worktreeSandbox: JSX.Element;
  /** «Язык ответов» and «Права», for the client and the account chosen in the panel. */
  answerLanguage: (
    client: () => Common_AccountClient,
    clientPrompts: () => ClientPrompts | undefined,
  ) => JSX.Element;
  /** Why no operation of the role may start now, if one may not. */
  blocked: () => string | undefined;
  /** The header's own check of Resume, while the core's answer is missing. */
  resumeReason: () => string | undefined;
  currentAccount: () => string | undefined;
  /** The «Аккаунт» field's id, for «Сменить аккаунт» to focus it. */
  accountFieldId?: string;
  /** Why the last press started nothing: above the buttons, where it is always in view. */
  refusal?: JSX.Element;
  /** The refusal offers a start by the plan, which is the form's one bright button then. */
  planOffered?: boolean;
  onClose: () => void;
  onAccountChange: () => void;
  onSubmit: (request: HandoverSubmit) => void;
  ref?: (form: HTMLFormElement) => void;
}) {
  const ids = {
    title: createUniqueId(),
    client: createUniqueId(),
    clientStays: createUniqueId(),
    account: props.accountFieldId ?? createUniqueId(),
    profile: createUniqueId(),
    resumeWhy: createUniqueId(),
    noteWhy: createUniqueId(),
    owner: createUniqueId(),
    ownerCount: createUniqueId(),
    receives: createUniqueId(),
    submitWhy: createUniqueId(),
  };
  const agent = () => props.terminal.agent!;
  const current = () => agent().client;
  const [local, setLocal] = createSignal(false);
  const [destination, setDestination] =
    createSignal<Common_AdapterHandoverTarget["local"]>();
  const source = strings.terminal.single.local;
  const running = () => props.terminal.state === "running";
  // The header names the model of OpenCode's session, which can differ from the person's choice.
  const chosen = () =>
    current() === "open_code2"
      ? props.controls.savedModel(agent().role_id)
      : agent();
  const leavesLocal = () =>
    Boolean(props.controls.savedModel(agent().role_id).local);
  // A model of the person's own server is no model of an account.
  const chosenModel = () => (leavesLocal() ? "" : (chosen().model ?? ""));
  const fields = untrack(() =>
    props.draft.fields(() => ({
      client: current(),
      account: props.sandbox ? "" : (props.currentAccount() ?? ""),
      model: chosenModel(),
      effort: chosen().effort ?? "",
    })),
  );
  const [client, setClient] = fields.client;
  const sameClient = () => client() === current();
  /** The account chosen; empty leaves the choice to the role and the order. */
  const [listed, setListed] = fields.account;
  // ADE-485: in a project with a plan the core names the account until the
  // person picks one here, and only a pick is sent. Empty is «По плану».
  const { mode: planMode, atLimit } = usePlanRead({
    actions: () => (props.sandbox ? null : props.controls.accounts()),
    projectId: props.controls.projectId,
    // Refused for another account than the one shown: the plan is read again.
    asked: () => changedAccount(props.controls.operationError()),
  });
  const planned = () => planMode() === "managed";
  /** The client that the person picked for the agent, which the plan is asked for. */
  const pickedClient = () =>
    planned() && !sameClient() ? client() : undefined;
  /** ADE-620: another client than the agent's is the person's choice, and the agent stays on it. */
  const clientLine = () => clientAtLimit(atLimit(), pickedClient(), false);
  const [picked, setPicked] = fields.picked;
  const pickAccount = (id: string) => {
    if (id !== picked()) props.onAccountChange();
    setListed(id);
    setPicked(id);
  };
  const followsOwnAccount = () =>
    !props.sandbox &&
    planMode() === "none" &&
    sameClient() &&
    picked() === undefined;
  const account = (): string =>
    planned()
      ? picked() ||
        shownAccount(launch.preview(), picked() === "") ||
        (sameClient() ? (props.currentAccount() ?? "") : "")
      : (followsOwnAccount() ? props.currentAccount() : listed()) ||
        (sole()?.id ?? "");
  /**
   * The account the estimate is asked for. It says whether the session can go on, and the plan's
   * account follows from that, so for the same client it is the session's own one until a pick.
   */
  const estimated = () =>
    planned() && !picked() && sameClient()
      ? (props.currentAccount() ?? "")
      : account();
  const [model, setModel] = fields.model;
  const [effort, setEffort] = fields.effort;
  const [context, setContext] = fields.context;
  const [when, setWhen] = fields.when;
  const [note, setNote] = fields.note;
  const [confirm, setConfirm] = fields.confirm;
  const [ownerNote, setOwnerNote] = fields.ownerNote;
  const [showing, setShowing] = createSignal(false);
  let showButton: HTMLButtonElement | undefined;
  const press = createPress();

  const chooseClient = (next: Common_AccountClient) => {
    if (next === client()) return;
    props.onAccountChange();
    setClient(next);
    const back = next === current();
    setListed(back ? (props.currentAccount() ?? "") : "");
    setPicked(undefined);
    setModel(back ? chosenModel() : "");
    setEffort(back ? (chosen().effort ?? "") : "");
    setShowing(false);
  };

  // Which clients can take the role: installed, with an account that can start.
  const choice = createClientChoice(
    props.controls.accounts,
    () => !props.sandbox,
    true,
  );
  const targetOf = createReplaceTargets({
    connection: props.controls.client,
    actions: () => (props.sandbox ? null : props.controls.accounts()),
    projectId: props.controls.projectId,
    roleId: () => agent().role_id,
    clients: () => choice.open().filter((each) => each !== current()),
  });
  const accountsOf = (of: Common_AccountClient) =>
    props.sandbox
      ? []
      : (props.controls.accounts()?.list() ?? []).filter(
          (each) => each.client === of,
        );
  const clientOptions = (): DropdownOption<Common_AccountClient>[] => {
    if (props.sandbox)
      return [
        {
          value: current(),
          label: strings.core.sandbox.client,
          hint: text.now,
          icon: () => <ClientMark client={current()} />,
        },
      ];
    return choice.options(current()).map((option) => {
      if (option.value === current())
        return { ...option, hint: text.now, disabled: false };
      const reason =
        option.hint ??
        clientReason(
          targetOf(option.value),
          accountsOf(option.value),
          planned(),
        );
      return { ...option, hint: reason, disabled: Boolean(reason) };
    });
  };

  const accounts = () => accountsOf(client());
  // For another client, the account the role would get: its own, else the
  // launch order (accounts.md 3.1).
  const order = () =>
    sameClient() || planned() ? undefined : targetOf(client());
  const defaultAccount = () => {
    const given = order();
    return given && "account" in given ? given.account : null;
  };
  /** The launch order gives the picked client no account, so the press names one of these. */
  const toName = () => {
    const given = planMode() === "loading" ? undefined : order();
    return given &&
      "refused" in given &&
      (given.refused.kind === "none" || given.refused.kind === "unusable")
      ? given.others
      : undefined;
  };
  /** Without a plan that could not be read: that one can name another account. */
  const sole = () =>
    planMode() === "none" ? soleAccount(toName() ?? [], accounts()) : undefined;
  const limitNow = createMinuteClock(() => !props.sandbox);
  const accountOptions = (): DropdownOption<string>[] => {
    const now = limitNow();
    const rows: DropdownOption<string>[] = accounts().map((each) => {
      const limit = accountLimitLeft(each, model(), now);
      const unavailable = recovering(each.id);
      const currentAccount = sameClient() && each.id === props.currentAccount();
      return {
        value: each.id,
        label: each.label,
        ...(unavailable
          ? { hint: text.profile.attention }
          : limitDetails(currentAccount ? `${text.now} · ${limit}` : limit)),
        disabled: Boolean(unavailable),
      };
    });
    const previous = attemptedProfiles().get(account());
    if (previous && !rows.some((option) => option.value === account())) {
      rows.unshift({
        value: account(),
        label: previous.label,
        hint: text.profile.attention,
        disabled: true,
      });
    }
    if (planned())
      return [
        {
          value: "",
          label: planItem(launch.preview(), nameOf, pickedClient()),
          ...limitDetails(
            previewAccountHint(
              launch.preview(),
              accounts().filter(({ id }) => !recovering(id)),
              now,
            ),
          ),
        },
        ...rows,
      ];
    if (toName())
      return account()
        ? rows
        : [{ value: "", label: text.pickAccount, disabled: true }, ...rows];
    const keepsOwn =
      sameClient() &&
      rows.some((option) => option.value === props.currentAccount());
    const next = defaultAccount();
    return keepsOwn
      ? rows
      : [
          {
            value: "",
            label: text.defaultAccount(next?.label ?? null),
            ...limitDetails(
              next && !recovering(next.id)
                ? previewLimitLeft(next, model(), now)
                : undefined,
            ),
          },
          ...rows,
        ];
  };
  const nameOf = (id: string) => accountName(props.controls.accounts(), id);
  /** The list shows the plan's item until the person's own choice counts. */
  const unpicked = () => {
    const choice = launch.preview()?.choice;
    return choice?.applies ? choice.account_id : "";
  };
  const shownOption = () =>
    planned() ? (picked() ?? unpicked()) : shownAccountId();

  const [answered, setAnswered] = createSignal<Previewed>({
    state: "loading",
  });
  const previewed = press.hold(answered);
  // While the next estimate is on its way the fields keep the last one, so
  // the choices neither move nor flip; «Заменить» waits for the new one.
  const preview = () => {
    const shown = previewed();
    if (shown.state === "ready") return shown.preview;
    return shown.state === "loading" ? shown.last : undefined;
  };

  const [freshRegistrations, setFreshRegistrations] = createSignal(
    new Set<string>(),
  );
  const freshRegistration = () => freshRegistrations().has(estimated());

  // «Продолжить эту сессию»: what the core says, or the header's own check
  // while the core has not answered.
  const resumeAvailable = () => {
    // No client continues another one's session (handover.md 1.4). It also ends here: the plan's
    // account for another client is asked by this answer, and the lines below ask for that account.
    // The panel offers accounts alone, and a session on a person's server goes on only there.
    if (local() || leavesLocal() || !sameClient()) return false;
    if (freshRegistration()) return false;
    const answer = preview();
    if (answer) return answer.resume.available;
    return (
      (!estimated() || estimated() === props.currentAccount()) &&
      !props.resumeReason()
    );
  };
  const resumeWhy = () => {
    if (freshRegistration()) return text.profile.freshSession;
    const answer = preview();
    if (answer && answer.resume.reasons.length)
      return resumeReasons(answer.resume.reasons, current(), client());
    if (!sameClient())
      return resumeReasons(["other_client"], current(), client());
    if (leavesLocal()) return text.resumeReasons.plain_home;
    return props.resumeReason() ?? text.resumeReasons.unknown;
  };
  // Continuing is the default whenever it is available (handover.md 5.1).
  const chosenContext = (): "resume" | "new" =>
    context() === "new" || !resumeAvailable() ? "new" : "resume";
  const fresh = () => chosenContext() === "new";
  const [planAsked, setPlanAsked] = createSignal(0);
  // The account a press would start on, asked for the client, the model and
  // the context that the press sends.
  const launch = createLaunchPreview({
    actions: props.controls.accounts,
    args: () => {
      if (local() || !planned()) return undefined;
      const named = model().trim();
      return {
        project_id: props.controls.projectId(),
        role_id: agent().role_id,
        session: chosenContext(),
        ...(fresh() ? { client: client() } : {}),
        ...(named ? { model: named } : {}),
        ...(effort() ? { effort: effort() } : {}),
      };
    },
    version: () => [
      props.controls.accounts()?.list(),
      props.controls.accounts()?.projectRevision(props.controls.projectId()),
      props.terminal.generation,
      planAsked(),
    ],
  });
  const readOptions = createModelOptions(props.controls.accounts, () =>
    props.sandbox
      ? undefined
      : {
          client: client(),
          account_id: account() || undefined,
          project_id: props.controls.projectId(),
          role_id: agent().role_id,
        },
  );
  const modelOptions = heldModelOptions(readOptions, press.hold);
  const recoveryScope = createMemo(
    () => ({
      client: client(),
      account: account(),
      project: props.controls.projectId(),
      role: agent().role_id,
      terminal: props.terminal.id,
      generation: props.terminal.generation,
      connection: props.controls.client(),
      actions: props.controls.accounts(),
    }),
    {
      // A status update replaces the terminal snapshot, not the review target.
      equals: (a, b) =>
        a.client === b.client &&
        a.account === b.account &&
        a.project === b.project &&
        a.role === b.role &&
        a.terminal === b.terminal &&
        a.generation === b.generation &&
        a.connection === b.connection &&
        a.actions === b.actions,
    },
  );
  const catalog = () => modelOptions.options()?.catalog;
  // The negotiated profile reasons join the generated union with the core change.
  const catalogError = (): string | null | undefined => catalog()?.error;
  const recoveryAccount = () => {
    if (client() !== "codex" || catalogError() !== "profile_changed") return;
    const id = catalog()?.account_id;
    if (!id || (account() && id !== account())) return;
    return accounts().find((row) => row.id === id);
  };
  const [attemptedProfiles, setAttemptedProfiles] = createSignal(
    new Map<string, { label: string; status: "pending" | "registered" }>(),
  );
  const [attemptedScope, setAttemptedScope] =
    createSignal<ReturnType<typeof recoveryScope>>();
  const recovering = (id: string) => attemptedProfiles().get(id)?.status;
  const hasProfileAlternative = () => {
    const affected = catalog()?.account_id ?? account();
    return accounts().some(
      (row) => row.id !== affected && mayStart(row) && !recovering(row.id),
    );
  };
  const selectRegistration = (id: string) => {
    if (!accounts().some((row) => row.id === id)) return;
    pickAccount(id);
    onSettled(() => document.getElementById(ids.account)?.focus());
  };

  // The core's estimate for the target, asked when it changes, at most once
  // per 500 ms (handover.md 4.2).
  const target = createMemo(
    (): Common_AdapterHandoverTarget =>
      local()
        ? { session: "new", client: "open_code2", local: destination() }
        : {
            session: "new",
            client: client(),
            ...(estimated() ? { account_id: estimated() } : {}),
            ...(!props.sandbox && model() ? { model: model() } : {}),
            ...(!props.sandbox && effort() ? { effort: effort() } : {}),
          },
    { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) },
  );
  let last:
    | { client: Common_AdapterHandoverTarget["client"]; preview: Preview }
    | undefined;
  let lastAsked = 0;
  let asked = 0;
  // «Повторить запрос» after a refused estimate asks again for the same target.
  const [retries, setRetries] = createSignal(0);
  createEffect(
    () => ({
      target: target(),
      // A server not checked yet and none at all give the same target.
      local: local(),
      retry: retries(),
      client: props.controls.client(),
      // The note's chances change with the agent's state (handover.md 2.5).
      state: `${props.terminal.generation}:${props.terminal.state}:${agent().state}:${agent().idle_confirmed_at}`,
    }),
    ({ target, client: connected }) => {
      const turn = ++asked;
      if (local() && !target.local) {
        setAnswered({ state: "loading" });
        return;
      }
      if (!connected) {
        setAnswered({ state: "failed" });
        return;
      }
      setAnswered({
        state: "loading",
        last: last && last.client === target.client ? last.preview : undefined,
      });
      const wait = Math.max(0, lastAsked + 500 - Date.now());
      const timer = setTimeout(() => {
        lastAsked = Date.now();
        connected
          .request("agent.handover_pack", {
            role_id: agent().role_id,
            target,
          })
          .then((result) => {
            if (turn !== asked) return;
            if (isPreview(result)) {
              last = { client: target.client, preview: result };
              setAnswered({ state: "ready", preview: result });
            } else setAnswered({ state: "failed" });
          })
          .catch(() => {
            if (turn === asked) setAnswered({ state: "failed" });
          });
      }, wait);
      return () => clearTimeout(timer);
    },
  );
  // ADE-550: what «Как у клиента» means for the replacement that a press would make.
  const clientPrompts = press.hold(
    createClientPrompts({
      client: props.controls.client,
      args: () => {
        if (props.sandbox || planMode() === "loading" || launch.loading())
          return undefined;
        const start = {
          client: client(),
          project_id: props.controls.projectId(),
          ...(account() ? { account_id: account() } : {}),
        };
        // The core answers a Codex role for its old session, and a new one takes nothing from it.
        if (fresh() && client() === "codex" && account()) {
          const worktree = props.terminal.worktree_id;
          return {
            ...start,
            cwd: worktree
              ? { kind: "worktree", worktree_id: worktree }
              : { kind: "project" },
          };
        }
        return { ...start, role_id: agent().role_id };
      },
    }),
  );
  /**
   * The account field shows the plan's item and no account in it. The role's own choice is no such
   * item, and a paused project says so itself.
   */
  const namesNobody = (shown: LaunchPreview | undefined) =>
    !local() &&
    planned() &&
    (picked() === "" || (picked() === undefined && !shown?.choice)) &&
    !shown?.next &&
    !isPaused(shown);
  /** The plan has answered with no account that can start, and the core waits for none. */
  const noRoom = press.hold(() => {
    const shown = launch.preview();
    return planned() && !picked() && startsNobody(shown, picked() === "")
      ? unnamedReason(shown, pickedClient())
      : undefined;
  });
  const unnamed = createUnnamedPress(() => namesNobody(launch.preview()));
  const unnamedWhy = press.hold(() =>
    unnamed.waiting() && !launch.loading()
      ? unnamedReason(launch.preview(), pickedClient())
      : undefined,
  );
  /** A planned start or move can get its model from the plan. */
  const planGives = press.hold(() => {
    if (planMode() === "loading" || planMode() === "unknown") return {};
    const shown = launch.currentPreview();
    const next = shown?.next;
    const models = modelOptions.options()?.models;
    const usesOwn =
      !planned() ||
      picked() ||
      (picked() === undefined && shown?.choice?.applies);
    // A preview for a named model cannot describe what choosing Default would start.
    if (model().trim()) return usesOwn ? undefined : {};
    if (!usesOwn) {
      if (!next) return {};
      if (fresh() || next.account_id !== props.currentAccount())
        return { name: planModelName(next, models) };
    }
    // A null model clears the saved choice on resume as well as on a fresh start.
    return undefined;
  });
  /** The project's pause, or why the field shows no account that can start. */
  const choiceLine = press.hold(() => {
    const shown = launch.preview();
    const line = (preview: typeof shown) =>
      launchLine(preview, chosenContext(), props.currentAccount(), nameOf);
    const choice = shown?.choice;
    if (picked() === undefined)
      return isPaused(shown) || (choice && (!choice.applies || choice.reason))
        ? line(shown)
        : overloadedLine(shown);
    if (!shown || !isPaused(shown)) return overloadedLine(shown);
    // The core has not weighed an account picked here, so only the pause is said of it.
    return picked()
      ? strings.accounts.plan.paused
      : line({ ...shown, choice: null });
  });
  const accountMoves = () => {
    const selected = account();
    const current = props.currentAccount();
    return sameClient() && !!selected && !!current && selected !== current;
  };
  const shownAccountId = press.hold(account);
  const shownAccountMoves = press.hold(accountMoves);
  const modelChanged = () => sameClient() && model() !== chosenModel();
  const copyTarget = () =>
    !fresh() && shownAccountMoves() && client() === "claude_code"
      ? accounts().find((entry) => entry.id === shownAccountId())
      : undefined;
  const contextLines = (): string[] => {
    if (fresh()) return [];
    const lines: string[] = [];
    if (modelChanged()) {
      if (client() === "claude_code") lines.push(text.lines.cache);
      else if (client() === "qwen_code" || client() === "antigravity")
        lines.push(text.lines.unchecked(strings.accounts.clients[client()]));
    }
    if (shownAccountMoves()) {
      const target = copyTarget();
      if (target)
        lines.push(strings.terminal.role.moveClaudeCopy(target.label));
      lines.push(text.lines.move, text.lines.moveChecked);
    }
    return lines;
  };

  // «Когда»: the wait needs a client that reports a pause (Claude Code).
  const canWait = () => current() === "claude_code";
  const chosenWhen = (): "wait" | "now" =>
    canWait() ? (when() ?? "wait") : "now";

  // «Записка агента», only with a new session.
  const noteAvailable = () => {
    const answer = preview()?.note;
    if (!answer) return false;
    return running() && chosenWhen() === "wait"
      ? answer.possible_after_wait
      : answer.eligible_now;
  };
  const noteWhy = () => {
    const answer = preview()?.note;
    // A refused estimate says so and points to «Повторить запрос».
    if (!answer)
      return previewed().state === "failed"
        ? text.noteFailed
        : text.noteWaiting;
    return noteReason(
      running() && chosenWhen() === "wait"
        ? answer.reason
        : (answer.reason_now ?? answer.reason),
      current(),
    );
  };
  const noteOn = () => noteAvailable() && (note() ?? true);
  const noteRequested = () =>
    noteOn() ||
    (note() !== false && preview()?.note.reason === "no_note_transport");
  const confirmDefault = () => preview()?.confirm_default ?? !sameClient();
  const confirmOn = () =>
    local() || leavesLocal() || (confirm() ?? confirmDefault());
  props.draft.keep(
    () => ({
      generation: props.terminal.generation,
      session: agent().session.id,
    }),
    (values) => {
      const role = agent().role_id;
      const saved = props.controls.savedProfile(role);
      return {
        ...values,
        // The list of accounts shows one of the two.
        ...(planned()
          ? { account: "", picked: values.picked ?? unpicked() }
          : { picked: undefined }),
        context: values.context ?? "resume",
        when: values.when ?? "wait",
        note: values.note ?? true,
        confirm: values.confirm ?? confirmDefault(),
        sandbox: values.sandbox ?? props.controls.savedSandbox(role),
        // `null` is a choice too: the client's own language.
        language:
          values.language === undefined ? saved.language : values.language,
        permission: values.permission ?? saved.permission,
      };
    },
  );

  const rows = () =>
    packRows(
      preview()?.parts ?? [],
      {
        requested: noteOn(),
        // Turned off by the owner: the row says so, not the core's reason.
        reason: noteOn()
          ? undefined
          : noteAvailable()
            ? text.noteReasons.not_requested
            : noteWhy(),
      },
      current(),
    );
  const thin = () => fresh() && packIsThin(preview()?.parts ?? [], noteOn());

  // Reviews B1: every choice the panel sends (continue or not, the note, the
  // check) follows the core's estimate for this target, so «Заменить» waits
  // for one that arrived. A refused estimate gives none: the owner asks again.
  const submitWhy = () => {
    const blocked = props.blocked();
    if (blocked) return blocked;
    if (local()) {
      if (!destination()) return source.selection;
      if (previewed().state === "loading") return text.estimating;
      if (previewed().state === "failed") return text.estimateFailed;
      return undefined;
    }
    if (toName() && !account()) return text.profile.chooseAccount;
    const resolved = account() || catalog()?.account_id;
    if (resolved ? recovering(resolved) : attemptedScope() === recoveryScope())
      return text.profile.chooseAccount;
    const problem = profileProblem(catalogError());
    if (problem?.binding) return problem.title;
    const state = previewed().state;
    if (state === "loading") return text.estimating;
    if (state === "failed") return text.estimateFailed;
    // The account is named before the press.
    if (planMode() === "loading" || (!picked() && launch.loading()))
      return text.estimating;
    return noRoom();
  };
  const submitLine = () => submitWhy() ?? unnamedWhy();
  // The press sends the account the form showed; the core refuses a changed one.
  const shownLaunch = press.hold(launch.preview);
  /** The account in the field while the plan could not be read: nobody chose it, so it is no choice. */
  const shownUnread = press.hold(() =>
    planMode() === "unknown" ? listed() || defaultAccount()?.id : undefined,
  );
  const legacy = createLegacyResolution({
    actions: props.controls.accounts,
    request: () =>
      !local() && !props.sandbox && planMode() === "none"
        ? {
            project_id: props.controls.projectId(),
            role_id: agent().role_id,
            client: client(),
            account_id:
              (fresh() ? account() : accountMoves() && account()) || undefined,
          }
        : undefined,
    session: () => (fresh() ? "new" : "resume"),
    current: props.currentAccount,
    refusal: () =>
      props.controls.handoverError(agent().role_id) ??
      props.controls.roleRefusal("agent.relaunch", agent().role_id),
    retry: props.controls.launchResolutionRetry,
    version: () =>
      props.controls.accounts()?.projectRevision(props.controls.projectId()),
    order: () =>
      !sameClient() && !account()
        ? { resolution: targetOf.resolution(client()) }
        : undefined,
  });
  const shownLegacy = press.hold(legacy.shown);
  const modelAccount = () => {
    const selected = account();
    if (selected || !fresh()) return selected;
    const resolved = shownLegacy()?.resolution.binding.account_id;
    return catalog()?.account_id === resolved ? resolved : undefined;
  };
  const readLegacyWords = (shown: ReturnType<typeof legacy.shown>) =>
    describeResolution(
      shown?.resolution,
      fresh() ? "new" : "resume",
      model().trim(),
    );
  const legacyWords = () => readLegacyWords(shownLegacy());
  const planAccount = (): Pick<
    HandoverSubmit["args"],
    "account_id" | "expect_account_id" | "by_plan"
  > => {
    const shown = shownLaunch();
    const next = shown?.next?.account_id;
    const unread = shownUnread();
    // Replace confirms the saved account named in the copy warning.
    if (
      picked() === undefined &&
      shown?.choice?.applies &&
      copyTarget()?.id === shown.choice.account_id
    )
      return { account_id: shown.choice.account_id };
    return picked()
      ? { account_id: picked() }
      : picked() === "" && planned()
        ? { by_plan: true, ...(next ? { expect_account_id: next } : {}) }
        : unread
          ? { expect_account_id: unread }
          : shownArgs(shown);
  };
  const readFallbackCost = (
    shown: ReturnType<typeof legacy.shown>,
    legacyCost: string | undefined,
  ) => {
    if (local() || legacyCost) return;
    const plan = planAccount();
    const id =
      planMode() === "none"
        ? ((fresh() || shownAccountMoves()) && shownAccountId()) ||
          shown?.resolution.binding.account_id ||
          (sameClient() ? props.currentAccount() : defaultAccount()?.id)
        : (plan.account_id ?? plan.expect_account_id);
    const row = props.controls
      .accounts()
      ?.list()
      .find(
        (entry) => entry.id === (followsOwnAccount() ? shownAccountId() : id),
      );
    return followsOwnAccount()
      ? accountCostHint(row)
      : antigravityCloudWarning(row);
  };
  const fallbackCost = press.hold(() =>
    readFallbackCost(shownLegacy(), legacyWords()?.cost),
  );
  const accountHintId = createUniqueId();
  const fallbackCostId = createUniqueId();
  const send = () => {
    if (submitWhy()) return;
    if (
      !local() &&
      (account() !== shownAccountId() || accountMoves() !== shownAccountMoves())
    )
      return;
    const interrupts = running() && chosenWhen() === "now";
    if (!local() && !interrupts) {
      const live = legacy.shown();
      const cost = readLegacyWords(live)?.cost;
      if (
        cost !== legacyWords()?.cost ||
        readFallbackCost(live, cost) !== fallbackCost()
      )
        return;
    }
    // A pause that came during the press is drawn after it.
    if (!local() && isPaused(launch.preview()) && !isPaused(shownLaunch()))
      return;
    // The core did not say whom the plan gives. It may by now, with a client nobody saw: this press
    // only asks.
    if (namesNobody(shownLaunch())) {
      setPlanAsked((times) => times + 1);
      unnamed.made();
      return;
    }
    const wait = running()
      ? { wait_ms: chosenWhen() === "wait" ? WAIT_MS : 0 }
      : {};
    const choice = props.sandbox
      ? {}
      : {
          model: model().trim() || null,
          effort: effort() || null,
        };
    const owner = ownerNote().trim();
    const resolution = shownLegacy();
    const expectation = resolution
      ? { expect_account_id: resolution.resolution.binding.account_id }
      : {};
    const args: HandoverSubmit["args"] = local()
      ? {
          session: "new",
          client: "open_code2",
          local: destination(),
          ...wait,
          handover: {
            note: noteRequested() ? "request" : "skip",
            ...(owner ? { owner_note: owner } : {}),
            confirm: true,
          },
        }
      : fresh()
        ? {
            session: "new",
            ...(sameClient() && !planned() ? {} : { client: client() }),
            ...(planMode() !== "none"
              ? planAccount()
              : shownAccountId()
                ? { account_id: shownAccountId() }
                : {}),
            ...choice,
            ...wait,
            ...expectation,
            handover: {
              note: noteRequested() ? "request" : "skip",
              ...(owner ? { owner_note: owner } : {}),
              confirm: confirmOn(),
            },
          }
        : {
            session: "resume",
            ...(planMode() !== "none"
              ? planAccount()
              : shownAccountMoves()
                ? { account_id: shownAccountId() }
                : {}),
            ...choice,
            ...wait,
            ...expectation,
          };
    const accountId = args.account_id ?? args.expect_account_id;
    const accountCost = local()
      ? undefined
      : (legacyWords()?.cost ??
        accountCostHint(accounts().find((entry) => entry.id === accountId)));
    props.onSubmit({
      args,
      pack: fresh(),
      interrupts,
      resolution,
      accountLine: legacyWords()?.line,
      accountCost,
      refusal:
        !local() && picked() === undefined
          ? refusedBeforePress(launch.preview(), agent().role_id)
          : undefined,
    });
  };

  createEarlyChargeCheck(props.controls.accounts, () => {
    if (local() || props.sandbox) return;
    const id = picked() || (!planned() && account());
    if (id) return [id];
    const preview = launch.preview();
    return preview ? previewChargeAccounts(preview) : [];
  });

  // The estimate's own text, read only when the owner opens it.
  const [pack, setPack] = createSignal<{
    state: "loading" | "ready" | "failed";
    files?: readonly Common_AdapterHandoverFile[];
  }>({ state: "loading" });
  createEffect(
    () =>
      showing()
        ? { target: target(), connected: props.controls.client() }
        : null,
    (asking) => {
      if (!asking) return;
      const { connected } = asking;
      if (!connected) {
        setPack({ state: "failed" });
        return;
      }
      let live = true;
      setPack({ state: "loading" });
      connected
        .request("agent.handover_pack", {
          role_id: agent().role_id,
          target: asking.target,
          text: true,
        })
        .then((result) => {
          if (!live) return;
          setPack(
            isPreview(result) && result.files
              ? { state: "ready", files: result.files }
              : { state: "failed" },
          );
        })
        .catch(() => {
          if (live) setPack({ state: "failed" });
        });
      return () => {
        live = false;
      };
    },
  );
  const hidePack = () => {
    setShowing(false);
    showButton?.focus();
  };

  // The clock for the accounts' limit lines. A reset can pass without an event, so a plan that had
  // no room is asked again too.
  const [, setTick] = createSignal(0);
  const timer = setInterval(() => {
    setTick((count) => count + 1);
    if (noRoom()) setPlanAsked((times) => times + 1);
  }, 60_000);
  onCleanup(() => clearInterval(timer));

  return (
    <form
      class="core-form role-tab-settings handover-panel"
      aria-labelledby={ids.title}
      ref={(element) => {
        props.ref?.(element);
        requireFreshEnter(element);
      }}
      onPointerDown={press.begin}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented) return;
        event.preventDefault();
        if (showing()) hidePack();
        else props.onClose();
      }}
      onSubmit={(event) => {
        event.preventDefault();
        send();
      }}
    >
      <div class="single-agent-start-head">
        <h5>
          <button
            type="button"
            id={ids.title}
            class="role-options-title"
            aria-expanded="true"
            onClick={props.onClose}
          >
            {text.title}
          </button>
        </h5>
        <button
          type="button"
          class="icon-button quiet"
          aria-label={strings.terminal.role.closeOptions}
          onClick={props.onClose}
        >
          <span aria-hidden="true">×</span>
        </button>
      </div>
      <div class="handover-columns" data-place-scroll="">
        <div class="handover-fields role-fields">
          <Show
            when={!props.sandbox && (choice.local() || choice.localPending())}
          >
            <SettingsSwitch
              class={
                choice.local()
                  ? "role-model-server"
                  : "role-model-server local-pending"
              }
              label={source.source}
              checked={local()}
              disabled={props.controls.busy()}
              onChange={(enabled) => {
                props.onAccountChange();
                setLocal(enabled);
                setDestination(undefined);
              }}
            />
            <Show when={local() && choice.local()}>
              {(support) => (
                <LocalServerField
                  support={support()}
                  client={props.controls.client}
                  busy={props.controls.busy()}
                  change={setDestination}
                />
              )}
            </Show>
          </Show>
          <Show when={!local()}>
            <RoleFieldRow>
              <div class="single-agent-field">
                <label for={ids.client}>{text.client}</label>
                <div class="client-select">
                  <Dropdown
                    anchored
                    id={ids.client}
                    label={text.client}
                    describedBy={clientLine() ? ids.clientStays : undefined}
                    value={client()}
                    options={clientOptions()}
                    onChange={chooseClient}
                  />
                </div>
              </div>
              <ClientStays id={ids.clientStays} line={clientLine()} />
              <Show when={!props.sandbox && props.controls.accounts()}>
                <div class="single-agent-field">
                  <label for={ids.account}>{text.account}</label>
                  <Dropdown
                    anchored
                    id={ids.account}
                    class="handover-account"
                    fullValueTitle
                    showSelectedDescription
                    describeSelectedOption={(id) =>
                      !id ||
                      hasAccountLimitDetail(
                        accounts().find((row) => row.id === id),
                        model(),
                        limitNow(),
                      )
                    }
                    describedBy={
                      choiceLine() ? `${ids.account}-hint` : undefined
                    }
                    label={text.account}
                    value={shownOption()}
                    options={accountOptions()}
                    onChange={pickAccount}
                  />
                  <Show when={choiceLine()}>
                    {(line) => (
                      <small id={`${ids.account}-hint`} class="handover-why">
                        {line()}
                      </small>
                    )}
                  </Show>
                </div>
              </Show>
            </RoleFieldRow>
            <Show when={!props.sandbox}>
              <RoleFieldRow class="handover-model">
                <ModelPicker
                  roleLayout
                  launchOrder={usesAccountLaunchOrder(accounts(), {
                    mode: planMode(),
                    account: modelAccount(),
                    requiresChoice: Boolean(toName()),
                  })}
                  live={modelOptions}
                  model={model()}
                  effort={effort()}
                  plan={planGives()}
                  anchored
                  describedBy={
                    profileProblem(catalogError()) ? ids.profile : undefined
                  }
                  onModel={(value) => {
                    setModel(value);
                    setEffort("");
                  }}
                  onEffort={setEffort}
                />
              </RoleFieldRow>
              <Show when={recoveryScope()} keyed>
                {(scope) => {
                  const principal = scope.connection?.welcome.principal;
                  const desktopOwner = isTauri() && principal?.kind === "owner";
                  const supported = scope.connection?.welcome.features.some(
                    (feature: string) => feature === "account_profile_recovery",
                  );
                  return (
                    <ProfileRecovery
                      headingId={ids.profile}
                      code={catalogError()}
                      resolvedId={catalog()?.account_id}
                      client={scope.client}
                      hasAlternative={hasProfileAlternative}
                      target={recoveryAccount()?.id}
                      targetLabel={recoveryAccount()?.label}
                      desktopOwner={desktopOwner}
                      actions={
                        scope.client === "codex" && desktopOwner && supported
                          ? (scope.actions?.profileRecovery?.() ?? null)
                          : null
                      }
                      connected={() =>
                        props.controls.client() === scope.connection
                      }
                      accountField={() => document.getElementById(ids.account)}
                      attempted={recovering}
                      markAttempt={(id, attempted) => {
                        if (attempted) setAttemptedScope(scope);
                        else if (attemptedScope() === scope)
                          setAttemptedScope(undefined);
                        const label =
                          recoveryAccount()?.label ?? text.profile.attention;
                        setAttemptedProfiles((previous) => {
                          const next = new Map(previous);
                          if (attempted)
                            next.set(id, { label, status: "pending" });
                          else next.delete(id);
                          return next;
                        });
                      }}
                      registered={(receipt) => {
                        setFreshRegistrations(
                          (ids) => new Set([...ids, receipt.new_account_id]),
                        );
                        setAttemptedProfiles((previous) => {
                          const entry = previous.get(receipt.account_id);
                          return entry
                            ? new Map(previous).set(receipt.account_id, {
                                ...entry,
                                status: "registered",
                              })
                            : previous;
                        });
                      }}
                      selectable={(id) =>
                        accounts().some((row) => row.id === id)
                      }
                      select={selectRegistration}
                    />
                  );
                }}
              </Show>
              <HooksQuestion live={modelOptions} />
              <RoleFieldRow class="role-profile-row">
                {props.worktreeSandbox}
                {props.answerLanguage(client, clientPrompts)}
              </RoleFieldRow>
            </Show>
          </Show>
          <fieldset class="handover-choice">
            <legend>{text.context}</legend>
            <label>
              <input
                type="radio"
                name={`${ids.title}-context`}
                value="resume"
                checked={!fresh()}
                disabled={!resumeAvailable()}
                aria-describedby={resumeAvailable() ? undefined : ids.resumeWhy}
                onChange={() => setContext("resume")}
              />
              <span>{text.resume}</span>
            </label>
            <Show when={!resumeAvailable()}>
              <small id={ids.resumeWhy} class="handover-why">
                {resumeWhy()}
              </small>
            </Show>
            <label>
              <input
                type="radio"
                name={`${ids.title}-context`}
                value="new"
                checked={fresh()}
                // Not `change`: pressed while already checked, for want of an
                // answer, it is the owner's choice all the same.
                onClick={() => setContext("new")}
              />
              <span>{text.fresh}</span>
            </label>
            <For each={contextLines()}>
              {(line) => <p class="handover-line">{line}</p>}
            </For>
            <Show when={thin()}>
              <p class="handover-line" data-tone="warn">
                {text.lines.thin}
              </p>
            </Show>
          </fieldset>
          <Show when={running()}>
            <fieldset class="handover-choice">
              <legend>{text.when}</legend>
              <Show when={canWait()}>
                <label>
                  <input
                    type="radio"
                    name={`${ids.title}-when`}
                    value="wait"
                    checked={chosenWhen() === "wait"}
                    onChange={() => setWhen("wait")}
                  />
                  <span>
                    {text.wait}
                    <span class="muted"> · {text.waitLimit}</span>
                  </span>
                </label>
              </Show>
              <label>
                <input
                  type="radio"
                  name={`${ids.title}-when`}
                  value="now"
                  checked={chosenWhen() === "now"}
                  onChange={() => setWhen("now")}
                />
                <span>{text.stopNow}</span>
              </label>
              <Show when={chosenWhen() === "now"}>
                <p class="handover-line" data-tone="warn">
                  {text.lines.interrupts}
                </p>
              </Show>
            </fieldset>
          </Show>
          <Show when={fresh()}>
            <fieldset class="handover-choice">
              <legend>{text.note}</legend>
              <label>
                <input
                  type="checkbox"
                  checked={noteOn()}
                  disabled={!noteAvailable()}
                  aria-describedby={ids.noteWhy}
                  onChange={(event) => setNote(event.currentTarget.checked)}
                />
                <span>{text.askNote}</span>
              </label>
              <small id={ids.noteWhy} class="handover-why">
                {noteAvailable()
                  ? noteOn()
                    ? text.lines.noteCost
                    : text.lines.noteOff
                  : noteWhy()}
              </small>
            </fieldset>
            <label class="handover-check">
              <input
                type="checkbox"
                checked={confirmOn()}
                onChange={(event) => setConfirm(event.currentTarget.checked)}
              />
              <span>{text.confirmFirst}</span>
            </label>
            <div class="single-agent-field handover-owner">
              <label for={ids.owner}>{text.ownerNote}</label>
              <textarea
                id={ids.owner}
                rows={3}
                maxlength={OWNER_NOTE_MAX}
                aria-describedby={ids.ownerCount}
                value={ownerNote()}
                onInput={(event) => setOwnerNote(event.currentTarget.value)}
              />
              <small id={ids.ownerCount} class="handover-why">
                {text.ownerCount(ownerNote().length, OWNER_NOTE_MAX)}
              </small>
            </div>
          </Show>
        </div>
        <section class="handover-receives" aria-labelledby={ids.receives}>
          <h6 id={ids.receives}>{text.receives}</h6>
          <Show
            when={fresh()}
            fallback={<p class="handover-stays">{text.stays}</p>}
          >
            <p class="handover-why">{text.estimate}</p>
            <Switch>
              <Match when={previewed().state === "loading"}>
                <p class="handover-why" role="status">
                  {text.loading}
                </p>
              </Match>
              <Match when={previewed().state === "failed"}>
                <p class="handover-line" data-tone="warn">
                  {text.previewFailed}
                </p>
              </Match>
              <Match when={previewed().state === "ready"}>
                <dl class="handover-rows">
                  <For each={rows()}>
                    {(row) => (
                      <div data-part={row.key}>
                        <dt>{row.label}</dt>
                        <dd>
                          {row.value}
                          <Show when={row.items?.length}>
                            <ul>
                              <For each={row.items}>
                                {(item) => <li translate="no">{item}</li>}
                              </For>
                            </ul>
                          </Show>
                        </dd>
                      </div>
                    )}
                  </For>
                </dl>
              </Match>
            </Switch>
            <button
              type="button"
              class="quiet handover-show"
              aria-expanded={showing() ? "true" : "false"}
              ref={(element) => (showButton = element)}
              disabled={previewed().state === "failed"}
              onClick={() => (showing() ? hidePack() : setShowing(true))}
            >
              {text.show}
            </button>
            <Show when={showing()}>
              <PackView
                title={text.packTitle}
                state={pack().state}
                files={pack().files}
                lines={[text.estimate]}
                onBack={hidePack}
              />
            </Show>
          </Show>
        </section>
      </div>
      {props.refusal}
      <Show when={legacyWords()}>
        {(words) => (
          <div class="legacy-account-hint" id={accountHintId}>
            <p class="muted">{words().line}</p>
            <Show when={words().cost}>
              {(cost) => <p class="role-launch-cost">{cost()}</p>}
            </Show>
          </div>
        )}
      </Show>
      <Show when={fallbackCost()}>
        {(line) => (
          <p id={fallbackCostId} class="role-launch-cost">
            {line()}
          </p>
        )}
      </Show>
      <div class="core-form-actions handover-actions">
        <button
          type="submit"
          class={props.planOffered ? "quiet" : "primary"}
          disabled={Boolean(submitWhy())}
          aria-describedby={
            [
              !submitWhy() && legacyWords() ? accountHintId : undefined,
              fallbackCost() ? fallbackCostId : undefined,
              submitLine() ? ids.submitWhy : undefined,
            ]
              .filter(Boolean)
              .join(" ") || undefined
          }
        >
          {text.submit}
        </button>
        <button type="button" class="quiet" onClick={props.onClose}>
          {strings.terminal.role.cancel}
        </button>
        <Show when={previewed().state === "failed"}>
          <button
            type="button"
            class="quiet"
            onClick={() => setRetries((count) => count + 1)}
          >
            {text.retryEstimate}
          </button>
        </Show>
        {/* It keeps its room: a sheet on the window's bottom edge would move
            every field as the line comes and goes. */}
        <small
          id={ids.submitWhy}
          class="handover-why"
          role={
            submitLine() && submitLine() === (noRoom() ?? unnamedWhy())
              ? "status"
              : undefined
          }
          style={{ visibility: submitLine() ? "visible" : "hidden" }}
        >
          {submitLine() ?? text.estimating}
        </small>
      </div>
    </form>
  );
}
