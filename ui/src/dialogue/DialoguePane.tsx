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
  onCleanup,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { CoreError, type CoreClient } from "../ipc/client";
import type {
  Common_CodexDialogueSetup,
  Common_dialogue_configure_codex_args,
} from "../ipc/wire.generated";
import { appName } from "../i18n/app-name";
import { Markdown } from "../output/Markdown";
import { ChevronRight } from "../shell/icons";
import { Listen } from "../speech/Listen";
import { language, strings } from "../strings";
import { createPhone } from "../team/TaskParts";
import { createDialogue } from "./reader";
import {
  noticeRows,
  pasteParts,
  type Block,
  type MessageBlock,
  type NoticeRow,
  type ToolBlock,
} from "./feed";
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
        hourCycle: "h23",
      });
}

export function DialoguePane(props: {
  visible: boolean;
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
  /** What stands about the role's last session, which this record is not of. */
  ended?: string;
  /**
   * ADE-266: set while a running Codex role waits for its first message,
   * with when this window last sent it Enter.
   */
  firstMessage?: () => FirstMessage | undefined;
  /** ADE-266 B2: what the Dialogue's notice blocks on, for the role's header. */
  onBlock?: (block: DialogueBlock | undefined) => void;
  onAvailable?: (available: boolean) => void;
  waitingForRecord?: () => boolean;
  headerActions?: JSX.Element;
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
  const rows = createMemo(() => noticeRows(feed.blocks()));
  const codexSetup = () => {
    const current = dialogue.state();
    return current.phase === "unavailable" ? current.codexSetup : undefined;
  };
  const waiting = () => {
    const setup = codexSetup();
    return (
      setup !== undefined &&
      waitsForFirstPrompt(setup, props.stopped, props.firstMessage?.())
    );
  };
  // A check is worth offering only once a message went in and the session
  // still has no link a while later.
  const [late, setLate] = createSignal(false);
  createEffect(
    () => (waiting() ? props.firstMessage?.()?.sentAt : undefined),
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
  /** The notice that stands between the role and its Dialogue, if any. */
  const block = (): DialogueBlock | undefined => {
    const current = dialogue.state();
    if (current.phase === "failed") return "unavailable";
    if (current.phase !== "unavailable") return undefined;
    const setup = current.codexSetup;
    if (!setup)
      return current.reason === "session_pending" ? undefined : "unavailable";
    if (props.stopped) return undefined;
    return (
      hooksProblem(setup) ??
      (setup.launch_shape
        ? "launch_shape"
        : waiting() && late()
          ? "missed"
          : undefined)
    );
  };
  createEffect(block, (value) => props.onBlock?.(value));
  onCleanup(() => props.onBlock?.(undefined));
  if (props.onAvailable) {
    createEffect(
      () => dialogue.state().phase,
      (phase) => props.onAvailable?.(phase === "ready"),
    );
    onCleanup(() => props.onAvailable?.(false));
  }
  let scroller: HTMLDivElement | undefined;
  let anchor: { height: number; top: number } | undefined;
  const [unseen, setUnseen] = createSignal(false);
  const phone = createPhone();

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
    if (!scroller?.clientHeight) return;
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

  // The record can arrive while the terminal is in front. The hidden log has
  // no scroll height then. Follow the end on return unless the reader scrolled up.
  createEffect(
    () => props.visible,
    (visible, previous) => {
      if (visible && previous === false)
        onSettled(() => {
          if (following && scroller) toEnd();
        });
    },
  );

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
        {props.headerActions}
        <Show when={!props.managed}>
          <p class="dialogue-note">
            {props.stopped ? text.readOnlyStopped : text.readOnly}
          </p>
        </Show>
        <Show when={props.ended}>
          {(line) => (
            <p class="ended-unreported" role="status">
              {line()}
            </p>
          )}
        </Show>
      </header>
      <Switch>
        <Match
          when={(() => {
            const current = dialogue.state();
            return current.phase === "loading" ? current : undefined;
          })()}
        >
          {(pending) => (
            <p class="muted dialogue-status" role="status">
              {pending().silent
                ? strings.core.noCore.desktop.no_answer[0]
                : text.loading}
            </p>
          )}
        </Match>
        <Match when={dialogue.state().phase === "empty"}>
          <p class="muted dialogue-status" role="status">
            {text.noRecord}
          </p>
        </Match>
        <Match
          when={(() => {
            const current = dialogue.state();
            return current.phase === "failed" ? current : undefined;
          })()}
        >
          {(failure) => (
            <div class="dialogue-status core-error" aria-live="polite">
              <p>
                {failure().silent
                  ? strings.core.noCore.desktop.no_answer[0]
                  : text.failed}
              </p>
              <button type="button" class="quiet" onClick={dialogue.retry}>
                {text.retry}
              </button>
            </div>
          )}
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
                  {current().reason === "file_missing" &&
                  props.waitingForRecord?.()
                    ? text.noRecord
                    : text.reasons[current().reason]}
                </p>
              }
            >
              {(setup) => (
                <CodexSetup
                  setup={setup()}
                  stopped={props.stopped}
                  firstMessage={props.firstMessage?.()}
                  late={late()}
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
                      <Show when={rows().get(block)?.count !== 0}>
                        <li>
                          <BlockView
                            block={block}
                            phone={phone()}
                            row={rows().get(block)}
                          />
                          <Show
                            when={props.visible !== false && props.client()}
                            keyed
                          >
                            {(client) => (
                              <Show when={dialogue.replies().get(block.key)}>
                                {(reply) => (
                                  <Listen
                                    client={client}
                                    identity={reply().reply_id}
                                    args={{ reply: reply() }}
                                    phone={
                                      phone() ||
                                      client.welcome.principal.kind === "phone"
                                    }
                                  />
                                )}
                              </Show>
                            )}
                          </Show>
                        </li>
                      </Show>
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

/** ADE-266 B2: the notices that hold the Dialogue back, by their short state. */
export type DialogueBlock =
  | "missing"
  | "approval_needed"
  | "unreadable"
  | "launch_shape"
  | "missed"
  | "unavailable";

/** How long a sent first message may go without a linked session. */
const LINK_WAIT_MS = 10_000;

/** The hooks problem of a Codex profile, if it has one. */
function hooksProblem(setup: Common_CodexDialogueSetup) {
  return setup.state === "missing" ||
    setup.state === "approval_needed" ||
    setup.state === "unreadable"
    ? setup.state
    : undefined;
}

/** With the hooks approved and nothing else to fix, the running role only
    needs its first message to link the session (ADE-266, after ADE-265). */
function waitsForFirstPrompt(
  setup: Common_CodexDialogueSetup,
  stopped: boolean,
  firstMessage: FirstMessage | undefined,
) {
  return (
    !stopped &&
    firstMessage !== undefined &&
    !hooksProblem(setup) &&
    !setup.launch_shape
  );
}

function CodexSetup(props: {
  setup: Common_CodexDialogueSetup;
  stopped: boolean;
  firstMessage?: FirstMessage;
  /** A first message went in and the session is still not linked. */
  late: boolean;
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
    const problem = hooksProblem(current);
    if (problem === "missing")
      return current.hook_revision ? copy.missing : copy.missingManaged;
    return problem ? copy[problem] : undefined;
  };
  const firstPrompt = () =>
    waitsForFirstPrompt(setup(), props.stopped, props.firstMessage);
  const missed = () => firstPrompt() && props.late;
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

/** Whose words a message holds: never the person's when somebody else sent it. */
function author(message: MessageBlock) {
  if (message.role === "assistant") return text.agent;
  switch (message.from?.kind) {
    case "role":
      return text.fromRole(message.from.title);
    case "session":
      return text.fromSession(message.from.session);
    case "core":
      return appName;
    default:
      return text.user;
  }
}

function BlockView(props: { block: Block; phone: boolean; row?: NoticeRow }) {
  const block = props.block;
  return (
    <Switch>
      <Match when={block.kind === "message" && block}>
        {(message) => (
          <article
            class="dialogue-message"
            data-role={message().role}
            aria-label={author(message())}
          >
            <header>
              <strong>{author(message())}</strong>
              <time>{clock(message().at)}</time>
            </header>
            <Show
              when={message().role === "assistant"}
              fallback={
                <Show
                  when={message().pastes}
                  fallback={<p>{message().text}</p>}
                >
                  {(pastes) => (
                    <For each={pasteParts(message().text, pastes())}>
                      {(part) =>
                        part.pasted ? (
                          <blockquote class="dialogue-paste">
                            {part.text}
                          </blockquote>
                        ) : (
                          <p>{part.text}</p>
                        )
                      }
                    </For>
                  )}
                </Show>
              }
            >
              <Markdown
                body={message().text}
                truncated={message().truncated}
                phone={props.phone}
                heading={6}
              />
            </Show>
            <Show when={message().truncated}>
              <p class="muted">{text.truncated}</p>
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
      <Match when={block.kind === "notice" && block}>
        {(event) => {
          const { at, notice } = event() as Extract<Block, { kind: "notice" }>;
          return (
            <p class="dialogue-event">
              <span>{text.notices[notice](props.row?.count ?? 1)}</span>
              <time>{clock(props.row?.at ?? at)}</time>
            </p>
          );
        }}
      </Match>
      <Match when={block.kind === "compaction" && block}>
        {(compaction) => {
          const {
            at,
            text: summary,
            truncated,
          } = compaction() as Extract<Block, { kind: "compaction" }>;
          return (
            <details class="dialogue-tool">
              <summary>
                <span class="dialogue-tool-name">{text.compacted}</span>
                <time class="dialogue-tool-summary">{clock(at)}</time>
              </summary>
              <pre>{summary}</pre>
              <Show when={truncated}>
                <p class="muted">{text.truncated}</p>
              </Show>
            </details>
          );
        }}
      </Match>
    </Switch>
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
