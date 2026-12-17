// The role's conversation (adapters.md 13.5). The
// newest items show first and the view follows the end while the owner has not
// scrolled up; older items come as the owner reaches the top. A tool call is one
// line, name and short argument, and opens to its result.
import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { CoreError, type CoreClient } from "../ipc/client";
import type {
  Common_CodexDialogueSetup,
  Common_dialogue_configure_codex_args,
} from "../ipc/wire.generated";
import { OutputActions } from "../output/OutputActions";
import { ChevronRight } from "../shell/icons";
import { detectOutput } from "../output/detect";
import { language, strings } from "../strings";
import { createDialogue } from "./reader";
import type { Block, ToolBlock } from "./feed";
import "./dialogue.css";

const text = strings.terminal.dialogue;
/** How far from the end still counts as following it, in pixels. */
const FOLLOW_SLACK = 48;
/** How near the top older items are asked for, in pixels. */
const TOP_REACH = 160;

function clock(at: string | undefined): string {
  if (!at) return "";
  const date = new Date(at);
  return Number.isNaN(date.getTime())
    ? ""
    : date.toLocaleTimeString(language(), {
        hour: "2-digit",
        minute: "2-digit",
      });
}

export function DialoguePane(props: {
  client: () => CoreClient | undefined;
  terminalId: () => string;
  stopped: boolean;
  /** What the core last told of the session file, from `terminal.dialogue_updated`. */
  grown: () => unknown;
  /** Changes when the tab's agent does. */
  nudge: () => unknown;
  /** Changes when the core's state was installed afresh. */
  reread: () => unknown;
  managed?: boolean;
  /**
   * ADE-266: set while a running Codex role waits for its first message,
   * with when this window last sent it Enter.
   */
  firstMessage?: () => FirstMessage | undefined;
  children?: JSX.Element;
}) {
  const heading = createUniqueId();
  let following = true;
  const dialogue = createDialogue({
    client: props.client,
    terminalId: props.terminalId,
    grown: props.grown,
    nudge: props.nudge,
    reread: props.reread,
    atEnd: () => following,
  });
  const { feed } = dialogue;
  let scroller: HTMLDivElement | undefined;
  let anchor: { height: number; top: number } | undefined;
  const [unseen, setUnseen] = createSignal(false);

  const nearEnd = () =>
    !scroller ||
    scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <=
      FOLLOW_SLACK;
  const toEnd = () => {
    if (scroller) scroller.scrollTop = scroller.scrollHeight;
    following = true;
    setUnseen(false);
    dialogue.settle();
  };

  function onScroll() {
    const was = following;
    following = nearEnd();
    if (following) setUnseen(false);
    if (following && !was) dialogue.settle();
    if (
      scroller &&
      scroller.scrollTop < TOP_REACH &&
      dialogue.older() &&
      !dialogue.loadingOlder()
    ) {
      anchor = { height: scroller.scrollHeight, top: scroller.scrollTop };
      void dialogue.loadOlder();
    }
  }

  // After the blocks are in the page: the end for a new read, the same line for
  // older ones, and the end for new ones only while the owner is at it.
  createEffect(feed.change, (change) => {
    if (!scroller) return;
    if (change.kind === "reset") {
      toEnd();
    } else if (change.kind === "prepend" && anchor) {
      scroller.scrollTop = anchor.top + (scroller.scrollHeight - anchor.height);
      anchor = undefined;
    } else if (change.kind === "append") {
      if (following) toEnd();
      else setUnseen(true);
    }
  });

  return (
    <section
      class="dialogue"
      data-managed={props.managed ? "" : undefined}
      aria-labelledby={heading}
    >
      <header class="dialogue-head">
        <h5 id={heading}>{text.title}</h5>
        <Show when={!props.managed}>
          <p class="dialogue-note">{text.readOnly}</p>
        </Show>
      </header>
      <Switch>
        <Match when={dialogue.state().phase === "loading"}>
          <p class="muted dialogue-status" role="status">
            {text.loading}
          </p>
        </Match>
        <Match when={dialogue.state().phase === "empty"}>
          <p class="muted dialogue-status" role="status">
            {text.noRecord}
          </p>
        </Match>
        <Match when={dialogue.state().phase === "failed"}>
          <div class="dialogue-status core-error" aria-live="polite">
            <p>{text.failed}</p>
            <button type="button" class="quiet" onClick={dialogue.retry}>
              {text.retry}
            </button>
          </div>
        </Match>
        <Match
          when={(() => {
            const current = dialogue.state();
            return current.phase === "unavailable" ? current : undefined;
          })()}
        >
          {(current) => (
            <Show
              when={current().codexSetup}
              fallback={
                <p class="muted dialogue-status" role="status">
                  {text.reasons[current().reason]}
                </p>
              }
            >
              {(setup) => (
                <CodexSetup
                  setup={setup()}
                  stopped={props.stopped}
                  firstMessage={props.firstMessage?.()}
                  retry={dialogue.retry}
                  configure={dialogue.configureCodex}
                />
              )}
            </Show>
          )}
        </Match>
        <Match when={dialogue.state().phase === "ready"}>
          <Show when={!dialogue.atLatest()}>
            <div class="dialogue-gap" role="status">
              <span>{text.gap}</span>
              <button type="button" class="quiet" onClick={dialogue.latest}>
                {text.latest}
              </button>
            </div>
          </Show>
          <div class="dialogue-frame">
            <div
              class="dialogue-scroll"
              ref={(element) => (scroller = element)}
              tabindex="0"
              role="log"
              aria-live="off"
              aria-labelledby={heading}
              onScroll={onScroll}
            >
              <Show when={dialogue.older()}>
                <button
                  type="button"
                  class="quiet dialogue-older"
                  disabled={dialogue.loadingOlder()}
                  onClick={() => {
                    if (scroller)
                      anchor = {
                        height: scroller.scrollHeight,
                        top: scroller.scrollTop,
                      };
                    void dialogue.loadOlder();
                  }}
                >
                  {dialogue.loadingOlder() ? text.loadingOlder : text.older}
                </button>
              </Show>
              <Show
                when={feed.blocks().length > 0}
                fallback={<p class="muted">{text.empty}</p>}
              >
                <ol class="dialogue-list">
                  <For each={feed.blocks()}>
                    {(block) => (
                      <li>
                        <BlockView block={block} />
                      </li>
                    )}
                  </For>
                </ol>
              </Show>
            </div>
            <Show when={unseen()}>
              <button
                type="button"
                class="primary dialogue-new"
                onClick={toEnd}
              >
                {text.newBelow}
              </button>
            </Show>
          </div>
        </Match>
      </Switch>
      {props.children}
    </section>
  );
}

