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
} from "solid-js";
import { ErrorMessage, createAction } from "../core/parts";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type {
  Common_OwnSkillsAccount,
  Common_OwnSkillsItem,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { accountErrorText } from "./errors";
import { pickFolder } from "./folderPicker";

const text = strings.accounts.own;
const clients = strings.accounts.clients;
type State = Result<"account.own_skills.get">;
type Review = Result<"account.own_skills.preview">;

/** A name or a path that breaks after its own separators and not inside a word. */
function Name(props: { text: string }) {
  return (
    <span class="own-skills-name" translate="no">
      <For each={props.text.match(/[^-_./\\]*[-_./\\]+|[^-_./\\]+/g)}>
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
}) {
  const heading = createUniqueId();
  const action = createAction(props.core);
  const [state, setState] = createSignal<State | null>(null);
  const [failure, setFailure] = createSignal<{ cause: unknown } | null>(null);
  const [review, setReview] = createSignal<Review | null>(null);
  const [moved, setMoved] = createSignal(false);
  const [asking, setAsking] = createSignal<"back" | "off" | null>(null);

  // An answer that a later question or decision has overtaken is dropped.
  let latest = 0;
  async function load() {
    const mine = ++latest;
    try {
      const found = await props.actions.ownSkills();
      if (mine !== latest) return;
      setState(found);
      setFailure(null);
    } catch (cause) {
      if (mine === latest) setFailure({ cause });
    }
  }
  createEffect(
    () => props.actions.ownSkillsRevision(),
    () => {
      void load();
    },
  );

  async function read(folder?: string) {
    setAsking(null);
    setMoved(false);
    setReview(null);
    await action.run(async () => {
      setReview(await props.actions.previewOwnSkills(folder ? { folder } : {}));
    });
  }

  async function choose() {
    let folder: string | null = null;
    if (
      await action.run(async () => {
        folder = await pickFolder(text.dialog);
      })
    )
      if (folder) await read(folder);
  }

  async function decide(args: Args<"account.own_skills.set">) {
    await action.run(async () => {
      latest += 1;
      setState(await props.actions.setOwnSkills(args));
      setReview(null);
      setMoved(false);
      setAsking(null);
    });
  }

  // The folder changed between the look and the yes: the person looks again.
  async function apply() {
    const shown = review();
    if (!shown) return;
    await action.run(async () => {
      try {
        latest += 1;
        setState(
          await props.actions.setOwnSkills({
            action: "apply",
            folder: shown.folder,
            hash: shown.hash,
          }),
        );
        setReview(null);
        setMoved(false);
      } catch (cause) {
        if (conflictState(cause) !== "own_skills_changed") throw cause;
        setReview(
          await props.actions.previewOwnSkills({ folder: shown.folder }),
        );
        setMoved(true);
      }
    });
  }

  const changedAccounts = () =>
    (state()?.accounts ?? []).filter(({ state }) => state === "paused");
  // An entry adehq never opens has to go first; the copy cannot replace it.
  const restorable = () =>
    changedAccounts().filter(
      ({ projection }) =>
        projection.pause &&
        projection.pause.targets.every(({ refused }) => !refused.length),
    );
  async function restore() {
    await action.run(async () => {
      for (const { account_id, projection } of restorable())
        if (projection.pause)
          await props.actions.restoreProjection({
            account_id,
            pause_id: projection.pause.pause_id,
            choice: "restore",
          });
      await load();
    });
  }

  const listed = () =>
    (state()?.accounts ?? []).filter(
      (account) => state()?.on || account.state !== "current",
    );

  const unread = () => {
    const problem = failure();
    return problem && !callMissing(problem.cause) ? problem : null;
  };

  return (
    <Show when={state() || unread()}>
      <section class="own-skills" aria-labelledby={heading}>
        <h4 id={heading}>{text.title}</h4>
        <Show when={unread()}>
          {(problem) => (
            <>
              <ErrorMessage
                error={problem().cause}
                texts={accountErrorText}
                lineOnly
              />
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
              <Show when={action.error()}>
                {(problem) => (
                  <ErrorMessage
                    error={problem()}
                    texts={accountErrorText}
                    lineOnly
                  />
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
                            disabled={action.running()}
                            onClick={() => void read()}
                          >
                            {text.review}
                          </button>
                        </Show>
                        <Show when={known().can_go_back}>
                          <button
                            type="button"
                            class="quiet"
                            disabled={action.running()}
                            onClick={() => {
                              action.clear();
                              setAsking("back");
                            }}
                          >
                            {known().on ? text.back : text.again}
                          </button>
                        </Show>
                        <button
                          type="button"
                          class={known().on ? "quiet" : undefined}
                          disabled={action.running()}
                          onClick={() => void choose()}
                        >
                          {known().folder ? text.chooseOther : text.choose}
                        </button>
                        <Show when={known().on}>
                          <button
                            type="button"
                            class="quiet"
                            disabled={action.running()}
                            onClick={() => {
                              action.clear();
                              setAsking("off");
                            }}
                          >
                            {text.turnOff}
                          </button>
                        </Show>
                      </div>
                    }
                  >
                    {(question) => (
                      <div
                        class="core-confirm"
                        role="group"
                        aria-label={
                          question() === "off"
                            ? text.turnOff
                            : known().on
                              ? text.back
                              : text.again
                        }
                      >
                        <p>
                          {question() === "off"
                            ? text.askOff
                            : known().on
                              ? text.askBack
                              : text.askAgain}{" "}
                          {text.waits}
                        </p>
                        <button
                          type="button"
                          disabled={action.running()}
                          onClick={() => void decide({ action: question() })}
                        >
                          {question() === "off"
                            ? text.turnOff
                            : known().on
                              ? text.back
                              : text.again}
                        </button>
                        <button
                          type="button"
                          class="quiet"
                          onClick={() => setAsking(null)}
                        >
                          {strings.accounts.cancel}
                        </button>
                      </div>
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
                    }}
                  />
                )}
              </Show>
              <Show when={action.running()}>
                <p class="core-progress" role="status">
                  {text.working}
                </p>
              </Show>
              <Show when={listed().length > 0}>
                <ul class="own-skills-accounts" aria-label={text.accounts}>
                  <For each={listed()}>
                    {(account) => <AccountState account={account} />}
                  </For>
                </ul>
              </Show>
              <Show when={restorable().length > 0}>
                <div class="account-actions">
                  <button
                    type="button"
                    disabled={action.running()}
                    onClick={() => void restore()}
                  >
                    {text.restore}
                  </button>
                </div>
              </Show>
              <Show
                when={known().accounts.some(({ state }) => state === "failed")}
              >
                <div class="account-actions">
                  <button
                    type="button"
                    disabled={action.running()}
                    onClick={() => void decide({ action: "retry" })}
                  >
                    {text.retry}
                  </button>
                </div>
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

  return (
    <div
      class="accounts-note own-skills-review"
      role="group"
      aria-label={text.reviewTitle}
    >
      <h5>
        {text.reviewTitle} <Name text={props.review.folder} />
      </h5>
      <Show when={props.moved}>
        <p role="status">{text.moved}</p>
      </Show>
      <Show when={!usable()}>
        <p>{text.nothing}</p>
      </Show>
      <Show when={usable() && !differs()}>
        <p>{text.noChanges}</p>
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
                      {left.why === "credential" ? text.inside : text.setting}{" "}
                      <Name text={detail()} />
                    </span>
                  )}
                </Show>
              </li>
            )}
          </For>
        </ul>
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

function Items(props: { items: readonly Common_OwnSkillsItem[] }) {
  return (
    <ul class="own-skills-items">
      <For each={props.items}>
        {(item) => (
          <li>
            <Name text={item.name} />
            <span class="muted">{text.kind[item.kind]}</span>
            <Show when={item.change !== "removed"}>
              <Show when={item.only}>
                {(client) => (
                  <span class="muted">{text.only(clients[client()])}</span>
                )}
              </Show>
              <Show when={item.everywhere}>
                {(where) => <span>{text.everywhere[where()]}</span>}
              </Show>
              <Show when={item.dropped.length > 0}>
                <span>
                  {text.dropped} <Name text={item.dropped.join(", ")} />
                </span>
              </Show>
            </Show>
            <For each={item.files}>
              {(file) => (
                <span class="muted">
                  {text.file[file.change]} <Name text={file.path} />
                </span>
              )}
            </For>
          </li>
        )}
      </For>
    </ul>
  );
}

function AccountState(props: { account: Common_OwnSkillsAccount }) {
  const refused = () =>
    (props.account.projection.pause?.targets ?? []).flatMap((target) =>
      target.refused.map((name) => `${target.path}/${name}`),
    );
  return (
    <li data-state={props.account.state}>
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
        <For each={props.account.projection.paths}>
          {(path) => (
            <span class="path">
              <Name text={path} />
            </span>
          )}
        </For>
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
      </Show>
    </li>
  );
}
