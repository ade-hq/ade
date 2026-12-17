import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { CoreActions } from "../data/projects-source";
import { CoreError, prepareOperation } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Projects_run_agent as Agent,
  Projects_run_binding as Binding,
  Projects_run_result as Run,
} from "../ipc/wire.generated";
import { PlayIcon } from "../shell/icons";
import { language, strings } from "../strings";
import { ErrorMessage, createAction } from "./parts";
import "./project-run.css";

const text = strings.projectRun;
type Snapshot = Result<"project.run.show">;

export function createProjectRun(
  core: CoreActions,
  projectId: string,
  active: () => boolean,
  openTerminal: (id: string) => void,
) {
  const [state, setState] = createSignal<Snapshot>();
  const [connection, setConnection] =
    createSignal<ReturnType<CoreActions["terminalClient"]>>();
  const action = createAction(core);
  let refreshCount = 0;
  async function refresh(client = connection()) {
    if (!client) return;
    const request = ++refreshCount;
    try {
      const result = await client.request("project.run.show", {
        project_id: projectId,
      });
      if (connection() === client && request === refreshCount) {
        setState(result);
      }
    } catch {
      // Keep the last view for a transient reconnect.
    }
  }
  createEffect(
    () => (active() ? core.terminalClient() : undefined),
    (client) => {
      if (!client?.welcome.features.includes("project_run")) {
        setConnection(undefined);
        return;
      }
      setConnection(client);
      const cancel = client.onEvent((event) => {
        if (!("ev" in event)) return;
        switch (event.name) {
          case "project.updated":
            if (event.data?.project.id === projectId) void refresh(client);
            break;
          case "terminal.updated":
          case "terminal.added":
            if (event.data?.terminal.project_id === projectId)
              void refresh(client);
            break;
          case "mail.updated":
            if (event.data?.message.project_id === projectId)
              void refresh(client);
            break;
        }
      });
      void refresh(client);
      return cancel;
    },
  );

  return {
    action,
    state,
    available: () => connection() !== undefined && state() !== undefined,
    worktrees: () => core.worktrees(projectId) ?? [],
    async start(binding: Binding, confirmed: boolean) {
      const client = connection();
      if (!client) return;
      const operation = prepareOperation("project.run.start", {
        project_id: projectId,
        revision: binding.revision,
        ...(confirmed ? { confirm: binding.terms } : {}),
      });
      await action.run(async (track) => {
        track(operation.opId);
        try {
          const result = await operation.attempt(client);
          openTerminal(result.terminal.id);
        } catch (cause) {
          if (cause instanceof CoreError) {
            const meta = cause.payload.details;
            if (
              meta?.reason === "run_active" &&
              typeof meta.terminal_id === "string"
            ) {
              openTerminal(meta.terminal_id);
              return;
            }
            if (cause.payload.admitted) return;
          }
          throw cause;
        } finally {
          await refresh();
        }
      });
    },
    async stop(run: Run) {
      const client = connection();
      if (!client) return;
      const operation = prepareOperation("project.run.stop", {
        project_id: projectId,
        run_id: run.id,
      });
      await action.run(async (track) => {
        track(operation.opId);
        await operation.attempt(client);
      });
      await refresh();
    },
    async save(label: string, command: string, worktree: string) {
      const client = connection();
      if (!client) return;
      const operation = prepareOperation("project.run.set", {
        project_id: projectId,
        label,
        command,
        checkout: worktree
          ? { kind: "worktree", worktree_id: worktree }
          : { kind: "main" },
      });
      await action.run(async (track) => {
        track(operation.opId);
        await operation.attempt(client);
      });
      await refresh();
    },
    async clear() {
      const client = connection();
      if (!client) return;
      const operation = prepareOperation("project.run.clear", {
        project_id: projectId,
      });
      await action.run(async (track) => {
        track(operation.opId);
        await operation.attempt(client);
      });
      await refresh();
    },
  };
}

type Controller = ReturnType<typeof createProjectRun>;

function agentName(agent: Agent) {
  const client = strings.accounts.clients[agent.client];
  return agent.title === client ? client : `${client} (${agent.title})`;
}

