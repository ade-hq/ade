// S3-H5: a handover in the role tab's header (handover.md 5.3): its step and
// time, the pack to check before the new agent starts, and the result. All of
// it is read from the role's handover record, so a view that connects later,
// or a reload, shows the same.
import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { CoreError } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type {
  Common_AdapterHandover,
  Common_AdapterHandoverFile,
  Common_Terminal,
} from "../ipc/wire.generated";
import { createPress, requireFreshEnter } from "../shell/press";
import { strings } from "../strings";
import {
  dismissHandover,
  dismissedHandovers,
  failureDetail,
  failureLines,
  handoverErrorText,
  missingNoteLine,
  passedLine,
  runningLine,
  stepLine,
  unfinished,
  shownAddress,
  vendor,
} from "./handover";
import { launchProfileLines } from "./role-permission";
import { PackView } from "./HandoverPack";
import { ErrorMessage } from "./parts";
import { paymentWarning, shownPayment } from "./payment-terms";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import "./handover.css";

const text = strings.handover;

type PackRead =
  | { state: "loading" | "failed" | "gone" }
  | {
      state: "ready";
      files: readonly Common_AdapterHandoverFile[];
      sha: string;
      changed: boolean;
    };

function packChanged(error: unknown): boolean {
  return (
    error instanceof CoreError &&
    error.code === "conflict" &&
    error.payload.details.reason === "pack_changed"
  );
}

