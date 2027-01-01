import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import { probe, timed } from "../ade-1238";
import { arrivalTicket } from "../actions/arrival";
import type { RunIntent } from "../actions/context";
import { runHosts } from "../actions/hosts";
import type { CoreActions } from "../data/projects-source";
import { isRendered } from "../format";
import { CoreError, prepareOperation } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Projects_run_agent as Agent,
  Projects_run_binding as Binding,
  Projects_run_result as Run,
} from "../ipc/wire.generated";
import { createChangeEffect } from "../on-change";
import { PlayIcon, TerminalIcon } from "../shell/icons";
import { language, strings } from "../strings";
import { createReadPacer } from "../usage/refresh";
import { ErrorMessage, createAction, createAnswerView } from "./parts";
import "./project-run.css";

const text = strings.projectRun;
const resultNoticeDuration = 10_000;
type Snapshot = Result<"project.run.show">;

export function createProjectRun(
  core: CoreActions,
  projectId: string,
  active: () => boolean,
  openTerminal: (id: string) => void,
  canAskAgent: () => boolean,
) {
  const [state, setState] = createSignal<Snapshot>();
  const [noticeRunId, setNoticeRunId] = createSignal<string>();
  // The core has answered since the page came on screen; until then the
  // state is what an earlier visit read (review B25).
  const [fresh, setFresh] = createSignal(false);
  const [connection, setConnection] =
    createSignal<ReturnType<CoreActions["terminalClient"]>>();
  const action = createAction(core);
  const bindAction = createAction(core);
  const [bindFeedback, setBindFeedback] = createSignal<"sent" | "no_agent">();
  let bindRequest: ReturnType<typeof prepareOperation<"mail.send">> | undefined;
  createChangeEffect(
    () => state()?.binding?.revision,
    () => {
      bindAction.abandon();
      bindAction.clear();
      bindRequest = undefined;
      setBindFeedback(undefined);
    },
  );
  let runReads: ReturnType<typeof createReadPacer> | undefined;
  let receivedSnapshot = false;
  let noticeTimer: ReturnType<typeof setTimeout> | undefined;
  function dismissResult() {
    clearTimeout(noticeTimer);
    setNoticeRunId(undefined);
  }
  function refresh() {
    return runReads?.press();
  }

  // Project updates can reevaluate active() without changing the connection.
  const activeClient = createMemo(() =>
    active() ? core.terminalClient() : undefined,
  );
  createEffect(activeClient, (client) => {
    if (!client?.welcome.features.includes("project_run")) {
      setConnection(undefined);
      return;
    }
    setConnection(client);
    const reads = createReadPacer(0, async (background, signal) => {
      try {
        const result = await client.request(
          "project.run.show",
          {
            project_id: projectId,
          },
          undefined,
          { background, read: true, signal },
        );
        if (signal.aborted) return;
        const previous = state()?.run;
        const run = result.run;
        // The first snapshot is history. Delivery updates to one result also
        // leave its existing notice deadline and dismissal alone.
        if (!run || run.state === "active") {
          dismissResult();
        } else if (
          receivedSnapshot &&
          (run.id !== previous?.id || previous.state === "active")
        ) {
          dismissResult();
          setNoticeRunId(run.id);
          noticeTimer = setTimeout(dismissResult, resultNoticeDuration);
        }
        receivedSnapshot = true;
        setState(result);
        setFresh(true);
      } catch {
        // Keep the last view for a transient reconnect.
      }
    });
    runReads = reads;
    const cancel = client.onEvent((event) => {
      if (!("ev" in event)) return;
      switch (event.name) {
        case "project.updated":
          if (event.data?.project.id === projectId) void reads.poke(true);
          break;
        case "terminal.updated":
        case "terminal.added":
          if (event.data?.terminal.project_id === projectId)
            void reads.poke(true);
          break;
        case "mail.updated":
          if (event.data?.message.project_id === projectId)
            void reads.poke(true);
          break;
      }
    });
    void reads.poke(false);
    return () => {
      cancel();
      runReads = undefined;
      reads.stop();
      receivedSnapshot = false;
      setFresh(false);
      dismissResult();
    };
  });

  return {
    projectId,
    action,
    bindAction,
    bindFeedback,
    canAskAgent,
    state,
    fresh,
    noticeRunId,
    dismissResult,
    outputTerminal: (id: string) => core.terminal(id),
    available: () => connection() !== undefined && state() !== undefined,
    worktrees: () => core.worktrees(projectId) ?? [],
    async askAgent() {
      const client = connection();
      if (
        !client ||
        !canAskAgent() ||
        state()?.binding ||
        bindAction.running() ||
        bindFeedback() === "sent"
      )
        return;
      setBindFeedback(undefined);
      await bindAction.run(async (track) => {
        if (!bindRequest) {
          const roles = await core.listRoles(projectId);
          const recipient =
            roles.find((role) => role.key === "pm") ??
            roles.find((role) => role.control?.set === "pm") ??
            roles.find((role) => role.key === "lead") ??
            roles.find((role) => role.control?.set === "lead");
          if (connection() !== client || !canAskAgent() || state()?.binding)
            return;
          if (!recipient) {
            setBindFeedback("no_agent");
            return;
          }
          bindRequest = prepareOperation("mail.send", {
            project_id: projectId,
            to: { kind: "role", role_id: recipient.id },
            kind: "note",
            text: text.bindRequest,
          });
        }
        const operation = bindRequest;
        track(operation.opId);
        try {
          await operation.attempt(client);
          if (bindRequest === operation) setBindFeedback("sent");
        } catch (cause) {
          if (cause instanceof CoreError && bindRequest === operation)
            bindRequest = undefined;
          throw cause;
        }
      });
    },
    async start(binding: Binding, confirmed: boolean) {
      const client = connection();
      if (!client) return;
      // From the palette, the reply opens the terminal only while no newer
      // palette action or the owner's own move took over, and the focus
      // then settles there (arrival.ts, reviews B33, B37, B38).
      const ticket = arrivalTicket();
      const open = (id: string) => {
        if (ticket) ticket.act(() => openTerminal(id));
        else openTerminal(id);
      };
      dismissResult();
      const operation = prepareOperation("project.run.start", {
        project_id: projectId,
        revision: binding.revision,
        ...(confirmed ? { confirm: binding.terms } : {}),
      });
      await action.run(async (track) => {
        track(operation.opId);
        try {
          const result = await operation.attempt(client);
          open(result.terminal.id);
        } catch (cause) {
          if (cause instanceof CoreError) {
            const meta = cause.payload.details;
            if (
              meta?.reason === "run_active" &&
              typeof meta.terminal_id === "string"
            ) {
              open(meta.terminal_id);
              return;
            }
            if (cause.payload.admitted) return;
          }
          throw cause;
        } finally {
          await refresh();
        }
      }, "shown");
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
      }, "shown");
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
      }, "shown");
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
      }, "shown");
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
  showResultNotice: boolean;
  edit: () => void;
  openTerminal: (id: string) => void;
  outputHref: (id: string) => string;
  openAgent: (id?: string) => void;
}) {
  const binding = () => props.run.state()?.binding;
  const last = () => props.run.state()?.run;
  const live = () => last()?.state === "active";
  const unbound = () => !binding() && !live();
  const showAskAgent = () => unbound() && props.run.canAskAgent();
  const [confirmation, setConfirmation] = createSignal<Binding>();
  const [hint, setHint] = createSignal(false);
  // A press or a refusal opens the hint, which lies over the page: it closes
  // when the mouse leaves it and the button, on a press elsewhere and on
  // Escape. Pointing at the button shows it again.
  const [putAway, setPutAway] = createSignal<unknown>(null);
  // Escape hides it under a mouse or a focus that stays there too, until
  // either comes back to the button or another refusal arrives.
  const [escaped, setEscaped] = createSignal(false);
  const refusalOpen = () => {
    const error = props.run.action.error();
    return Boolean(error) && error !== putAway();
  };
  const closeHint = () => {
    setHint(false);
    setPutAway(() => props.run.action.error());
  };
  /** A finger leaves with every tap, so only a pointer that hovers counts. */
  const leave = (event: PointerEvent) => {
    const to = event.relatedTarget;
    if (
      event.pointerType === "touch" ||
      (to instanceof Node &&
        (runButton?.contains(to) || hintPanel?.contains(to)))
    )
      return;
    closeHint();
  };
  const [pointerFocus, setPointerFocus] = createSignal(false);
  const titleId = createUniqueId();
  const hintId = createUniqueId();
  const singleHintId = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  let control: HTMLDivElement | undefined;
  let runButton: HTMLButtonElement | undefined;
  let hintPanel: HTMLDivElement | undefined;
  createChangeEffect(unbound, () => {
    setHint(false);
  });
  createEffect(
    () => props.run.action.error(),
    () => {
      setEscaped(false);
    },
  );
  // A request to the agent that failed opens the hint again, as a refusal of
  // the start does: the mouse may have left it before the answer came.
  createEffect(
    () =>
      props.run.bindAction.error() || props.run.bindFeedback() === "no_agent",
    (failed) => {
      if (!failed) return;
      setHint(true);
      setEscaped(false);
    },
  );

  // WebKit can match :focus-visible after a click or dialog focus restoration.
  onSettled(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Tab") setPointerFocus(false);
      else if (event.key === "Escape") {
        closeHint();
        // Hidden, the hint's own button cannot keep the focus.
        if (hintPanel?.contains(document.activeElement)) runButton?.focus();
        setEscaped(true);
      }
    };
    const onPointerDown = (event: PointerEvent) => {
      if (
        event.target instanceof Node &&
        !control?.contains(event.target) &&
        !hintPanel?.contains(event.target)
      )
        closeHint();
    };
    document.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("pointerdown", onPointerDown, true);
    };
  });

  function status(run: Run) {
    switch (run.state) {
      case "active":
        return text.running;
      case "succeeded":
        return run.duration_ms === undefined
          ? text.succeeded
          : `${text.succeeded} · ${text.duration(Math.round(run.duration_ms / 1000))}`;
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
  const resultText = (run: Run) =>
    [
      status(run),
      run.start_error ? text.startFailed : undefined,
      run.signal,
      run.exit_code !== null &&
      run.state !== "stopped" &&
      run.state !== "succeeded"
        ? text.exitCode(run.exit_code)
        : undefined,
    ]
      .filter(Boolean)
      .join(" · ");
  const output = (run: Run) => {
    const terminal =
      run.terminal_id && props.run.outputTerminal(run.terminal_id);
    return terminal && terminal.state !== "closed" ? terminal.id : undefined;
  };
  const lastOutput = () => {
    const run = last();
    return run && run.state !== "active" ? output(run) : undefined;
  };
  const resultNotice = () => {
    const run = last();
    return props.showResultNotice &&
      !late() &&
      run &&
      run.state !== "active" &&
      run.id === props.run.noticeRunId()
      ? run
      : undefined;
  };
  function openOutput(event: MouseEvent, id: string) {
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey)
      return;
    event.preventDefault();
    props.openTerminal(id);
  }
  /**
   * The palette's row still says what the button does: the same run to
   * stop, or a start of the same binding (reviews B25, B28).
   */
  const offers = (intent: RunIntent) =>
    intent.kind === "stop"
      ? live() && last()?.id === intent.runId
      : !live() &&
        (intent.revision === null || intent.revision === binding()?.revision);
  // An object, so the same sentence twice in a row is read out each time.
  const [late, setLate] = createSignal<{ text: string }>();
  let lateTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(lateTimer));
  /** Says why a palette row that was read earlier does nothing now (ADE-1024). */
  function sayLate(intent?: RunIntent) {
    clearTimeout(lateTimer);
    if (!intent) {
      setLate(undefined);
      return;
    }
    const words = text.late;
    const stops = intent.kind === "stop";
    const now = live()
      ? stops
        ? words.another
        : words.running
      : stops
        ? words.ended
        : words.changed;
    setLate({ text: now });
    lateTimer = setTimeout(() => setLate(undefined), resultNoticeDuration);
  }
  /**
   * The button's press, the palette's too (ADE-281). From the palette it
   * does what the row offered or, when the button offers something else
   * now, takes the focus and says so; the hint of an unbound button opens with
   * the focus on the button. True when the focus goes into what the press
   * opens.
   */
  function press(intent?: RunIntent): boolean {
    setEscaped(false);
    if (props.run.action.running()) return false;
    if (intent && !offers(intent)) {
      sayLate(intent);
      runButton?.focus();
      return true;
    }
    sayLate();
    const run = last();
    if (run?.state === "active") {
      void props.run.stop(run);
      return false;
    }
    const snapshot = binding();
    if (!snapshot) {
      if (!intent) {
        setHint((open) => !open);
        return false;
      }
      setHint(true);
      runButton?.focus();
      return true;
    }
    if (snapshot.confirmed) {
      void props.run.start(snapshot, false);
      return false;
    }
    setConfirmation(snapshot);
    dialog?.showModal();
    return true;
  }
  onSettled(() =>
    runHosts.register(props.run.projectId, {
      visible: () => Boolean(control && isRendered(control)),
      state: () =>
        props.run.fresh()
          ? {
              label: binding()?.label ?? null,
              revision: binding()?.revision ?? null,
              live: live(),
              runId: live() ? (last()?.id ?? null) : null,
              confirmed: binding()?.confirmed === true,
              busy: props.run.action.running(),
            }
          : "reading",
      press: (intent) => press(intent),
    }),
  );

  return (
    <>
      <div
        class="project-head-run run-control"
        data-pointer-focus={pointerFocus() ? "true" : "false"}
        ref={(element) => (control = element)}
      >
        <button
          type="button"
          class="ov-button"
          aria-disabled={
            unbound() || props.run.action.running() ? "true" : "false"
          }
          aria-describedby={
            unbound() && !showAskAgent() ? `${hintId} ${singleHintId}` : hintId
          }
          ref={(element) => (runButton = element)}
          onPointerDown={() => setPointerFocus(true)}
          onPointerEnter={() => setEscaped(false)}
          onPointerLeave={leave}
          onFocus={() => setEscaped(false)}
          onClick={() => press()}
        >
          <Show when={!live()}>
            <PlayIcon />
          </Show>
          <span>{live() ? text.stop : (binding()?.label ?? text.start)}</span>
        </button>
        <Show when={lastOutput()}>
          {(id) => (
            <a
              class="icon-button"
              href={props.outputHref(id())}
              aria-label={text.openOutput}
              title={text.openOutput}
              onClick={(event) => openOutput(event, id())}
            >
              <TerminalIcon />
            </a>
          )}
        </Show>
      </div>
      <div class="notice-region run-notice" aria-live="polite">
        <Show when={late()} keyed>
          {(line) => <p class="notice">{line.text}</p>}
        </Show>
        <Show when={resultNotice()}>
          {(run) => (
            <div class="notice run-summary">
              <Show
                when={output(run())}
                fallback={
                  <strong data-failed={run().state === "failed"}>
                    {resultText(run())}
                  </strong>
                }
              >
                {(id) => (
                  <a
                    class="run-link"
                    href={props.outputHref(id())}
                    onClick={(event) => openOutput(event, id())}
                  >
                    {resultText(run())}
                  </a>
                )}
              </Show>
              <Show when={run().state !== "succeeded" && run().finished_at}>
                {(at) => (
                  <time datetime={new Date(at()).toISOString()}>
                    {timestamp(at())}
                  </time>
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
              <button
                type="button"
                class="icon-button quiet"
                aria-label={text.dismissResult}
                onClick={() => {
                  setPointerFocus(true);
                  runButton?.focus({ preventScroll: true });
                  props.run.dismissResult();
                }}
              >
                <span aria-hidden="true">×</span>
              </button>
            </div>
          )}
        </Show>
      </div>
      <div
        class="run-tooltip"
        data-unbound={unbound() ? "" : undefined}
        data-open={(unbound() && hint()) || refusalOpen() ? "true" : "false"}
        data-hidden={escaped() ? "" : undefined}
        ref={(element) => (hintPanel = element)}
        onPointerDown={() => setPointerFocus(true)}
        onPointerLeave={leave}
      >
        <span id={hintId} role={showAskAgent() ? undefined : "tooltip"}>
          {binding()?.command ?? text.unbound}
        </span>
        <Show when={unbound() && !showAskAgent()}>
          <div id={singleHintId} class="run-tooltip-guidance">
            {text.unboundSingle}
          </div>
        </Show>
        <Show when={props.run.action.error()}>
          {(error) => <ErrorMessage error={error()} lineOnly />}
        </Show>
        <Show when={showAskAgent()}>
          <button
            type="button"
            class="run-link"
            aria-disabled={
              props.run.bindAction.running() ||
              props.run.bindFeedback() === "sent"
                ? "true"
                : undefined
            }
            onClick={() => {
              setHint(true);
              void props.run.askAgent();
            }}
          >
            {text.askAgent}
          </button>
          <span role="status">
            {props.run.bindFeedback() === "sent" && text.bindRequested}
            {props.run.bindFeedback() === "no_agent" && text.noBindAgent}
          </span>
          <Show when={props.run.bindAction.error()}>
            {(error) => <ErrorMessage error={error()} lineOnly />}
          </Show>
        </Show>
      </div>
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
                  class="primary"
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
  // The run's own buttons share the action, so the form marks its presses.
  const answer = createAnswerView(
    () => props.run.action.error(),
    () => props.run.action.running(),
    { marked: true },
  );
  const binding = () => props.run.state()?.binding;
  const [label, setLabel] = createSignal("");
  const [command, setCommand] = createSignal("");
  const [checkout, setCheckout] = createSignal("");
  const titleId = createUniqueId();
  createChangeEffect(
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
          answer.pressed();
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
            <For each={probe.lazyOptions ? [] : worktrees()}>
              {(tree) =>
                timed("options", () => (
                  <option value={tree.id}>{tree.branch ?? tree.path}</option>
                ))
              }
            </For>
          </select>
        </label>
        <div class="run-dialog-actions">
          <Show when={binding()}>
            <button
              type="button"
              class="ov-button quiet"
              disabled={props.run.action.running()}
              onClick={() => {
                answer.pressed();
                void props.run.clear();
              }}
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
          {(error) => (
            <ErrorMessage error={error()} lineOnly place={answer.place} />
          )}
        </Show>
      </form>
    </section>
  );
}
