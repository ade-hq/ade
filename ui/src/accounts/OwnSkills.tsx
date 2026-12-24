// A person's own skills and rules in the accounts adehq created (accounts.md
// 2.8): one folder for all of them, what of it is copied and what is not, and
// how far each account is. The person confirms what they see; nothing is copied
// before that.
import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  flush,
  onCleanup,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { describeError, type ErrorTexts } from "../core/errors";
import {
  ErrorMessage,
  createAction,
  createAnswerView,
  type Action,
} from "../core/parts";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type {
  Common_AccountProjectionState,
  Common_OwnSkillsAccount,
  Common_OwnSkillsItem,
} from "../ipc/wire.generated";
import { ListPreview } from "../overview/parts";
import { strings } from "../strings";
import { accountErrorText } from "./errors";
import { pickFolder } from "./folderPicker";

const text = strings.accounts.own;
const clients = strings.accounts.clients;
type State = Result<"account.own_skills.get">;
type Review = Result<"account.own_skills.preview">;

/** Names without a remark a group shows before the person asks for the rest. */
const plainNames = 12;

/** A name or a path that breaks after its own separators and not inside a word;
    a separator it starts with stays with the first part. */
function Name(props: { text: string }) {
  return (
    <span class="own-skills-name" translate="no">
      <For
        each={props.text.match(
          /^[-_./\\]+[^-_./\\]+[-_./\\]*|[^-_./\\]*[-_./\\]+|[^-_./\\]+/g,
        )}
      >
        {(part) => (
          <>
            {part}
            <wbr />
          </>
        )}
      </For>
    </span>
  );
}

function conflictState(cause: unknown): unknown {
  return cause instanceof CoreError && cause.code === "conflict"
    ? cause.payload.details.state
    : undefined;
}

/** Why the core refused the folder. */
function refusal(cause: unknown): keyof typeof text.refused | null {
  if (
    conflictState(cause) !== "own_skills_refused" ||
    !(cause instanceof CoreError)
  )
    return null;
  const reason = cause.payload.details.reason;
  return typeof reason === "string" && reason in text.refused
    ? (reason as keyof typeof text.refused)
    : null;
}

/** The keyboard is somewhere else on the page by now. */
function elsewhere(root: HTMLElement): boolean {
  const at = document.activeElement;
  return at !== null && at !== document.body && !root.contains(at);
}

/** An older core has no such call; there is nothing to show then. */
function callMissing(cause: unknown): boolean {
  return (
    cause instanceof CoreError &&
    (cause.code === "unknown_op" || cause.code === "unsupported")
  );
}