export function HandoverStatus(props: {
  handover: Common_AdapterHandover;
  terminal: Common_Terminal;
  controls: ProjectTerminalActions;
  showLanguage: boolean;
  /** Why the old session cannot be continued, if it cannot. */
  resumeReason: () => string | undefined;
  onResume: () => void;
}) {
  const handover = () => props.handover;
  const roleId = () => props.terminal.agent!.role_id;
  const press = createPress();
  const account = press.hold(() =>
    props.controls
      .accounts()
      ?.list()
      .find((entry) => entry.id === handover().to.account_id),
  );
  const payment = () =>
    handover().phase === "confirming"
      ? paymentWarning(props.controls.client(), account())
      : undefined;
  const clientName = () => strings.accounts.clients[handover().to.client];
  const working = () => props.controls.handoverRunning(roleId());
  const reviewId = createUniqueId();

  // The clock of a step with a bound: the wait and the note.
  const [now, setNow] = createSignal(Date.now());
  createEffect(
    () =>
      handover().phase === "waiting_idle" ||
      handover().phase === "requesting_note",
    (ticking) => {
      setNow(Date.now());
      if (!ticking) return;
      const timer = setInterval(() => setNow(Date.now()), 1000);
      return () => clearInterval(timer);
    },
  );
  const step = () => stepLine(handover(), now());

  // A result shows until dismissed, and only for the generation it left.
  const [dismissed, setDismissed] = createSignal(dismissedHandovers());
  const resultShown = () =>
    !unfinished(handover()) &&
    !dismissed().includes(handover().id) &&
    props.terminal.generation ===
      (handover().to.generation ?? handover().from.generation);
  const dismiss = () => {
    dismissHandover(handover().id);
    setDismissed((ids) => [...ids, handover().id]);
  };
  const accepted = () => {
    const agent = props.terminal.agent;
    return (
      handover().phase === "done" &&
      handover().to.client !== "codex" &&
      props.terminal.generation === handover().to.generation &&
      agent?.session.verification === "verified"
    );
  };
  const resumable = () =>
    handover().running === "none" && !props.resumeReason();

  // The pack as written: to check before the start, or what was passed.
  const [open, setOpen] = createSignal(false);
  const [read, setRead] = createSignal<PackRead>({ state: "loading" });
  const [notice, setNotice] = createSignal<string>();
  const [error, setError] = createSignal<unknown>();
  let opener: HTMLButtonElement | undefined;
  let reads = 0;
  const readPack = () => {
    const connected = props.controls.client();
    const turn = ++reads;
    if (!connected) {
      setRead({ state: "failed" });
      return;
    }
    setRead({ state: "loading" });
    connected
      .request("agent.handover_pack", {
        role_id: roleId(),
        handover_id: handover().id,
        text: true,
      })
      .then((result) => {
        if (turn !== reads) return;
        if (result.pack_kept === true)
          setRead({
            state: "ready",
            files: result.files ?? [],
            sha: result.pack_sha256,
            changed: result.changed,
          });
        else setRead({ state: "gone" });
      })
      .catch(() => {
        if (turn === reads) setRead({ state: "failed" });
      });
  };
  // Read when opened, and again when a rebuild elsewhere gave a new digest.
  createEffect(
    () =>
      open()
        ? `${handover().id}:${handover().phase}:${handover().pack_sha256}`
        : null,
    (key) => {
      if (key) readPack();
    },
  );
  // The review closes once the handover leaves `confirming`. After a start
  // refused with `pack_changed` it opens again when the rebuilt pack waits for
  // the check (review B4): the core passes `starting` and `building` first.
  const [reopen, setReopen] = createSignal(false);
  createEffect(
    () => handover().phase,
    (phase) => {
      if (phase === "confirming") {
        if (reopen()) {
          setReopen(false);
          setOpen(true);
        }
        return;
      }
      // An ended handover leaves nothing to reopen.
      if (phase === "done" || phase === "failed" || phase === "cancelled")
        setReopen(false);
      if (phase !== "done") setOpen(false);
    },
  );
  const close = () => {
    setOpen(false);
    setReopen(false);
    setNotice(undefined);
    setError(undefined);
    onSettled(() => opener?.focus());
  };
  const confirm = (action: "start" | "rebuild" | "cancel") => {
    const current = read();
    const ids = { role_id: roleId(), handover_id: handover().id };
    let args: Args<"agent.handover_confirm">;
    if (action !== "start") args = { ...ids, action };
    else if (current.state === "ready")
      args = {
        ...ids,
        action,
        pack_sha256: current.sha,
        ...shownPayment(props.controls.client(), account(), Boolean(payment())),
      };
    else return;
    setError(undefined);
    props.controls.runHandover(roleId(), "agent.handover_confirm", args, {
      onDone: () => {
        setNotice(undefined);
        if (action === "rebuild") readPack();
        else setOpen(false);
      },
      onFailure: (cause) => {
        if (!packChanged(cause)) {
          setError(cause);
          return;
        }
        setNotice(text.confirm.rebuilt);
        if (handover().phase !== "confirming") setReopen(true);
        else if (open()) readPack();
        else setOpen(true);
      },
    });
  };
  const reviewLines = () => {
    const lines: string[] = [];
    const current = read();
    if (handover().phase === "confirming") {
      const server = handover().to.local;
      if (server)
        lines.push(
          text.confirm.goesToServer(shownAddress(server.address), server.model),
        );
      else if (handover().kind === "other_client")
        lines.push(text.confirm.goesTo(vendor(handover().to.client)));
      lines.push(
        ...launchProfileLines(
          handover().to.client,
          props.controls.savedProfile(roleId()),
          handover().to.profile,
          props.showLanguage,
        ),
      );
      const shown = notice();
      if (shown) lines.push(shown);
      else if (current.state === "ready" && current.changed)
        lines.push(text.confirm.changed);
    }
    return lines;
  };
  const needsRebuild = () => {
    const current = read();
    return (
      current.state === "gone" || (current.state === "ready" && current.changed)
    );
  };

  return (
    <div class="handover-status" data-phase={handover().phase}>
      <Switch>
        <Match when={step()}>
          {(line) => (
            <p class="handover-step">
              <span role="status">{line().label}</span>
              <Show when={line().time}>
                {(time) => <span class="handover-time"> {time()}</span>}
              </Show>
            </p>
          )}
        </Match>
        <Match when={handover().phase === "confirming"}>
          <div class="handover-ready">
            <p role="status">
              {text.confirm.ready(
                text.size(handover().pack_bytes ?? 0),
                clientName(),
              )}
            </p>
            <button
              type="button"
              class="primary"
              aria-expanded={open() ? "true" : "false"}
              aria-controls={open() ? reviewId : undefined}
              ref={(element) => (opener = element)}
              onClick={() => (open() ? close() : setOpen(true))}
            >
              {text.confirm.review}
            </button>
          </div>
        </Match>
        <Match when={resultShown()}>
          <div class="handover-result" data-phase={handover().phase}>
            <div class="handover-result-lines" role="status">
              <Switch>
                <Match when={handover().phase === "done"}>
                  <p>{passedLine(handover())}</p>
                  <Show when={accepted()}>
                    <p>{text.result.accepted}</p>
                  </Show>
                  <Show when={missingNoteLine(handover())}>
                    {(line) => <p class="muted">{line()}</p>}
                  </Show>
                </Match>
                <Match when={handover().phase === "failed"}>
                  <For each={failureLines(handover())}>
                    {(line) => <p>{line}</p>}
                  </For>
                  <Show when={failureDetail(handover())}>
                    {(detail) => (
                      <p class="core-error-detail" translate="no">
                        {detail()}
                      </p>
                    )}
                  </Show>
                </Match>
                <Match when={handover().phase === "cancelled"}>
                  <p>{text.result.cancelled}</p>
                </Match>
              </Switch>
            </div>
            <div class="handover-result-actions">
              <Show when={handover().phase === "done" && handover().pack_kept}>
                <button
                  type="button"
                  class="quiet"
                  aria-expanded={open() ? "true" : "false"}
                  aria-controls={open() ? reviewId : undefined}
                  ref={(element) => (opener = element)}
                  onClick={() => (open() ? close() : setOpen(true))}
                >
                  {text.result.passed}
                </button>
              </Show>
              <Show when={handover().phase !== "done" && resumable()}>
                <button
                  type="button"
                  class="primary"
                  ref={requireFreshEnter}
                  onClick={() => props.onResume()}
                >
                  {strings.terminal.role.resume}
                </button>
              </Show>
              <button
                type="button"
                class="icon-button quiet"
                aria-label={text.result.dismiss}
                onClick={dismiss}
              >
                <span aria-hidden="true">×</span>
              </button>
            </div>
          </div>
        </Match>
      </Switch>
      <Show when={open()}>
        <div id={reviewId} class="handover-review" onPointerDown={press.begin}>
          <PackView
            title={
              handover().phase === "confirming"
                ? text.confirm.title(clientName())
                : text.result.passed
            }
            state={read().state}
            files={(() => {
              const current = read();
              return current.state === "ready" ? current.files : undefined;
            })()}
            lines={reviewLines()}
            onBack={close}
            actions={
              handover().phase === "confirming" ? (
                <>
                  <Show when={payment()}>
                    {(cost) => <p class="role-launch-cost">{cost()}</p>}
                  </Show>
                  <Show
                    when={needsRebuild()}
                    fallback={
                      <button
                        type="button"
                        class="primary"
                        disabled={working() || read().state !== "ready"}
                        ref={requireFreshEnter}
                        onClick={() => confirm("start")}
                      >
                        {text.confirm.start(clientName())}
                      </button>
                    }
                  >
                    <button
                      type="button"
                      class="primary"
                      disabled={working()}
                      onClick={() => confirm("rebuild")}
                    >
                      {text.confirm.rebuild}
                    </button>
                  </Show>
                  <button
                    type="button"
                    class="quiet"
                    disabled={working()}
                    onClick={() => confirm("cancel")}
                  >
                    {text.confirm.cancel}
                  </button>
                  <Show when={error()}>
                    {(cause) => (
                      <ErrorMessage
                        error={cause()}
                        texts={handoverErrorText}
                        note={
                          cause() instanceof CoreError
                            ? runningLine(handover().running)
                            : undefined
                        }
                      />
                    )}
                  </Show>
                </>
              ) : undefined
            }
          />
        </div>
      </Show>
    </div>
  );
}
