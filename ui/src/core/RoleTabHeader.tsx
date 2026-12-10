import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { nextGateReset, roleGateLine, type RoleGate } from "../accounts/gates";
import { ClientName } from "../clients/ClientMark";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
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
}) {
  const heading = createUniqueId();
  const [settings, setSettings] = createSignal(false);
  const [removing, setRemoving] = createSignal(false);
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
    return result?.account.label ?? null;
  });
  // The account as the core last published it, with its ceiling's state.
  const liveAccount = () =>
    props.controls
      .accounts()
      ?.list()
      .find((account) => account.id === currentAccount());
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
  createEffect(
    () => nextGateReset(agent().gate_stop, gates(), clock()),
    (at) => {
      if (at == null) return;
      const timer = setTimeout(
        () => setClock(Date.now()),
        Math.max(0, at - Date.now()),
      );
      return () => clearTimeout(timer);
    },
  );
  const accountLabel = () =>
    accounts().find((account) => account.id === currentAccount())?.label ??
    text.unknown;
  const busyReason = () =>
    !props.controls.client()
      ? text.disconnected
      : props.controls.busy()
        ? text.busy
        : props.terminal.state === "starting"
          ? text.starting
          : undefined;
  const resumeReason = () => {
    const busy = busyReason();
    if (busy) return busy;
    const { session, notes } = agent();
    if (notes.includes("lease_held")) return text.leaseHeld;
    if (agent().client === "codex" && !session.resumable)
      return text.codexResumeUnavailable;
    if (session.verification === "pending") return text.pending;
    if (session.verification === "unverified") return text.unverified;
    // ADE-58 N4: Claude Code writes the session file with the first message.
    if (!session.resumable)
      return usageTotal(props.terminal) > 0 ? text.missing : text.notWritten;
  };
  const stopReason = () =>
    busyReason() ??
    (props.terminal.state === "running" ? undefined : text.stopped);
  const target = (): RoleTarget => ({
    role_id: agent().role_id,
    expect_generation: props.terminal.generation,
  });
  const relaunch = (at: RoleTarget, session: "new" | "resume") =>
    props.controls.mutateRole("agent.relaunch", { ...at, session });
  const total = () => {
    if (agent().notes.includes("usage_unreadable")) return text.usageIncomplete;
    return agent().usage
      ? strings.number(usageTotal(props.terminal))
      : text.unknown;
  };

  return (
    <section class="role-tab-header" aria-labelledby={heading}>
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
          <dd>{agent().model ?? text.default}</dd>
        </div>
        {/* ADE-23b N8: the stand-in has no effort to show. */}
        <Show when={!props.sandbox}>
          <div>
            <dt>{text.effort}</dt>
            <dd>{agent().effort ?? text.default}</dd>
          </div>
        </Show>
        <div>
          <dt>{text.limit}</dt>
          <dd>{agent().limit ? text.limitReached : text.unknown}</dd>
        </div>
        <div>
          <dt>{text.usage}</dt>
          <dd>{total()}</dd>
        </div>
      </dl>
      <Show when={gateReason()}>
        {(reason) => (
          <p class="role-tab-gate" role="status">
            {reason()}
          </p>
        )}
      </Show>
      <div class="role-tab-actions">
        {/* ADE-23b N8: Resume is not promised for the sandbox. */}
        <Show when={!props.sandbox}>
          <RoleAction
            label={text.resume}
            reason={resumeReason()}
            run={guarded(text.resume, (at) => relaunch(at, "resume"))}
            primary={props.terminal.state !== "running"}
          />
        </Show>
        <RoleAction
          label={text.newSession}
          reason={busyReason()}
          run={guarded(text.newSession, (at) => relaunch(at, "new"))}
        />
        <Show when={!props.sandbox}>
          <RoleAction
            label={text.restart}
            reason={busyReason()}
            run={() => setSettings(!settings())}
            expanded={settings()}
          />
          <RoleAction label={text.replace} reason={text.replaceUnavailable} />
        </Show>
        <RoleAction
          label={text.stop}
          reason={stopReason()}
          run={guarded(text.stop, (at) =>
            props.controls.mutateRole("agent.stop", at),
          )}
        />
        <Show when={props.single}>
          <RoleAction
            label={text.secondRole}
            reason={strings.terminal.single.secondRole}
          />
        </Show>
        <Show when={!props.sandbox}>
          <RoleAction
            label={text.remove}
            reason={busyReason()}
            run={() => setRemoving(!removing())}
            expanded={removing()}
          />
        </Show>
      </div>
      <Show when={settings()}>
        <form
          class="core-form role-tab-settings"
          onSubmit={(event) => {
            event.preventDefault();
            const values = new FormData(event.currentTarget);
            const account = String(values.get("account") ?? "");
            const model = String(values.get("model") ?? "").trim();
            const effort = String(values.get("effort") ?? "").trim();
            const args = {
              ...target(),
              session: "new" as const,
              account_id: account || undefined,
              model: model || undefined,
              effort: effort || undefined,
            };
            setSettings(false);
            guarded(text.applyRestart, (at) =>
              props.controls.mutateRole("agent.relaunch", { ...args, ...at }),
            )();
          }}
        >
          <label>
            {text.model}
            <input name="model" value={agent().model ?? ""} maxlength={200} />
          </label>
          <label>
            {text.effort}
            <input name="effort" value={agent().effort ?? ""} maxlength={200} />
          </label>
          <Show when={accounts().length > 0}>
            <label>
              {text.account}
              <select name="account">
                <option value="">
                  {restartAccount()
                    ? `${text.keepAccount} · ${restartAccount()}`
                    : text.keepAccount}
                </option>
                <For each={accounts()}>
                  {(account) => (
                    <option value={account.id}>{account.label}</option>
                  )}
                </For>
              </select>
            </label>
          </Show>
          <button
            type="submit"
            class="primary"
            disabled={Boolean(busyReason())}
          >
            {text.applyRestart}
          </button>
        </form>
      </Show>
      <Show when={pending()}>
        {(action) => (
          <div
            class="core-confirm"
            role="group"
            aria-label={text.confirmRunning}
            onKeyDown={(event) => {
              if (event.key === "Escape") setPending(undefined);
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
    </section>
  );
}

export function RoleAction(props: {
  label: string;
  reason?: string;
  run?: () => void;
  primary?: boolean;
  expanded?: boolean;
}) {
  const reason = createUniqueId();
  return (
    <div class="role-tab-action">
      <button
        type="button"
        class={props.primary ? "primary" : "quiet"}
        disabled={Boolean(props.reason)}
        aria-describedby={props.reason ? reason : undefined}
        aria-expanded={
          props.expanded === undefined
            ? undefined
            : props.expanded
              ? "true"
              : "false"
        }
        onClick={props.run}
      >
        {props.label}
      </button>
      <Show when={props.reason}>
        <small id={reason}>{props.reason}</small>
      </Show>
    </div>
  );
}