export function OwnSkills(props: {
  core: CoreActions;
  actions: AccountActions;
  /** Goes up when the person asks to look at the accounts again. */
  looks: number;
}) {
  const heading = createUniqueId();
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  let section: HTMLElement | undefined;
  const [state, setState] = createSignal<State | null>(null);
  const [failure, setFailure] = createSignal<{ cause: unknown } | null>(null);
  const [review, setReview] = createSignal<Review | null>(null);
  const [moved, setMoved] = createSignal(false);
  // The folder of the last look or yes: a refusal names it.
  const [tried, setTried] = createSignal("");
  const [asking, setAsking] = createSignal<"back" | "off" | null>(null);

  // While it is off, an account that got its copy leaves the list, and the
  // keyboard may be in its row: it goes on to the next row that stays, else to
  // the section's own controls. A row that waits for an answer counts as well,
  // since its pressed button is disabled and may have lost the focus.
  function update(next: State) {
    const at = document.activeElement;
    const rows = Array.from(
      section?.querySelectorAll<HTMLElement>(".own-skills-accounts > li") ?? [],
    );
    const held = rows.findIndex(
      (row) =>
        row.contains(at) ||
        (at === document.body && row.getAttribute("aria-busy") === "true"),
    );
    setState(next);
    if (held < 0) return;
    flush();
    if (rows[held]?.isConnected) return;
    const stays = rows.slice(held + 1).find((row) => row.isConnected);
    if (stays) stays.focus();
    else arrive();
  }

  // An answer that a later question or decision has overtaken is dropped.
  let latest = 0;
  async function load() {
    const mine = ++latest;
    try {
      const found = await props.actions.ownSkills();
      if (mine !== latest) return;
      update(found);
      setFailure(null);
    } catch (cause) {
      if (mine === latest) setFailure({ cause });
    }
  }
  createEffect(
    () => `${props.actions.ownSkillsRevision()}\n${props.looks}`,
    () => {
      void load();
    },
  );
  // Nothing tells of an edit in the person's own folder: it is read again when
  // they come back to the window.
  const returned = () => void load();
  window.addEventListener("focus", returned);
  onCleanup(() => window.removeEventListener("focus", returned));

  // A read that started before the reply may hold the state before the
  // decision: the new one drops it.
  async function send(args: Args<"account.own_skills.set">) {
    try {
      update(await props.actions.setOwnSkills(args));
    } finally {
      void load();
    }
  }

  // The keyboard follows the steps: into the review or the question, and back
  // to the button that opened it, or the first one when that is gone, or the
  // heading when there is none to press. A person who went elsewhere in the
  // meantime is left there.
  let opener = "";
  function arrive() {
    flush();
    if (!section || elsewhere(section)) return;
    const actions = ":scope > .account-actions > button:not(:disabled)";
    const target =
      section.querySelector<HTMLElement>(
        ":scope > .own-skills-review, :scope > .core-confirm",
      ) ??
      section.querySelector<HTMLElement>(`${actions}[data-step="${opener}"]`) ??
      section.querySelector<HTMLElement>(actions) ??
      section.querySelector<HTMLElement>(":scope > h4");
    target?.focus();
  }

  function ask(question: "back" | "off") {
    opener = question;
    action.clear();
    setAsking(question);
    arrive();
  }

  async function read(folder?: string) {
    setAsking(null);
    setMoved(false);
    setReview(null);
    setTried(folder ?? state()?.folder ?? "");
    await action.run(async () => {
      setReview(await props.actions.previewOwnSkills(folder ? { folder } : {}));
    }, "shown");
    arrive();
  }

  async function choose() {
    opener = "choose";
    let folder: string | null = null;
    if (
      await action.run(async () => {
        folder = await pickFolder(text.dialog);
      })
    )
      if (folder) return read(folder);
    arrive();
  }

  async function decide(args: Args<"account.own_skills.set">) {
    await action.run(async () => {
      await send(args);
      setAsking(null);
    });
    arrive();
  }

  // The folder changed between the look and the yes: the person looks again.
  // One that cannot be used any more leaves nothing to say yes to.
  async function apply() {
    const shown = review();
    if (!shown) return;
    setTried(shown.folder);
    await action.run(async () => {
      try {
        await send({
          action: "apply",
          folder: shown.folder,
          hash: shown.hash,
        });
        setReview(null);
      } catch (cause) {
        if (conflictState(cause) !== "own_skills_changed") {
          if (refusal(cause)) setReview(null);
          throw cause;
        }
        const now = await props.actions
          .previewOwnSkills({ folder: shown.folder })
          .catch((again: unknown) => {
            setReview(null);
            throw again;
          });
        setReview(now);
        setMoved(true);
      }
    });
    arrive();
  }

  const listed = () =>
    (state()?.accounts ?? []).filter(
      (account) => state()?.on || account.state !== "current",
    );

  const asks = (question: "back" | "off") =>
    question === "off" ? text.turnOff : state()?.on ? text.back : text.again;

  // Going back and switching on again both return the previous version.
  const askBack = () => {
    const before = state()?.previous;
    if (!before) return "";
    return state()?.on ? text.askBack(before) : text.askAgain(before);
  };

  const unread = () => {
    const problem = failure();
    return problem && !callMissing(problem.cause) ? problem : null;
  };

  return (
    <Show when={state() || unread()}>
      <section
        class="own-skills"
        aria-labelledby={heading}
        ref={(element) => (section = element)}
      >
        <h4 id={heading} tabindex={-1}>
          {text.title}
        </h4>
        <Show when={unread()}>
          {(problem) => (
            <>
              <div class="core-error" role="alert">
                <p>{text.unread}</p>
                <p>
                  {describeError(problem().cause, false, accountErrorText).text}
                </p>
              </div>
              <div class="account-actions">
                <button
                  type="button"
                  disabled={action.running()}
                  onClick={() => void action.run(load)}
                >
                  {text.retry}
                </button>
              </div>
            </>
          )}
        </Show>
        <Show when={state()}>
          {(known) => (
            <Show
              when={known().available}
              fallback={<p class="muted">{text.unavailable}</p>}
            >
              <Show when={!known().on}>
                <p class="muted">{text.lead}</p>
              </Show>
              <Show when={known().on || known().folder}>
                <p>
                  {known().on
                    ? text.inUse(known().skills, known().rules)
                    : text.off}{" "}
                  <Name text={known().folder ?? ""} />
                </p>
              </Show>
              <Show when={known().folder_state}>
                {(folder) => (
                  <p
                    class={folder() === "same" ? "muted" : "accounts-warning"}
                    data-folder={folder()}
                  >
                    {text.folder[folder()]}
                  </p>
                )}
              </Show>
              <Show
                when={review()}
                fallback={
                  <Show
                    when={asking()}
                    fallback={
                      <div class="account-actions">
                        <Show
                          when={
                            known().on &&
                            known().folder_state !== "same" &&
                            known().folder_state !== "gone"
                          }
                        >
                          <button
                            type="button"
                            class="primary"
                            data-step="review"
                            disabled={action.running()}
                            onClick={() => {
                              opener = "review";
                              void read();
                            }}
                          >
                            {text.review}
                          </button>
                        </Show>
                        <Show when={known().previous}>
                          <button
                            type="button"
                            class="quiet"
                            data-step="back"
                            disabled={action.running()}
                            onClick={() => ask("back")}
                          >
                            {known().on ? text.back : text.again}
                          </button>
                        </Show>
                        <button
                          type="button"
                          class={known().on ? "quiet" : undefined}
                          data-step="choose"
                          disabled={action.running()}
                          onClick={() => void choose()}
                        >
                          {known().folder ? text.chooseOther : text.choose}
                        </button>
                        <Show when={known().on}>
                          <button
                            type="button"
                            class="quiet"
                            data-step="off"
                            disabled={action.running()}
                            onClick={() => ask("off")}
                          >
                            {text.turnOff}
                          </button>
                        </Show>
                      </div>
                    }
                  >
                    {(question) => (
                      <Question
                        label={asks(question())}
                        running={action.running()}
                        onYes={() => void decide({ action: question() })}
                        onCancel={() => {
                          action.clear();
                          setAsking(null);
                          arrive();
                        }}
                      >
                        <p>
                          {question() === "off" ? text.askOff : askBack()}{" "}
                          {text.waits}
                        </p>
                      </Question>
                    )}
                  </Show>
                }
              >
                {(shown) => (
                  <ReviewFolder
                    review={shown()}
                    state={known()}
                    moved={moved()}
                    running={action.running()}
                    onApply={() => void apply()}
                    onCancel={() => {
                      action.clear();
                      setReview(null);
                      arrive();
                    }}
                  />
                )}
              </Show>
              <Show when={action.error()}>
                {(problem) => (
                  <Show
                    when={refusal(problem())}
                    fallback={
                      <ErrorMessage
                        error={problem()}
                        texts={accountErrorText}
                        lineOnly
                        place={answer.place}
                      />
                    }
                  >
                    {(why) => (
                      <div
                        class="core-error press-answer"
                        role="alert"
                        ref={answer.place}
                      >
                        <p>
                          {text.refusedFolder} <Name text={tried()} />{" "}
                          {text.refusedWhy} {text.refused[why()]}
                        </p>
                      </div>
                    )}
                  </Show>
                )}
              </Show>
              <Show when={action.running()}>
                <p class="core-progress" role="status">
                  {text.working}
                </p>
              </Show>
              <Show when={listed().length > 0}>
                <ul class="own-skills-accounts" aria-label={text.accounts}>
                  <For each={listed()} keyed={(account) => account.account_id}>
                    {(account) => (
                      <AccountState
                        account={account()}
                        core={props.core}
                        actions={props.actions}
                        onRetry={() =>
                          send({
                            action: "retry",
                            account_id: account().account_id,
                          })
                        }
                        onRestored={load}
                      />
                    )}
                  </For>
                </ul>
              </Show>
            </Show>
          )}
        </Show>
      </section>
    </Show>
  );
}