function timestamp(at: number) {
  return new Intl.DateTimeFormat(language(), {
    day: "2-digit",
    month: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  }).format(at);
}

function boundDescription(binding: Binding) {
  return text.bound(
    binding.bound_by ? agentName(binding.bound_by) : text.owner,
    timestamp(binding.bound_at),
  );
}

export function ProjectRunButton(props: {
  run: Controller;
  edit: () => void;
  openTerminal: (id: string) => void;
  openAgent: (id?: string) => void;
}) {
  const binding = () => props.run.state()?.binding;
  const last = () => props.run.state()?.run;
  const live = () => last()?.state === "active";
  const [confirmation, setConfirmation] = createSignal<Binding>();
  const [hint, setHint] = createSignal(false);
  const [pointerFocus, setPointerFocus] = createSignal(false);
  const titleId = createUniqueId();
  const hintId = createUniqueId();
  let dialog: HTMLDialogElement | undefined;

  // WebKit can match :focus-visible after a click or dialog focus restoration.
  onSettled(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Tab") setPointerFocus(false);
    };
    document.addEventListener("keydown", onKeyDown, true);
    return () => document.removeEventListener("keydown", onKeyDown, true);
  });

  function status(run: Run) {
    switch (run.state) {
      case "active":
        return text.running;
      case "succeeded":
        return text.succeeded;
      case "stopped":
        return text.stopped;
      case "interrupted":
        return text.interrupted;
      case "failed":
        if (run.delivery === "delivered" && run.recipient)
          return text.delivered(agentName(run.recipient));
        if (run.delivery === "offline") return text.offline;
        if (run.delivery === "queued") return text.queued;
        if (run.delivery === "failed") return text.undelivered;
        return text.failed;
    }
  }
  return (
    <>
      <div
        class="project-head-run run-control"
        data-pointer-focus={pointerFocus() ? "true" : "false"}
      >
        <button
          type="button"
          class="ov-button"
          aria-disabled={
            (!binding() && !live()) || props.run.action.running()
              ? "true"
              : "false"
          }
          aria-describedby={hintId}
          onBlur={() => setHint(false)}
          onPointerDown={() => setPointerFocus(true)}
          onClick={() => {
            if (props.run.action.running()) return;
            const run = last();
            if (run?.state === "active") {
              void props.run.stop(run);
              return;
            }
            const snapshot = binding();
            if (!snapshot) {
              setHint((open) => !open);
              return;
            }
            if (snapshot.confirmed) void props.run.start(snapshot, false);
            else {
              setConfirmation(snapshot);
              dialog?.showModal();
            }
          }}
        >
          <Show when={!live()}>
            <PlayIcon />
          </Show>
          <span>{live() ? text.stop : (binding()?.label ?? text.start)}</span>
        </button>
      </div>
      <Show when={last() || props.run.action.error()}>
        <div class="run-summary" aria-live="polite">
          <Show when={last()}>
            {(run) => (
              <>
                <strong data-failed={run().state === "failed"}>
                  {status(run())}
                </strong>
                <Show when={run().start_error}>{text.startFailed}</Show>
                <Show when={run().signal}>
                  {(signal) => <span>{signal()}</span>}
                </Show>
                <Show
                  when={run().exit_code !== null && run().state !== "stopped"}
                >
                  <span>{text.exitCode(run().exit_code ?? 0)}</span>
                </Show>
                <Show when={run().finished_at}>
                  {(at) => (
                    <time datetime={new Date(at()).toISOString()}>
                      {timestamp(at())}
                    </time>
                  )}
                </Show>
                <Show when={run().terminal_id}>
                  {(id) => (
                    <button
                      type="button"
                      class="run-link"
                      onClick={() => props.openTerminal(id())}
                    >
                      {text.output}
                    </button>
                  )}
                </Show>
                <Show when={run().delivery === "offline"}>
                  <button
                    type="button"
                    class="run-link"
                    onClick={() => props.openAgent(run().recipient?.role_id)}
                  >
                    {text.startAgent}
                  </button>
                </Show>
              </>
            )}
          </Show>
          <Show when={props.run.action.error()}>
            {(error) => <ErrorMessage error={error()} lineOnly />}
          </Show>
        </div>
      </Show>
      <span
        id={hintId}
        role="tooltip"
        class="run-tooltip"
        data-open={!binding() && !live() && hint() ? "true" : "false"}
      >
        {binding()?.command ?? text.unbound}
      </span>
      <dialog
        class="team-dialog project-run-dialog"
        aria-labelledby={titleId}
        ref={(element) => (dialog = element)}
        onClose={() => setConfirmation(undefined)}
        onPointerDown={() => setPointerFocus(true)}
      >
        <Show when={confirmation()}>
          {(snapshot) => (
            <div class="team-dialog-body">
              <h3 id={titleId}>{text.confirm(snapshot().label)}</h3>
              <pre translate="no">{snapshot().command}</pre>
              <dl>
                <dt>{text.cwd}</dt>
                <dd translate="no">{snapshot().terms.cwd}</dd>
                <dt>{text.shell}</dt>
                <dd translate="no">{snapshot().terms.shell ?? text.noShell}</dd>
              </dl>
              <p class="muted">{boundDescription(snapshot())}</p>
              <div class="team-dialog-actions">
                <button
                  type="button"
                  class="run-link"
                  onClick={() => {
                    dialog?.close();
                    props.edit();
                  }}
                >
                  {text.edit}
                </button>
                <button
                  type="button"
                  class="ov-button quiet"
                  onClick={() => dialog?.close()}
                >
                  {text.cancel}
                </button>
                <button
                  type="button"
                  class="ov-button primary"
                  onClick={() => {
                    const binding = snapshot();
                    dialog?.close();
                    void props.run.start(binding, true);
                  }}
                >
                  {text.start}
                </button>
              </div>
            </div>
          )}
        </Show>
      </dialog>
    </>
  );
}