export type FirstMessage = { sentAt?: number };

/** How long a sent first message may go without a linked session. */
const LINK_WAIT_MS = 10_000;

function CodexSetup(props: {
  setup: Common_CodexDialogueSetup;
  stopped: boolean;
  firstMessage?: FirstMessage;
  retry: () => void;
  configure: (
    change: Common_dialogue_configure_codex_args["change"],
  ) => Promise<void>;
}) {
  const copy = text.codexSetup;
  const [busy, setBusy] = createSignal(false);
  const [failure, setFailure] = createSignal<"changed" | "failed">();
  async function configure(
    change: Common_dialogue_configure_codex_args["change"],
  ) {
    setBusy(true);
    setFailure(undefined);
    try {
      await props.configure(change);
    } catch (problem) {
      setFailure(
        problem instanceof CoreError && problem.code === "conflict"
          ? "changed"
          : "failed",
      );
    } finally {
      setBusy(false);
    }
  }
  const setup = () => props.setup;
  /** The installation problem, when the launch could not be recognised. */
  const launchLine = () => {
    const current = setup();
    if (!current.launch_shape) return undefined;
    if (current.launcher_selected) return copy.launcherSelected;
    return current.launcher ? copy.launchShapeFound : copy.launchShape;
  };
  /** The hooks problem, when the profile needs one. */
  const hooksLine = () => {
    const current = setup();
    if (current.state === "missing")
      return current.hook_revision ? copy.missing : copy.missingManaged;
    if (current.state === "approval_needed" || current.state === "unreadable")
      return copy[current.state];
    return undefined;
  };
  // ADE-266, after ADE-265: with the hooks approved and nothing else to fix,
  // the running role only needs its first message to link the session.
  const firstPrompt = () =>
    !props.stopped &&
    props.firstMessage !== undefined &&
    !hooksLine() &&
    !setup().launch_shape;
  // A check is worth offering only once a message went in and the session
  // still has no link a while later.
  const [late, setLate] = createSignal(false);
  createEffect(
    () => (firstPrompt() ? props.firstMessage?.sentAt : undefined),
    (sentAt) => {
      setLate(false);
      if (sentAt === undefined) return;
      const timer = setTimeout(
        () => setLate(true),
        Math.max(0, sentAt + LINK_WAIT_MS - Date.now()),
      );
      return () => clearTimeout(timer);
    },
  );
  const missed = () => firstPrompt() && late();
  /** The one line the notice shows: what to do now. */
  const line = () =>
    hooksLine() ??
    launchLine() ??
    (props.stopped
      ? copy.stopped
      : firstPrompt()
        ? missed()
          ? copy.firstPromptMissed
          : copy.firstPrompt
        : text.reasons.session_pending);
  /** Everything else, behind «Подробнее». */
  const more = () =>
    [
      props.stopped
        ? copy.stopped
        : firstPrompt()
          ? copy.firstPromptWhy
          : text.reasons.session_pending,
      hooksLine(),
      setup().state === "approval_recorded" ? copy.approval_recorded : "",
      launchLine(),
      setup().launch_shape && !setup().launcher_selected ? copy.launchPath : "",
    ].filter((entry): entry is string => Boolean(entry) && entry !== line());
  const moreId = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const recheck = () => (
    <button
      type="button"
      class="quiet"
      disabled={busy()}
      onClick={() => {
        setFailure(undefined);
        props.retry();
      }}
    >
      {copy.recheck}
    </button>
  );
  // ADE-266: one short line with «Подробнее»; the rest of the explanation
  // stays in the status, so a reader hears all of it.
  return (
    <div class="dialogue-status dialogue-setup">
      <div class="dialogue-notice" role="status">
        <div class="dialogue-notice-line">
          <p>{line()}</p>
          <button
            type="button"
            class="quiet dialogue-notice-more"
            aria-expanded={open() ? "true" : "false"}
            aria-controls={moreId}
            onClick={() => setOpen(!open())}
          >
            {copy.details}
            <ChevronRight />
          </button>
        </div>
        <div id={moreId} class="dialogue-notice-details" hidden={!open()}>
          <For each={more()}>{(entry) => <p>{entry}</p>}</For>
          <Show when={setup().state === "unreadable"}>
            <p>
              <code>{setup().hooks_path}</code>
            </p>
          </Show>
          <Show when={setup().launch_shape && !setup().launcher_selected}>
            <Show when={setup().launcher}>
              {(path) => (
                <p>
                  <code>{path()}</code>
                </p>
              )}
            </Show>
          </Show>
        </div>
      </div>
      <Show when={failure()}>
        {(kind) => <p role="alert">{copy[kind()]}</p>}
      </Show>
      <Show when={missed()}>
        <div class="dialogue-setup-actions">{recheck()}</div>
      </Show>
      <Show when={!firstPrompt()}>
        <div class="dialogue-setup-actions">
          <Show when={setup().hook_revision}>
            {(revision) => (
              <button
                type="button"
                class="quiet"
                disabled={busy() || failure() === "changed"}
                onClick={() =>
                  void configure({ kind: "add_hooks", revision: revision() })
                }
              >
                {copy.addHooks}
              </button>
            )}
          </Show>
          <Show when={setup().launcher}>
            {(path) => (
              <button
                type="button"
                class="quiet"
                disabled={busy() || failure() === "changed"}
                onClick={() =>
                  void configure({ kind: "use_launcher", path: path() })
                }
              >
                {copy.useLauncher}
              </button>
            )}
          </Show>
          {recheck()}
        </div>
      </Show>
    </div>
  );
}