const changes = ["added", "changed", "removed"] as const;

function ReviewFolder(props: {
  review: Review;
  state: State;
  moved: boolean;
  running: boolean;
  onApply: () => void;
  onCancel: () => void;
}) {
  const of = (change: Common_OwnSkillsItem["change"]) =>
    props.review.items.filter((item) => item.change === change);
  const same = () => of("same");
  const differs = () => same().length < props.review.items.length;
  // Another folder with the same content is still another folder to follow.
  const other = () =>
    !props.state.on || props.state.folder !== props.review.folder;
  const usable = () =>
    props.review.items.some((item) => item.change !== "removed");
  const labels = () => props.state.accounts.map(({ label }) => label);
  const title = () => (props.state.on ? text.changesTitle : text.reviewTitle);

  return (
    <div
      class="accounts-note own-skills-review"
      role="group"
      tabindex={-1}
      aria-label={title()}
    >
      <h5>{title()}</h5>
      <p>
        <Name text={props.review.folder} />
      </p>
      <Show when={props.moved}>
        <p role="status">{text.moved}</p>
      </Show>
      <Show when={!usable()}>
        <p>{text.nothing}</p>
      </Show>
      <Show when={usable() && !differs()}>
        <p>{text.noChanges}</p>
      </Show>
      <Show when={props.review.left_out.length > 0}>
        <h5>{text.leftOut(props.review.left_out.length)}</h5>
        <ul class="own-skills-items" data-list="left-out">
          <For each={props.review.left_out}>
            {(left) => (
              <li>
                <Name text={left.item} />
                <span class="muted">{text.why[left.why]}</span>
                <Show when={left.detail}>
                  {(detail) => (
                    <span class="muted">
                      {left.why === "credential"
                        ? text.inside
                        : left.why === "same_name"
                          ? text.stays
                          : text.setting}{" "}
                      <Name text={detail()} />
                    </span>
                  )}
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <For each={changes}>
        {(change) => (
          <Show when={of(change).length > 0}>
            <h5>
              {props.state.on || change !== "added"
                ? text.change[change](of(change).length)
                : text.copied(of(change).length)}
            </h5>
            <Items items={of(change)} />
          </Show>
        )}
      </For>
      <Show when={same().length > 0}>
        <details class="accounts-steps">
          <summary>{text.same(same().length)}</summary>
          <Items items={same()} />
        </details>
      </Show>
      <p>{text.never}</p>
      <p>{text.checked}</p>
      <Show when={usable() && (differs() || other())}>
        <p>
          {labels().length > 0 ? text.goesTo(labels()) : text.noAccounts}{" "}
          {text.adopted}
        </p>
        <p>{text.waits}</p>
        <Show when={props.review.needs_download}>
          <p>{text.download}</p>
        </Show>
      </Show>
      <div class="account-actions">
        <Show when={usable() && (differs() || other())}>
          <button
            type="button"
            class="primary"
            disabled={props.running}
            onClick={() => props.onApply()}
          >
            {props.state.on ? text.apply : text.copy}
          </button>
        </Show>
        <button
          type="button"
          class="quiet"
          disabled={props.running}
          onClick={() => props.onCancel()}
        >
          {strings.accounts.cancel}
        </button>
      </div>
    </div>
  );
}

const kinds = ["skill", "rule"] as const;

/** Skills and rules apart. What needs reading comes first in its group: a
    changed item with its files, and what the copy loses. */
function Items(props: { items: readonly Common_OwnSkillsItem[] }) {
  return (
    <For each={kinds}>
      {(kind) => {
        const all = () => props.items.filter((item) => item.kind === kind);
        const noted = () => all().filter(remarked);
        const ordered = () => [
          ...noted(),
          ...all().filter((item) => !remarked(item)),
        ];
        return (
          <Show when={all().length > 0}>
            <div class="own-skills-group" data-kind={kind}>
              <h6>{text.kinds[kind](all().length)}</h6>
              <ListPreview
                count={all().length}
                initial={noted().length + plainNames}
              >
                {(limit, id) => (
                  <ul class="own-skills-items" id={id}>
                    <For each={ordered().slice(0, limit())}>
                      {(item) => <ItemRow item={item} />}
                    </For>
                  </ul>
                )}
              </ListPreview>
            </div>
          </Show>
        );
      }}
    </For>
  );
}

function remarked(item: Common_OwnSkillsItem): boolean {
  return (
    item.change === "changed" ||
    (item.change !== "removed" &&
      (item.only !== null ||
        item.everywhere !== null ||
        item.dropped.length > 0))
  );
}

function ItemRow(props: { item: Common_OwnSkillsItem }) {
  return (
    <li>
      <Name text={props.item.name} />
      <Show when={props.item.change !== "removed"}>
        <Show when={props.item.only}>
          {(client) => (
            <span class="muted">{text.only(clients[client()])}</span>
          )}
        </Show>
        <Show when={props.item.everywhere}>
          {(where) => <span>{text.everywhere[where()]}</span>}
        </Show>
        <Show when={props.item.dropped.length > 0}>
          <span>
            {text.dropped} <Name text={props.item.dropped.join(", ")} />
          </span>
        </Show>
      </Show>
      <For each={props.item.files}>
        {(file) => (
          <span class="muted">
            {text.file[file.change]} <Name text={file.path} />
          </span>
        )}
      </For>
    </li>
  );
}

/** The warning that comes before a decision, read out with its two buttons. */
function Question(props: {
  /** What the yes does; also the button's own text. */
  label: string;
  /** The account it is about, for a screen reader. */
  about?: string;
  running: boolean;
  onYes: () => void;
  onCancel: () => void;
  children: JSX.Element;
}) {
  const warning = createUniqueId();
  return (
    <div
      class="core-confirm"
      role="group"
      aria-label={props.about ? `${props.label}: ${props.about}` : props.label}
      aria-describedby={warning}
      tabindex={-1}
    >
      <div class="own-skills-warning" id={warning}>
        {props.children}
      </div>
      <button type="button" disabled={props.running} onClick={props.onYes}>
        {props.label}
      </button>
      <button
        type="button"
        class="quiet"
        disabled={props.running}
        onClick={props.onCancel}
      >
        {strings.accounts.cancel}
      </button>
    </div>
  );
}

export const restoreErrorText: ErrorTexts = (code, details) =>
  code === "projection_failed"
    ? details.reason === "not_approved"
      ? text.restoreBusy
      : text.failed(null)
    : accountErrorText(code, details);

/** Into the question, back to the button that opened it, or to the row when
    the answer took that away. */
export function arriveIn(row: HTMLElement | undefined) {
  flush();
  if (!row || elsewhere(row)) return;
  const target =
    row.querySelector<HTMLElement>(
      ":scope > .core-confirm, :scope > .account-actions > button",
    ) ?? row;
  target.focus();
}

export function Paths(props: { paths: readonly string[] }) {
  return (
    <For each={props.paths}>
      {(path) => (
        <p class="path">
          <Name text={path} />
        </p>
      )}
    </For>
  );
}

/** What something else changed in the folder of an account, and the way to put
    adehq's copy back. It stands in a row that says why adehq stopped. */
export function PausedCopy(props: {
  accountId: string;
  label: string;
  projection: Common_AccountProjectionState;
  action: Action;
  actions: AccountActions;
  /** Brings the keyboard to the step that stands in the row now. */
  arrive: () => void;
  onRestored?: () => Promise<void>;
}) {
  // The pause the person was asked about. Another one means the files changed
  // again since, and the question names the files as they are now.
  const [asked, setAsked] = createSignal<string | null>(null);

  const refused = () =>
    (props.projection.pause?.targets ?? []).flatMap((target) =>
      target.refused.map((name) => `${target.path}/${name}`),
    );
  // An entry adehq never opens has to go first; the copy cannot replace it.
  const restorable = () =>
    refused().length === 0 ? props.projection.pause : undefined;

  function ask() {
    props.action.clear();
    setAsked(restorable()?.pause_id ?? null);
    props.arrive();
  }

  function cancel() {
    props.action.clear();
    setAsked(null);
    props.arrive();
  }

  async function restore() {
    const pause = restorable();
    if (!pause) return;
    // The answer can take this question away before it is read here.
    const { action, actions, accountId, arrive, onRestored } = props;
    let done = false;
    await action.run(async () => {
      try {
        const { outcome } = await actions.restoreProjection({
          account_id: accountId,
          pause_id: pause.pause_id,
          choice: "restore",
        });
        done = outcome === "resolved";
      } finally {
        await onRestored?.();
      }
    }, "shown");
    if (done) setAsked(null);
    arrive();
  }

  return (
    <Show
      when={asked() === null ? undefined : restorable()}
      fallback={
        <>
          <Paths paths={props.projection.paths} />
          <Show when={refused().length > 0}>
            <span>{text.removeFirst}</span>
            <For each={refused()}>
              {(path) => (
                <span class="path">
                  <Name text={path} />
                </span>
              )}
            </For>
          </Show>
          <Show when={restorable()}>
            <div class="account-actions">
              <button
                type="button"
                aria-label={`${text.restore}: ${props.label}`}
                onClick={ask}
              >
                {text.restore}
              </button>
            </div>
          </Show>
        </>
      }
    >
      {(pause) => (
        <Question
          label={text.restore}
          about={props.label}
          running={props.action.running()}
          onYes={() => void restore()}
          onCancel={cancel}
        >
          <Show when={pause().pause_id !== asked()}>
            <p role="status">{text.askRestoreAgain}</p>
          </Show>
          <p>{text.askRestore(props.label)}</p>
          <Paths paths={props.projection.paths} />
        </Question>
      )}
    </Show>
  );
}

function AccountState(props: {
  account: Common_OwnSkillsAccount;
  core: CoreActions;
  actions: AccountActions;
  onRetry: () => Promise<void>;
  onRestored: () => Promise<void>;
}) {
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  let row: HTMLLIElement | undefined;
  const arrive = () => arriveIn(row);

  async function retry() {
    await action.run(() => props.onRetry(), "shown");
    arrive();
  }

  return (
    <li
      data-state={props.account.state}
      aria-busy={action.running() ? "true" : undefined}
      tabindex={-1}
      ref={(element) => (row = element)}
    >
      <span>
        <Name text={props.account.label} />
        <span class="muted"> · {clients[props.account.client]}</span>
      </span>
      <span class={props.account.state === "current" ? "muted" : undefined}>
        {props.account.state === "failed"
          ? text.failed(props.account.projection.reason)
          : props.account.outside
            ? text.outside(clients[props.account.client])
            : text.state[props.account.state]}
      </span>
      <Show when={props.account.agents.length > 0}>
        <ul class="accounts-ordered">
          <For each={props.account.agents}>
            {(agent) => (
              <li>
                {agent.name ? <Name text={agent.name} /> : text.unnamed}
                <Show when={agent.project}>
                  {(project) => (
                    <span class="muted">
                      {" · "}
                      <Name text={project()} />
                    </span>
                  )}
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={props.account.state === "paused"}>
        <PausedCopy
          accountId={props.account.account_id}
          label={props.account.label}
          projection={props.account.projection}
          action={action}
          actions={props.actions}
          arrive={arrive}
          onRestored={props.onRestored}
        />
      </Show>
      <Show when={props.account.state === "failed"}>
        <div class="account-actions">
          <button
            type="button"
            aria-label={`${text.retry}: ${props.account.label}`}
            disabled={action.running()}
            onClick={() => void retry()}
          >
            {text.retry}
          </button>
        </div>
      </Show>
      <Show when={action.error()}>
        {(problem) => (
          <ErrorMessage
            error={problem()}
            texts={restoreErrorText}
            lineOnly
            place={answer.place}
          />
        )}
      </Show>
    </li>
  );
}
