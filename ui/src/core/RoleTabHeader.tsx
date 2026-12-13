import {
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { nextGateReset, roleGateLine, type RoleGate } from "../accounts/gates";
import {
  ModelPicker,
  createModelOptions,
  effortLabel,
} from "../clients/ModelPicker";
import { ClientMark, ClientName } from "../clients/ClientMark";
import { modelIdAttributes, modelName } from "../clients/model-name";
import type { Common_Account, Common_Terminal } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import {
  ChatIcon,
  ChevronRight,
  MoreIcon,
  PlayIcon,
  UsersIcon,
} from "../shell/icons";
import { placeUnder } from "../shell/MoreMenu";
import {
  LaunchNotice,
  RoleControlLine,
  RoleSetForm,
  unverifiedLaunch,
  useRoleControl,
} from "./RoleControl";
import { strings } from "../strings";
import { RestoreTabNote, restoreResetTime } from "./RestoreSummary";
import { keepsFollowing, moveStepText } from "./moves";
import type { ProjectTerminalActions } from "./ProjectTerminals";

const text = strings.terminal.role;

/** The role and generation an action is meant for (adapters.md 8). */
type RoleTarget = { role_id: string; expect_generation: number };

/**
 * What the role tab shows (adapters.md 6.1): a lost tab, a confirmed idle
 * session as «Простаивает», otherwise the agent's display state.
 */
export function roleStateLabel(terminal: Common_Terminal): string {
  const agent = terminal.agent;
  if (terminal.state === "lost") return text.lost;
  if (!agent) return text.state.unknown;
  if (agent.state === "waiting_input" && agent.idle_confirmed_at)
    return text.idle;
  return text.state[agent.state];
}

/** The generation's recorded tokens, 0 before its first record. */
function usageTotal(terminal: Common_Terminal): number {
  const usage = terminal.agent?.usage;
  return usage
    ? usage.input_tokens +
        usage.output_tokens +
        usage.cache_read_tokens +
        usage.cache_write_tokens
    : 0;
}

const clients = {
  claude_code: "Claude Code",
  codex: "Codex",
  qwen_code: "Qwen Code",
  antigravity: "Antigravity CLI",
};

export function RoleTabHeader(props: {
  terminal: Common_Terminal;
  controls: ProjectTerminalActions;
  sandbox?: true;
  /** Single-agent mode: a second role is refused, and says why (adapters.md 9). */
  single?: true;
  /** Single-agent mode: «Диалог» brings the agent's terminal into view. */
  onDialog?: () => void;
  /** control.md 6.4: «Открыть вкладку» brings the tab's own screen into view. */
  onScreen?: () => void;
}) {
  const heading = createUniqueId();
  // control.md section 10: the set, the starter, a keep and the launch.
  const control = useRoleControl(() => props.terminal.agent?.role_id);
  const launch = () => unverifiedLaunch(control(), props.terminal.generation);
  const [setForm, setSetForm] = createSignal(false);
  const [panel, setPanel] = createSignal<
    "restart" | "switch-account" | "move"
  >();
  const switchingAccount = () => panel() === "switch-account";
  const settings = () => panel() === "restart" || switchingAccount();
  const moving = () => panel() === "move";
  const [model, setModel] = createSignal("");
  const [effort, setEffort] = createSignal("");
  let optionsForm: HTMLFormElement | undefined;
  const restored = () =>
    props.controls
      .restoredRoles()
      .find(
        (entry) =>
          entry.terminal_id === props.terminal.id &&
          ((entry.state === "interrupted" &&
            entry.generation === props.terminal.generation) ||
            ((entry.state === "continued" ||
              entry.state === "interrupted" ||
              entry.state === "started_new") &&
              entry.generation + 1 === props.terminal.generation)),
      );
  const restoreLimit = () => props.terminal.restore_limit;
  /** The account «Перезапустить» asks for; empty keeps the role's own. */
  const [restartTo, setRestartTo] = createSignal("");
  const restartToId = createUniqueId();
  const switchAccountReasonId = createUniqueId();
  const [removing, setRemoving] = createSignal(false);
  /** The account the move dialog names; empty names its first target. */
  const [moveTo, setMoveTo] = createSignal("");
  const moveToId = createUniqueId();
  // ADE-58 N2: an action that stops a working agent asks first. The question
  // stays bound to the role and generation it was asked about: if another
  // connection restarted the agent meanwhile, «Да» sends nothing (B1).
  const [pending, setPending] = createSignal<{
    label: string;
    target: RoleTarget;
    run: (target: RoleTarget) => void;
  }>();
  const [restarted, setRestarted] = createSignal(false);
  let confirmButton: HTMLButtonElement | undefined;
  const guarded = (label: string, run: (target: RoleTarget) => void) => () => {
    setRestarted(false);
    const shown = target();
    if (props.terminal.state !== "running") {
      run(shown);
      return;
    }
    setPending({ label, target: shown, run });
    onSettled(() => confirmButton?.focus());
  };
  const confirm = (action: NonNullable<ReturnType<typeof pending>>) => {
    setPending(undefined);
    const now = target();
    if (
      now.role_id !== action.target.role_id ||
      now.expect_generation !== action.target.expect_generation
    ) {
      setRestarted(true);
      return;
    }
    action.run(action.target);
  };
  const agent = () => props.terminal.agent!;
  const accounts = createMemo(async () => {
    const client = props.controls.client();
    if (props.sandbox || !client?.welcome.features.includes("accounts"))
      return [];
    const result = await client
      .request("account.list", { client: agent().client })
      .catch(() => null);
    return result?.accounts ?? [];
  });
  const currentAccount = () => props.terminal.accounts?.[0]?.account_id;
  // A move goes to another account of the client whose plan has no overage:
  // the core refuses any other (accounts.md 5.3). A Qwen Code home the owner
  // already had keeps its sessions in its own folder, so it is neither a source
  // nor a target (accounts.md 5.1, `plain_home`). One that is signed out or whose
  // sign-in expired is refused at admission (5.3 check 1), so it is not offered.
  const plainHome = (account: Common_Account) =>
    agent().client === "qwen_code" && account.home.origin !== "created";
  const moveTargets = () => {
    const current = accounts().find(
      (account) => account.id === currentAccount(),
    );
    if (current && plainHome(current)) return [];
    return accounts().filter(
      (account) =>
        account.id !== currentAccount() &&
        account.kind === "subscription" &&
        account.overage === "none" &&
        account.sign_in.state !== "signed_out" &&
        account.sign_in.state !== "expired" &&
        !plainHome(account),
    );
  };
  // ADE-96: the choice stays among the targets offered now; until one is
  // chosen, and when the chosen one leaves the list, the first is named, as
  // the native select it replaced named its first option.
  const moveChoice = () => {
    const targets = moveTargets();
    return targets.some((account) => account.id === moveTo())
      ? moveTo()
      : (targets[0]?.id ?? "");
  };
  const modelOptions = createModelOptions(props.controls.accounts, () =>
    settings()
      ? {
          client: agent().client,
          account_id: restartTo() || undefined,
          project_id: props.terminal.project_id ?? undefined,
          role_id: agent().role_id,
        }
      : undefined,
  );
  const restartAccount = createMemo(async () => {
    const client = props.controls.client();
    if (
      !settings() ||
      props.sandbox ||
      !client?.welcome.features.includes("accounts")
    )
      return null;
    const result = await client
      .request("account.resolve", {
        client: agent().client,
        role_id: agent().role_id,
        ...(props.terminal.project_id
          ? { project_id: props.terminal.project_id }
          : {}),
      })
      .catch(() => null);
    return result?.account ?? null;
  });
  const relaunchAccount = () =>
    restartTo() || (switchingAccount() ? restartAccount()?.id : undefined);
  // The account as the core last published it, with its ceiling's state.
  const liveAccount = () =>
    props.controls
      .accounts()
      ?.list()
      .find((account) => account.id === currentAccount());
  const restoreLimitFreshMs = createMemo(async () => {
    if (restoreLimit()?.resets_at !== null) return null;
    const client = props.controls.client();
    if (!client?.welcome.features.includes("usage")) return null;
    const limits = await client.request("usage.limits", {}).catch(() => null);
    return limits?.fresh_ms ?? null;
  });
  const restoreResumeAt = () => {
    const limit = restoreLimit();
    if (limit?.resets_at) return Date.parse(limit.resets_at);
    if (!limit) return undefined;
    const reading = (
      liveAccount() ??
      accounts().find((account) => account.id === currentAccount())
    )?.limits;
    const freshMs = restoreLimitFreshMs();
    if (reading?.verdict === "full" && freshMs !== null) {
      // The core accepts a reading through its last millisecond of freshness.
      return Date.parse(reading.read_at) + freshMs + 1;
    }
  };
  // Moves on when a reason the header shows reaches its reset time.
  const [clock, setClock] = createSignal(Date.now());
  // The project's share of the role's account, read again when the account's
  // reading or the project's settings change, and at a shown reset time
  // (accounts.md 4.4).
  const projectShare = createMemo(async () => {
    const actions = props.controls.accounts();
    const project = props.terminal.project_id;
    const id = currentAccount();
    if (props.sandbox || !actions || !project || !id) return null;
    liveAccount();
    clock();
    actions.projectRevision(project);
    const result = await actions.getProject(project).catch(() => null);
    const gate = result?.shares?.find((share) => share.account_id === id);
    return gate ? { limit: result?.settings.limit_share_percent, gate } : null;
  });
  const gates = (): RoleGate[] => {
    const account = liveAccount();
    const share = projectShare();
    return [
      {
        kind: "ceiling",
        limit: account?.limit_ceiling_percent,
        gate: account?.ceiling,
      },
      { kind: "share", limit: share?.limit, gate: share?.gate },
    ];
  };
  // Why the role stopped, stops at the end of its turn or cannot start.
  const gateReason = () => roleGateLine(agent().gate_stop, gates(), clock());
  /** The role account's reading, as the core last published it or listed it. */
  const readingAccount = () =>
    liveAccount() ??
    accounts().find((account) => account.id === currentAccount());
  /** The resets of the limits the session and the account's reading report. */
  const limitResets = () => [
    agent().limit?.resets_at,
    ...(readingAccount()?.limits?.windows ?? [])
      .filter((window) => window.reached)
      .map((window) => window.resets_at),
  ];
  // ADE-183: the account at its limit, from the session's own stop or a
  // reached window of the reading, until that reset passes. The account has
  // room again once every reached window has reset, so the latest reset shows.
  const reachedLimit = () => {
    const now = clock();
    const current = (at: string | null | undefined) =>
      !at || Date.parse(at) > now;
    const own = agent().limit;
    const resets = [
      ...(own && current(own.resets_at) ? [own.resets_at] : []),
      ...(readingAccount()?.limits?.windows ?? [])
        .filter((window) => window.reached && current(window.resets_at))
        .map((window) => window.resets_at),
    ];
    if (resets.length === 0) return undefined;
    const known = resets
      .filter((at): at is string => at != null)
      .sort((a, b) => Date.parse(b) - Date.parse(a));
    return { resetsAt: known[0] ?? null };
  };
  createEffect(
    () => {
      const gate = nextGateReset(agent().gate_stop, gates(), clock());
      const reset = restoreResumeAt();
      const limits = limitResets()
        .filter((at): at is string => at != null)
        .map((at) => Date.parse(at));
      return [gate, reset, ...limits]
        .filter((at): at is number => at != null && at > clock())
        .sort((a, b) => a - b)[0];
    },
    (at) => {
      if (at == null) return;
      const timer = setTimeout(
        () => setClock(Date.now()),
        Math.min(2_147_483_647, Math.max(0, at - Date.now())),
      );
      return () => clearTimeout(timer);
    },
  );
  const currentAccountLabel = () =>
    accounts().find((account) => account.id === currentAccount())?.label ??
    null;
  const accountLabel = () => currentAccountLabel() ?? text.dash;
  const restoreLimitReason = () => {
    const reset = restoreLimit()?.resets_at;
    if (!reset && (restoreResumeAt() ?? 0) > clock())
      return strings.windowClose.resetUnknown;
    return strings.windowClose.waiting(
      currentAccountLabel(),
      restoreResetTime(reset),
    );
  };
  const busyReason = () =>
    !props.controls.client()
      ? text.disconnected
      : props.controls.busy()
        ? text.busy
        : props.terminal.state === "starting"
          ? text.starting
          : undefined;
  // ADE-58 N4: Claude Code writes the session file with the first message.
  const sessionFileReason = () =>
    agent().session.resumable
      ? undefined
      : agent().client === "claude_code" && usageTotal(props.terminal) === 0
        ? text.notWritten
        : text.missing;
  const sessionResumeReason = () => {
    const { session, notes } = agent();
    if (notes.includes("lease_held")) return text.leaseHeld;
    if (agent().client === "codex" && !session.resumable)
      return text.codexResumeUnavailable;
    if (session.verification === "pending") return text.pending;
    if (session.verification === "unverified") return text.unverified;
    return sessionFileReason();
  };
  const resumeReason = () =>
    (restoreResumeAt() ?? 0) > clock()
      ? restoreLimitReason()
      : (busyReason() ?? sessionResumeReason());
  const switchAccountReason = createMemo(() => {
    if (!switchingAccount()) return undefined;
    const target = relaunchAccount();
    const source = currentAccount();
    if (target && target !== source) {
      // Handover 1.3 has different client support from a live limit move.
      if (agent().client === "codex") return text.switchCodexSession;
      if (agent().client === "antigravity") return text.moveClient;
      const chosen = accounts().find((account) => account.id === target);
      const previous = accounts().find((account) => account.id === source);
      if ((chosen && plainHome(chosen)) || (previous && plainHome(previous)))
        return text.switchPlainHome;
      if (
        chosen &&
        (chosen.kind !== "subscription" || chosen.overage !== "none")
      )
        return text.switchMeteredSession;
    }
    return sessionResumeReason();
  });
  const restartActionLabel = () =>
    switchAccountReason() ? text.newSession : text.applyRestart;
  const stopReason = () =>
    busyReason() ??
    (props.terminal.state === "running" ? undefined : text.stopped);
  // Why the session cannot be moved yet (accounts.md 5.2): a move needs the
  // session idle at the limit. Claude Code may wait for the limit to reset;
  // Qwen Code does not, and the core checks that nothing reached it since.
  const moveReason = () => {
    const busy = busyReason();
    if (busy) return busy;
    const client = agent().client;
    if (
      client !== "claude_code" &&
      client !== "qwen_code" &&
      client !== "codex"
    )
      return text.moveClient;
    if (restoreLimit()) {
      const file = sessionFileReason();
      return file ?? (moveTargets().length ? undefined : text.moveNoTarget);
    }
    if (props.terminal.state !== "running" || agent().state !== "at_limit")
      return text.moveNotAtLimit;
    if (client === "claude_code" && !agent().idle_confirmed_at)
      return text.moveWaiting;
    if (client === "qwen_code" && agent().limit?.kind !== "usage_limit")
      return text.moveNotAtLimit;
    // The move needs the session's file in the target's reach (accounts.md 5.4).
    const file = sessionFileReason();
    if (file) return file;
    if (moveTargets().length === 0) return text.moveNoTarget;
  };
  // The move of this role, read again until it settles. One read that fails
  // is tried again; the line stops following it after two in a row.
  const ownMove = () => props.controls.moved(agent().role_id);
  const [failedReads, setFailedReads] = createSignal(0);
  createEffect(
    () => ({ current: ownMove(), failed: failedReads() }),
    ({ current, failed }) => {
      const client = props.controls.client();
      if (!current || !client || !keepsFollowing(current, failed)) return;
      const timer = setTimeout(() => {
        void client
          .request("account.move.get", { move_id: current.move_id })
          .then((result) => {
            setFailedReads(0);
            props.controls.setMoved(result.move);
          })
          .catch(() => setFailedReads(failed + 1));
      }, 1000);
      return () => clearTimeout(timer);
    },
  );
  const moveLine = () => {
    const current = ownMove();
    if (!current) return undefined;
    if (current.state === "done")
      return text.moveDone(
        accounts().find((account) => account.id === current.to_account_id)
          ?.label ?? text.unknown,
      );
    if (current.state === "failed") {
      if (current.outcome === "rolled_back") return text.moveRolledBack;
      if (current.outcome === "old_lost") return text.moveOldLost;
      return current.failure?.code === "interrupted"
        ? text.moveInterrupted
        : text.moveFailed;
    }
    return `${moveStepText(current) ?? text.moveFailed}. ${text.moving}`;
  };
  const target = (): RoleTarget => ({
    role_id: agent().role_id,
    expect_generation: props.terminal.generation,
  });
  const relaunch = (at: RoleTarget, session: "new" | "resume") =>
    props.controls.mutateRole("agent.relaunch", {
      ...at,
      session,
      ...(restoreLimit() && currentAccount()
        ? { account_id: currentAccount() }
        : {}),
    });
  const total = () => {
    if (!agent().usage) return undefined;
    const count = strings.number(usageTotal(props.terminal));
    return agent().notes.includes("usage_unreadable")
      ? `${count} · ${text.usageIncomplete}`
      : count;
  };
  const limit = () => {
    if (reachedLimit()) return text.limitReached;
    const current = (readingAccount()?.limits?.windows ?? []).filter(
      (window) => !window.resets_at || Date.parse(window.resets_at) > clock(),
    );
    const usage = current.flatMap((window) => window.used_percent ?? []);
    return usage.length
      ? strings.overview.percent(Math.max(...usage))
      : undefined;
  };

  // ADE-73: one action beside «Диалог» and «⋯», the rest in «⋯». ADE-183:
  // the one shown stops a working agent, else «Запустить» starts it.
  const lead = (): "stop" | "start" =>
    props.terminal.state === "running" ? "stop" : "start";
  /** «Запустить» resumes the session when it can, else starts a new one. */
  const startsResume = () =>
    Boolean(restoreLimit()) || (!props.sandbox && !resumeReason());
  // ADE-183: the account at its limit in plain words and the reset time, a
  // fact that also describes «Запустить». The core schedules no wait for a
  // start. With a ceiling or a project share that holds new starts (the gate
  // line above) it refuses the start (accounts.md 4.4), and the line says so.
  // Otherwise it promises nothing: the client starts, and an account with
  // usage credits may still work. A role restored at its limit keeps the
  // restore's own line (core-ipc 13).
  const limitNoteId = createUniqueId();
  const limitNote = () => {
    if (props.sandbox) return undefined;
    if (restoreLimit())
      return { line: restoreLimitReason(), restore: true, describes: false };
    const reached = reachedLimit();
    if (!reached) return undefined;
    const line = text.limitLine(currentAccountLabel(), reached.resetsAt);
    const stopped = props.terminal.state !== "running";
    return {
      line:
        stopped && gateReason() ? `${line} ${text.limitStartRefused}` : line,
      restore: false,
      describes: stopped,
    };
  };
  /**
   * «Сменить аккаунт» opens the move when the session can move now (it keeps
   * the session, accounts.md 5.2); otherwise the restart options, whose
   * account field it focuses.
   */
  const accountPanel = () => {
    if (!moveReason()) return "move";
    return props.terminal.state === "running" ? "restart" : "switch-account";
  };
  const [menu, setMenu] = createSignal<{
    lead: ReturnType<typeof lead>;
    busyReason?: string;
    resumeReason?: string;
    moveReason?: string;
    stopReason?: string;
  }>();
  const menuOpen = () => menu() !== undefined;
  // Keep the action strip and the menu's rows in the same places until close.
  const shownLead = () => menu()?.lead ?? lead();
  const menuId = createUniqueId();
  let actionsBox: HTMLDivElement | undefined;
  let menuButton: HTMLButtonElement | undefined;
  let menuPanel: HTMLDivElement | undefined;
  const closeOptions = () => {
    setPanel(undefined);
    setPending(undefined);
    menuButton?.focus();
  };
  /** Focuses the field with `id`, else the options' first field. */
  const focusOptions = (id?: string) => {
    onSettled(() =>
      (id
        ? document.getElementById(id)
        : optionsForm?.querySelector<HTMLElement>('[role="combobox"]')
      )?.focus(),
    );
  };
  const toggleOptions = (
    kind: NonNullable<ReturnType<typeof panel>>,
    field?: string,
  ) => {
    if (panel() === kind) {
      closeOptions();
      return;
    }
    if (kind !== "move") {
      setRestartTo("");
      setModel(agent().model ?? "");
      setEffort(agent().effort ?? "");
    } else {
      setMoveTo("");
    }
    setPanel(kind);
    focusOptions(field);
  };
  const toggleMenu = () => {
    if (panel()) {
      closeOptions();
      setMenu(undefined);
      return;
    }
    setMenu(
      menuOpen()
        ? undefined
        : {
            lead: lead(),
            busyReason: busyReason(),
            resumeReason: resumeReason(),
            moveReason: moveReason(),
            stopReason: stopReason(),
          },
    );
  };
  // Review 2, B2: placed as the other «⋯» panels, inside the window and
  // scrolling inside when it is taller than the room it gets.
  placeUnder(
    menuOpen,
    () => menuButton,
    () => menuPanel,
    { fixedWhileOpen: true },
  );
  // A press outside the actions closes «⋯».
  createEffect(menuOpen, (open) => {
    if (!open) return;
    const away = (event: PointerEvent) => {
      if (
        !(event.target instanceof Node) ||
        !actionsBox?.contains(event.target)
      )
        setMenu(undefined);
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  });
  type Place = "lead" | "menu";
  /** Any action closes «⋯» first, so its question or form shows. */
  const closeThen = (run: () => void) => () => {
    setMenu(undefined);
    run();
  };
  // ADE-183: Resume and New session stay under «⋯» as the two ways to start.
  const resumeAction = () => (
    <RoleAction
      label={text.resume}
      reason={resumeReason()}
      openingReason={menu()?.resumeReason}
      run={closeThen(guarded(text.resume, (at) => relaunch(at, "resume")))}
    />
  );
  const newAction = () => (
    <RoleAction
      label={text.newSession}
      reason={busyReason()}
      openingReason={menu()?.busyReason}
      run={closeThen(guarded(text.newSession, (at) => relaunch(at, "new")))}
    />
  );
  const startAction = () => (
    <RoleAction
      label={text.start}
      icon={<PlayIcon />}
      reason={startsResume() ? resumeReason() : busyReason()}
      describedBy={limitNote()?.describes ? limitNoteId : undefined}
      run={closeThen(() => {
        const session = startsResume() ? "resume" : "new";
        guarded(session === "resume" ? text.resume : text.newSession, (at) =>
          relaunch(at, session),
        )();
      })}
      primary
      compact
    />
  );
  const changeAccount = closeThen(() => {
    const kind = accountPanel();
    toggleOptions(kind, kind === "move" ? undefined : restartToId);
  });
  const stopAction = (place: Place) => (
    <RoleAction
      label={text.stop}
      reason={stopReason()}
      openingReason={place === "menu" ? menu()?.stopReason : undefined}
      run={closeThen(
        guarded(text.stop, (at) => props.controls.mutateRole("agent.stop", at)),
      )}
      compact={place === "lead"}
    />
  );
  const teamReason = createUniqueId();

  return (
    <section
      class="role-tab-header"
      aria-labelledby={heading}
      data-single={props.single ? "" : undefined}
    >
      <Show when={restored()}>
        {(entry) => <RestoreTabNote entry={entry()} />}
      </Show>
      <div class="role-tab-row">
        <Show when={props.single}>
          <span class="role-tab-tile" aria-hidden="true">
            <ClientMark client={agent().client} />
          </span>
        </Show>
        <div class="role-tab-who">
          <div class="role-tab-title">
            <h5 id={heading}>{props.terminal.title}</h5>
            {/* The sandbox's stand-in shows the mark of the client it plays. */}
            <ClientName client={agent().client}>
              {props.sandbox
                ? strings.core.sandbox.client
                : clients[agent().client]}
            </ClientName>
            <span class="role-tab-state" data-state={agent().state}>
              {roleStateLabel(props.terminal)}
            </span>
          </div>
          <dl class="role-tab-facts">
            <Show when={!props.sandbox}>
              <div>
                <dt>{text.account}</dt>
                <dd>{accountLabel()}</dd>
              </div>
            </Show>
            <div>
              <dt>{text.model}</dt>
              <dd {...modelIdAttributes(agent().model)}>
                {modelName(agent().model ?? "") || text.default}
              </dd>
            </div>
            {/* ADE-23b N8: the stand-in has no effort to show. */}
            <Show when={!props.sandbox}>
              <div>
                <dt>{text.effort}</dt>
                <dd>{effortLabel(agent().effort ?? "")}</dd>
              </div>
            </Show>
            <Show when={limit()}>
              {(value) => (
                <div>
                  <dt>{text.limit}</dt>
                  <dd>{value()}</dd>
                </div>
              )}
            </Show>
            <Show when={total()}>
              {(value) => (
                <div>
                  <dt>{text.usage}</dt>
                  <dd>{value()}</dd>
                </div>
              )}
            </Show>
          </dl>
          <Show when={control()}>
            {(current) => <RoleControlLine control={current()} />}
          </Show>
          {/* ADE-75: why a ceiling or a project share holds the role. */}
          <Show when={gateReason()}>
            {(reason) => (
              <p class="role-tab-gate" role="status">
                {reason()}
              </p>
            )}
          </Show>
          <Show when={launch()}>
            {(current) => (
              <LaunchNotice
                launch={current()}
                title={props.terminal.title}
                onOpen={props.onScreen}
              />
            )}
          </Show>
        </div>
        <div
          class="role-tab-actions"
          ref={(element) => (actionsBox = element)}
          onKeyDown={(event) => {
            if (event.key !== "Escape" || !menuOpen()) return;
            setMenu(undefined);
            menuButton?.focus();
          }}
          onFocusOut={(event) => {
            const next = event.relatedTarget;
            if (next instanceof Node && !actionsBox?.contains(next))
              setMenu(undefined);
          }}
        >
          {/* ADE-183: the lead action comes first, then «Диалог» and «⋯». */}
          <div class="role-tab-lead">
            <Switch>
              <Match when={shownLead() === "stop"}>{stopAction("lead")}</Match>
              <Match when={shownLead() === "start"}>{startAction()}</Match>
            </Switch>
          </div>
          <Show when={props.onDialog}>
            {(open) => (
              <button
                type="button"
                class="role-tab-dialog"
                onClick={() => open()()}
              >
                <ChatIcon />
                {text.dialog}
              </button>
            )}
          </Show>
          <button
            type="button"
            class="icon-button role-tab-more"
            ref={(element) => (menuButton = element)}
            aria-label={text.more}
            aria-expanded={menuOpen() ? "true" : "false"}
            aria-controls={menuId}
            onClick={toggleMenu}
          >
            <MoreIcon />
          </button>
          <div
            id={menuId}
            ref={(element) => (menuPanel = element)}
            class="role-tab-menu"
            role="group"
            aria-label={text.more}
            hidden={!menuOpen()}
          >
            {/* ADE-23b N8: Resume is not promised for the sandbox. */}
            <Show when={!props.sandbox}>{resumeAction()}</Show>
            {newAction()}
            <Show when={!props.sandbox}>
              <RoleAction
                label={text.restart}
                reason={busyReason()}
                openingReason={menu()?.busyReason}
                run={closeThen(() => toggleOptions("restart"))}
                expanded={settings()}
              />
              <RoleAction
                label={text.replace}
                reason={text.replaceUnavailable}
                openingReason={text.replaceUnavailable}
              />
              <RoleAction
                label={text.moveAction}
                reason={moveReason()}
                openingReason={menu()?.moveReason}
                run={closeThen(() => toggleOptions("move"))}
                expanded={moving()}
              />
            </Show>
            <Show when={shownLead() !== "stop"}>{stopAction("menu")}</Show>
            <Show when={props.single}>
              <RoleAction
                label={text.secondRole}
                reason={strings.terminal.single.secondRole}
                openingReason={strings.terminal.single.secondRole}
              />
            </Show>
            <Show when={!props.sandbox && control()}>
              <RoleAction
                label={strings.control.role.changeSet}
                run={closeThen(() => setSetForm(!setForm()))}
                expanded={setForm()}
              />
            </Show>
            <Show when={!props.sandbox}>
              <RoleAction
                label={text.remove}
                reason={busyReason()}
                openingReason={menu()?.busyReason}
                run={closeThen(() => setRemoving(!removing()))}
                expanded={removing()}
              />
            </Show>
          </div>
        </div>
      </div>
      <Show when={limitNote()}>
        {(note) => (
          <div class="role-tab-limit">
            <p id={limitNoteId} role={note().restore ? "status" : undefined}>
              {note().line}
            </p>
            <RoleAction
              label={text.changeAccount}
              reason={busyReason()}
              run={changeAccount}
              expanded={panel() === accountPanel()}
              compact
            />
          </div>
        )}
      </Show>
      <Show when={setForm() && control()}>
        {(current) => (
          <RoleSetForm
            roleId={props.terminal.agent!.role_id}
            projectId={props.controls.projectId()}
            title={props.terminal.title}
            current={current().set}
            onClose={() => {
              setSetForm(false);
              onSettled(() => menuButton?.focus());
            }}
          />
        )}
      </Show>
      <Show when={panel()}>
        <form
          class="core-form role-tab-settings"
          aria-label={settings() ? text.restart : text.moveAction}
          ref={(element) => (optionsForm = element)}
          onKeyDown={(event) => {
            if (event.key !== "Escape" || event.defaultPrevented) return;
            event.preventDefault();
            closeOptions();
          }}
          onSubmit={(event) => {
            event.preventDefault();
            if (settings()) {
              const session: "new" | "resume" =
                switchingAccount() && !switchAccountReason() ? "resume" : "new";
              const args = {
                session,
                account_id: relaunchAccount(),
                model: model().trim() || null,
                effort: effort() || null,
              };
              guarded(restartActionLabel(), (at) =>
                props.controls.mutateRole(
                  "agent.relaunch",
                  { ...args, ...at },
                  () => {
                    if (settings()) closeOptions();
                  },
                  () => {
                    if (settings()) focusOptions();
                  },
                ),
              )();
            } else {
              const to = moveChoice();
              if (!to) return;
              setFailedReads(0);
              guarded(text.moveApply, (at) =>
                props.controls.moveAccount(
                  {
                    terminal_id: props.terminal.id,
                    expect_generation: at.expect_generation,
                    to_account_id: to,
                  },
                  () => {
                    if (moving()) closeOptions();
                  },
                  () => {
                    if (moving()) focusOptions();
                  },
                ),
              )();
            }
          }}
        >
          <div class="single-agent-start-head">
            <h5>
              <button
                type="button"
                class="role-options-title"
                aria-expanded="true"
                onClick={closeOptions}
              >
                {settings() ? text.restart : text.moveAction}
              </button>
            </h5>
            <button
              type="button"
              class="icon-button quiet"
              aria-label={text.closeOptions}
              onClick={closeOptions}
            >
              <span aria-hidden="true">×</span>
            </button>
          </div>
          <div class="single-agent-fields">
            <Show
              when={settings()}
              fallback={
                <div class="single-agent-field">
                  <label for={moveToId}>{text.moveTo}</label>
                  <Dropdown
                    id={moveToId}
                    label={text.moveTo}
                    value={moveChoice()}
                    options={moveTargets().map((account) => ({
                      value: account.id,
                      label: account.label,
                    }))}
                    disabled={props.controls.busy()}
                    onChange={setMoveTo}
                  />
                </div>
              }
            >
              <ModelPicker
                options={modelOptions()}
                model={model()}
                effort={effort()}
                popupAside
                onModel={(value) => {
                  setModel(value);
                  setEffort("");
                }}
                onEffort={setEffort}
                disabled={props.controls.busy()}
              />
              <div class="single-agent-field">
                <label for={restartToId}>{text.account}</label>
                <Dropdown
                  id={restartToId}
                  label={text.account}
                  value={restartTo()}
                  disabled={props.controls.busy()}
                  options={[
                    {
                      value: "",
                      label: restartAccount()?.label
                        ? `${text.keepAccount} · ${restartAccount()?.label}`
                        : text.keepAccount,
                    },
                    ...accounts().map((account) => ({
                      value: account.id,
                      label: account.label,
                    })),
                  ]}
                  onChange={setRestartTo}
                />
              </div>
            </Show>
          </div>
          <Show when={switchAccountReason()}>
            {(reason) => (
              <p
                id={switchAccountReasonId}
                class="role-tab-notice"
                role="status"
              >
                {reason()}
              </p>
            )}
          </Show>
          <div class="core-form-actions">
            <button
              type="submit"
              class="primary"
              aria-describedby={
                switchAccountReason() ? switchAccountReasonId : undefined
              }
              disabled={Boolean(
                pending() || (settings() ? busyReason() : moveReason()),
              )}
            >
              {settings() ? restartActionLabel() : text.moveApply}
            </button>
            <button type="button" class="quiet" onClick={closeOptions}>
              {text.cancel}
            </button>
          </div>
        </form>
      </Show>
      <Show when={moveLine()}>
        {(line) => (
          <p class="role-tab-notice" role="status">
            {line()}
          </p>
        )}
      </Show>
      <Show when={pending()}>
        {(action) => (
          <div
            class="core-confirm"
            role="group"
            aria-label={text.confirmRunning}
            onKeyDown={(event) => {
              if (event.key !== "Escape") return;
              if (panel()) closeOptions();
              else setPending(undefined);
            }}
          >
            <p>{text.confirmDetail(action().label)}</p>
            <button
              type="button"
              class="danger"
              ref={(element) => (confirmButton = element)}
              disabled={Boolean(busyReason())}
              onClick={() => confirm(action())}
            >
              {text.confirmYes(action().label)}
            </button>
            <button
              type="button"
              class="quiet"
              onClick={() => setPending(undefined)}
            >
              {text.cancel}
            </button>
          </div>
        )}
      </Show>
      <Show when={restarted()}>
        <p class="role-tab-notice" role="status">
          {text.restartedMeanwhile}
        </p>
      </Show>
      <Show when={removing()}>
        <div class="core-confirm">
          <p>{text.removeConfirm}</p>
          <button
            type="button"
            class="danger"
            disabled={Boolean(busyReason())}
            onClick={() => {
              props.controls.mutateRole("role.remove", {
                role_id: agent().role_id,
              });
              setRemoving(false);
            }}
          >
            {text.remove}
          </button>
          <button
            type="button"
            class="quiet"
            onClick={() => setRemoving(false)}
          >
            {text.cancel}
          </button>
        </div>
      </Show>
      {/* As v3-single: the mode under the agent, and the way to a team. */}
      <Show when={props.single}>
        <div class="role-tab-mode">
          <span class="role-tab-mode-name">
            <UsersIcon />
            {strings.terminal.single.mode}
          </span>
          <button
            type="button"
            class="quiet role-tab-team"
            disabled
            title={strings.terminal.single.secondRole}
            aria-describedby={teamReason}
          >
            {strings.terminal.single.team}
            <ChevronRight />
          </button>
          <span id={teamReason} class="visually-hidden">
            {strings.terminal.single.secondRole}
          </span>
        </div>
      </Show>
    </section>
  );
}

export function RoleAction(props: {
  label: string;
  reason?: string;
  /** The reason that sets the menu row's height and width until close. */
  openingReason?: string;
  run?: () => void;
  primary?: boolean;
  expanded?: boolean;
  /** Shown as a button: the reason is its tooltip, read as its description. */
  compact?: boolean;
  /** Drawn before the label. */
  icon?: JSX.Element;
  /** An element on the page that also describes the action. */
  describedBy?: string;
}) {
  const reason = createUniqueId();
  const description = () =>
    [props.reason ? reason : undefined, props.describedBy]
      .filter(Boolean)
      .join(" ") || undefined;
  return (
    <div class="role-tab-action">
      <button
        type="button"
        class={props.primary ? "primary" : "quiet"}
        title={props.compact ? props.reason : undefined}
        disabled={Boolean(props.reason)}
        aria-describedby={description()}
        aria-expanded={
          props.expanded === undefined
            ? undefined
            : props.expanded
              ? "true"
              : "false"
        }
        onClick={() => {
          if (!props.reason) props.run?.();
        }}
      >
        {props.icon}
        {props.label}
      </button>
      <Show when={props.reason || props.openingReason}>
        <small
          class={props.openingReason ? undefined : "visually-hidden"}
          data-opening-reason={props.openingReason}
        >
          <span id={reason}>{props.reason}</span>
        </small>
      </Show>
    </div>
  );
}