export function ProjectRunSettings(props: { run: Controller }) {
  const binding = () => props.run.state()?.binding;
  const [label, setLabel] = createSignal("");
  const [command, setCommand] = createSignal("");
  const [checkout, setCheckout] = createSignal("");
  const titleId = createUniqueId();
  createEffect(
    () => binding()?.revision,
    () => {
      setLabel(binding()?.label ?? "");
      setCommand(binding()?.command ?? "");
      setCheckout(binding()?.worktree_id ?? "");
    },
  );
  const worktrees = () =>
    props.run
      .worktrees()
      .filter((tree) => tree.location !== "main" && tree.state === "ready");
  const missing = () =>
    checkout() && !worktrees().some((tree) => tree.id === checkout());
  return (
    <section
      class="settings-section project-run-settings"
      aria-labelledby={titleId}
    >
      <h4 id={titleId}>{text.settings}</h4>
      <Show when={binding()}>
        {(saved) => <p class="muted">{boundDescription(saved())}</p>}
      </Show>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void props.run.save(label(), command(), checkout());
        }}
      >
        <label>
          {text.label}
          <input
            required
            maxlength={80}
            value={label()}
            onInput={(e) => setLabel(e.currentTarget.value)}
          />
        </label>
        <label>
          {text.command}
          <textarea
            required
            maxlength={4096}
            rows={3}
            value={command()}
            onInput={(e) => setCommand(e.currentTarget.value)}
          />
        </label>
        <label>
          {text.cwd}
          <select
            value={checkout()}
            onChange={(e) => setCheckout(e.currentTarget.value)}
          >
            <option value="">{text.main}</option>
            <Show when={missing()}>
              <option value={checkout()}>{text.missingCheckout}</option>
            </Show>
            <For each={worktrees()}>
              {(tree) => (
                <option value={tree.id}>{tree.branch ?? tree.path}</option>
              )}
            </For>
          </select>
        </label>
        <div class="run-dialog-actions">
          <Show when={binding()}>
            <button
              type="button"
              class="ov-button quiet"
              disabled={props.run.action.running()}
              onClick={() => void props.run.clear()}
            >
              {text.clear}
            </button>
          </Show>
          <button
            type="submit"
            class="ov-button primary"
            disabled={props.run.action.running() || Boolean(missing())}
          >
            {text.save}
          </button>
        </div>
        <Show when={props.run.action.error()}>
          {(error) => <ErrorMessage error={error()} lineOnly />}
        </Show>
      </form>
    </section>
  );
}