function BlockView(props: { block: Block }) {
  const block = props.block;
  return (
    <Switch>
      <Match when={block.kind === "message" && block}>
        {(message) => (
          <article
            class="dialogue-message"
            data-role={message().role}
            aria-label={message().role === "user" ? text.user : text.agent}
          >
            <header>
              <strong>
                {message().role === "user" ? text.user : text.agent}
              </strong>
              <time>{clock(message().at)}</time>
            </header>
            <p>{message().text}</p>
            <Show when={message().truncated}>
              <p class="muted">{text.truncated}</p>
            </Show>
            <Show when={message().role === "assistant"}>
              <ReplyActions
                body={message().text}
                truncated={message().truncated}
              />
            </Show>
          </article>
        )}
      </Match>
      <Match when={block.kind === "tool" && block}>
        {(tool) => <ToolView tool={tool() as ToolBlock} />}
      </Match>
      <Match when={block.kind === "result" && block}>
        {(orphan) => {
          const result = (orphan() as Extract<Block, { kind: "result" }>)
            .result;
          return (
            <details
              class="dialogue-tool"
              data-failed={result.isError ? "" : undefined}
              open={result.isError}
            >
              <summary>
                <span class="dialogue-tool-name">{text.result}</span>
              </summary>
              <pre>{result.text}</pre>
            </details>
          );
        }}
      </Match>
      <Match when={block.kind === "error" && block}>
        {(failure) => (
          <p class="dialogue-error" role="note">
            <strong>{text.error}.</strong>{" "}
            {(failure() as Extract<Block, { kind: "error" }>).text}
          </p>
        )}
      </Match>
    </Switch>
  );
}

function ReplyActions(props: { body: string; truncated: boolean }) {
  const items = createMemo(() =>
    detectOutput(props.body, { truncated: props.truncated }),
  );
  return (
    <Show when={items().length}>
      <OutputActions items={items()} />
    </Show>
  );
}

function ToolView(props: { tool: ToolBlock }) {
  const result = () => props.tool.result();
  return (
    <details
      class="dialogue-tool"
      data-failed={result()?.isError ? "" : undefined}
      open={result()?.isError}
    >
      <summary>
        <span class="dialogue-tool-name">{props.tool.name}</span>
        <span class="dialogue-tool-summary">{props.tool.summary}</span>
        <Show when={result()?.isError}>
          <span class="dialogue-tool-flag">{text.callFailed}</span>
        </Show>
      </summary>
      <Show when={result()} fallback={<p class="muted">{text.noResult}</p>}>
        {(done) => (
          <>
            <pre>{done().text}</pre>
            <Show when={done().truncated}>
              <p class="muted">{text.truncated}</p>
            </Show>
          </>
        )}
      </Show>
    </details>
  );
}
