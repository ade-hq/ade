// «Строгость»: how strictly the project's agents work (ADE-694,
// docs/contracts/strictness.md 4). A row whose list sets the step with the
// second press; opened, what the step means, who has not heard of a change,
// and the branches that go by a step of their own.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  untrack,
  useContext,
  type Accessor,
} from "solid-js";
import {
  AddMakerLink,
  ErrorMessage,
  createAnswerView,
  useAway,
  useCore,
} from "../core/parts";
import { BranchPicker, offersProjectBranches } from "../core/BranchPicker";
import type {
  Common_AdapterRole,
  Common_StrictnessPlace,
  Common_Strictness,
  Common_StrictnessStep,
  Common_strictness_get_result,
  Common_Terminal,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { ReviewIcon } from "../shell/icons";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { createReadPacer } from "../usage/refresh";
import { TeamSourceContext } from "../team/team-source";
import { keepFocus } from "../waiting/WaitingRows";
import type { CiReadState } from "./overview-source";
import { RowBlock, noValue } from "./parts";
import {
  branchRefusal,
  describeStep,
  isBranchGone,
  lostPlaces,
  needsMaker,
  projectPlace,
  stepName,
  stepOptions,
  strictnessSummary,
  unreadLine,
  whoChose,
  type StepChoice,
  type StepFacts,
} from "./strictness";
import "./strictness.css";

const text = strings.overview.strictness;
const said = strings.control.waiting.strictness;

const pickerText = text.branchPicker;

/** The project's steps as last read; read again as they change. */
export function createStrictness(
  projectId: Accessor<string>,
  open: Accessor<boolean>,
) {
  const source = useContext(TeamSourceContext).strictness;
  // The row stays while no core answers, with what was read last.
  const offered = createMemo<boolean>(
    (before = false) => source?.offered() ?? before,
  );
  const [shown, setShown] = createSignal<Common_strictness_get_result>();
  const [failed, setFailed] = createSignal(false);
  let reads: ReturnType<typeof createReadPacer> | undefined;
  let seen: number | undefined;
  const revision = () => source?.revision(projectId());
  createEffect(
    () => (open() && source?.offered() ? projectId() : undefined),
    (id) => {
      if (id === undefined || !source) return;
      const pacer = createReadPacer(0, async (background, signal) => {
        try {
          const result = await source.read(id, background, signal);
          if (signal.aborted) return;
          setShown(() => result);
          setFailed(false);
        } catch {
          if (!signal.aborted) setFailed(true);
        }
      });
      reads = pacer;
      seen = untrack(revision);
      void pacer.poke(false);
      return () => {
        reads = undefined;
        pacer.stop();
      };
    },
  );
  createEffect(revision, (value) => {
    if (value === seen) return;
    seen = value;
    void reads?.poke(true);
  });
  return {
    offered,
    shown,
    failed,
    async read() {
      await reads?.press();
    },
    set: (step: Common_StrictnessStep | null, branch?: string) =>
      source
        ? source.set(projectId(), step, branch)
        : Promise.reject(new Error("The source has no steps")),
  };
}

type Strictness = ReturnType<typeof createStrictness>;

/** A branch with a step of its own, or one that waits for its first. */
interface BranchRow {
  branch: string;
  place?: Common_StrictnessPlace;
}

export function StrictnessCard(props: {
  projectId: string;
  strictness: Strictness;
  roles: readonly Common_AdapterRole[];
  terminals: readonly Common_Terminal[];
  /** The project has one agent. */
  alone: boolean;
  ci?: CiReadState;
}) {
  const notice = useNotice();
  const away = useAway();
  const core = useCore();
  const client = () => core?.terminalClient();
  const allId = createUniqueId();
  const fieldId = createUniqueId();
  const hintId = createUniqueId();
  const rowId = createUniqueId();
  const [expanded, setExpanded] = createSignal(false);
  const [adding, setAdding] = createSignal(false);
  /** A branch that was named and has no step yet. */
  const [added, setAdded] = createSignal<string>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  let field: HTMLInputElement | undefined;
  let addButton: HTMLButtonElement | undefined;
  const focusAdd = () => addButton?.focus();
  const openAdd = () => {
    setAdding(true);
    onSettled(() => document.getElementById(fieldId)?.focus());
  };
  const closeAdd = () => {
    setAdding(false);
    onSettled(focusAdd);
  };

  const CancelAdd = () => (
    <button type="button" class="ov-button quiet" onClick={closeAdd}>
      {strings.team.confirm.cancel}
    </button>
  );

  const shown = () => props.strictness.shown();
  const facts = (): StepFacts => ({
    makers: shown()?.makers ?? [],
    alone: props.alone,
  });
  const project = () => {
    const read = shown();
    return read && projectPlace(read)?.strictness;
  };
  const branches = createMemo((): BranchRow[] => {
    const own = (shown()?.places ?? []).flatMap((place) =>
      place.branch === null ? [] : [{ branch: place.branch, place }],
    );
    const name = added();
    return name && !own.some(({ branch }) => branch === name)
      ? [...own, { branch: name }]
      : own;
  });
  /** Who chose the project's step, where the closed line does not say it. */
  const chosenBy = (held: Common_Strictness) => {
    const read = shown();
    return read && strictnessSummary(read, props.alone) !== whoChose(held, true)
      ? whoChose(held)
      : undefined;
  };
  const lost = createMemo(() =>
    lostPlaces(shown() ?? { places: [], makers: [] }, props.alone),
  );
  let lostLines: HTMLDivElement | undefined;
  const noteFocus = keepFocus(
    () => lostLines,
    () => lost().map(({ branch }) => branch ?? ""),
    () => lostLines?.closest("section")?.querySelector("button"),
    ".ov-strictness-lost",
  );
  const blocked = () => {
    const read = shown();
    return read && !lostPlaces(read).length ? needsMaker(facts()) : null;
  };

  /** `control` is where the press was made, so its answer stands there. */
  const save = async (
    control: string,
    step: Common_StrictnessStep | null,
    branch?: string,
  ) => {
    answer.pressed(control);
    setBusy(true);
    setError(null);
    try {
      await props.strictness.set(step, branch);
      await props.strictness.read();
      const named = step
        ? stepName(step)
        : said.asProject(stepName(project()?.step));
      notice.say(
        branch === undefined
          ? text.saidProject(named)
          : `${said.what(branch, named)}.`,
      );
      if (branch !== undefined && added() === branch) setAdded(undefined);
      // The row of the branch has left, and the focus with it.
      if (branch !== undefined && !step) onSettled(focusAdd);
    } catch (cause) {
      if (branch !== undefined && added() !== branch && isBranchGone(cause)) {
        // The reading takes the line of the branch away. The refusal stands
        // only where the line stays.
        await props.strictness.read();
        onSettled(() => {
          if (document.activeElement === document.body) focusAdd();
        });
      }
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };
  const choose = (choice: StepChoice, branch?: string) => {
    if (choice === "") return;
    if (branch === undefined) {
      if (choice !== "project") void save("project", choice);
      return;
    }
    if (choice !== "project") void save(branchControl(branch), choice, branch);
    else if (added() === branch) {
      setError(null);
      setAdded(undefined);
      onSettled(focusAdd);
    } else void save(branchControl(branch), null, branch);
  };
  const addBranch = (name: string) => {
    setAdding(false);
    setError(null);
    if (!branches().some(({ branch }) => branch === name)) setAdded(name);
    onSettled(() => document.getElementById(dropdownId(name))?.focus());
  };
  const add = () => {
    const name = field?.value.trim();
    if (!name || !field) return;
    field.value = "";
    addBranch(name);
  };

  const branchControl = (branch: string) => `branch ${branch}`;
  const lostControl = (branch: string | null) => `lost ${branch ?? ""}`;
  const dropdownId = (branch: string) => `${rowId}-${branch}`;
  const refusal = (control: string, branch: string | null) => (
    <Show when={answer.at(control) && error()}>
      {(failure) => (
        <ErrorMessage
          error={failure().cause}
          place={answer.place}
          texts={branchRefusal(branch, added() === branch)}
        />
      )}
    </Show>
  );
  const unread = () =>
    unreadLine(
      shown()?.unread ?? [],
      props.roles,
      props.alone,
      props.terminals,
    );

  const projectPicker = (label: string, id?: string) => (
    <Dropdown<StepChoice>
      class="ov-strictness-steps"
      id={id}
      label={label}
      value={project()?.step ?? ""}
      options={stepOptions(project()?.step, facts())}
      disabled={away()}
      busy={busy()}
      onChange={(choice) => choose(choice)}
      note={
        needsMaker(facts())
          ? () => (
              <p class="ov-strictness-note">
                <AddMakerLink />
              </p>
            )
          : undefined
      }
    />
  );
  const checks = (held: Common_Strictness) => {
    const copy = pickerText;
    if (props.alone) return copy.alone;
    const { step, own } = held;
    const review = step !== "draft" && own?.review !== "none";
    const ci = step !== "draft" && step !== "fast" && own?.ci !== "skip";
    let merge = copy.team;
    if (!review && !ci) merge = copy.draft;
    else if (!ci) merge = copy.fast;
    else if (!review) merge = copy.ci;
    return `${merge} ${copy.instructions}`;
  };

  return (
    <RowBlock
      area="strictness"
      icon={<ReviewIcon />}
      title={text.title}
      summary={(() => {
        const read = shown();
        return read ? strictnessSummary(read, props.alone) : noValue;
      })()}
      expanded={expanded()}
      onToggle={() => {
        if (expanded()) setAdding(false);
        setExpanded(!expanded());
      }}
      end={<Show when={shown()}>{projectPicker(text.title)}</Show>}
      outside={
        <>
          {/* Over an older reading too: it can be out of date. While the core
              is away the opened row says that. */}
          <Show when={props.strictness.failed() && !(shown() && away())}>
            <p class="ov-strictness-outside" role="alert">
              {text.readFailed}{" "}
              <button
                type="button"
                class="ov-button quiet"
                onClick={() => void props.strictness.read()}
              >
                {strings.overview.retry}
              </button>
            </p>
          </Show>
          <div
            class="ov-strictness-lost-lines"
            ref={(element) => (lostLines = element)}
            onFocusIn={noteFocus}
            // Safari gives a pressed button no focus.
            onClick={noteFocus}
          >
            <For each={lost()} keyed={({ branch }) => branch}>
              {(place) => (
                <>
                  <div class="ov-strictness-outside ov-strictness-lost">
                    <p>
                      <Show when={place().branch}>
                        {(branch) =>
                          `${said.what(branch(), stepName(place().strictness.step))}. `
                        }
                      </Show>
                      {text.lost}
                    </p>
                    <p class="ov-strictness-actions">
                      <button
                        type="button"
                        class="ov-button"
                        disabled={away()}
                        aria-disabled={busy() ? "true" : undefined}
                        onClick={() => {
                          const { branch } = place();
                          if (!busy())
                            void save(
                              lostControl(branch),
                              "usual",
                              branch ?? undefined,
                            );
                        }}
                      >
                        {text.setUsual}
                      </button>
                      <AddMakerLink />
                    </p>
                  </div>
                  {refusal(lostControl(place().branch), place().branch)}
                </>
              )}
            </For>
          </div>
          {refusal("project", null)}
        </>
      }
    >
      <Show when={shown()}>
        <Show when={away()}>
          <p class="muted">{text.away}</p>
        </Show>
        <section class="ov-strictness-branches" aria-label={text.branches}>
          <div class="settings-row">
            <label class="settings-row-text" for={allId}>
              {pickerText.all}
            </label>
            {projectPicker(pickerText.all, allId)}
          </div>
          <For each={branches()} keyed={(row) => row.branch}>
            {(row) => (
              <>
                <div class="settings-row">
                  <span class="settings-row-text">
                    <span
                      class="ov-strictness-branch"
                      id={`${dropdownId(row().branch)}-name`}
                      translate="no"
                    >
                      {row().branch}
                    </span>
                    <Show
                      when={(() => {
                        const place = row().place;
                        return place && whoChose(place.strictness);
                      })()}
                    >
                      {(who) => <span class="muted">{who()}</span>}
                    </Show>
                    <Show when={row().place?.strictness}>
                      {(held) => <span class="muted">{checks(held())}</span>}
                    </Show>
                  </span>
                  <Dropdown<StepChoice>
                    class="ov-strictness-steps"
                    id={dropdownId(row().branch)}
                    label={text.title}
                    labelledBy={`${dropdownId(row().branch)}-name`}
                    value={row().place?.strictness.step ?? ""}
                    options={stepOptions(
                      row().place?.strictness.step,
                      facts(),
                      { step: project()?.step },
                    )}
                    disabled={away()}
                    busy={busy()}
                    onChange={(choice) => choose(choice, row().branch)}
                  />
                  <button
                    type="button"
                    class="ov-button quiet"
                    aria-label={`${pickerText.remove}: ${row().branch}`}
                    disabled={away() || busy()}
                    onClick={() => choose("project", row().branch)}
                  >
                    {pickerText.remove}
                  </button>
                </div>
                {refusal(branchControl(row().branch), row().branch)}
              </>
            )}
          </For>
          <Show
            when={adding()}
            fallback={
              <button
                type="button"
                class="ov-button quiet"
                ref={(element) => (addButton = element)}
                disabled={busy() || away()}
                onClick={openAdd}
              >
                {pickerText.add}
              </button>
            }
          >
            <div
              class="ov-strictness-add"
              onKeyDown={(event) => {
                if (
                  event.key !== "Escape" ||
                  event.defaultPrevented ||
                  event.isComposing
                )
                  return;
                event.preventDefault();
                event.stopPropagation();
                closeAdd();
              }}
            >
              <Show
                when={offersProjectBranches(client())}
                fallback={
                  <form
                    class="settings-row settings-field"
                    onSubmit={(event) => {
                      event.preventDefault();
                      add();
                    }}
                  >
                    <span class="settings-row-text">
                      <label for={fieldId}>{text.addLabel}</label>
                      <span id={hintId} class="muted">
                        {text.addHint}
                      </span>
                    </span>
                    <span class="settings-field-control">
                      <input
                        id={fieldId}
                        ref={(element) => (field = element)}
                        translate="no"
                        autocomplete="off"
                        autocapitalize="none"
                        spellcheck={false}
                        aria-describedby={hintId}
                      />
                      <span class="ov-strictness-actions">
                        <button
                          type="submit"
                          class="ov-button"
                          disabled={busy() || away()}
                        >
                          {text.add}
                        </button>
                        <CancelAdd />
                      </span>
                    </span>
                  </form>
                }
              >
                <div class="settings-row settings-field">
                  <span class="settings-row-text">
                    <label for={fieldId}>{text.addLabel}</label>
                    <span id={hintId} class="muted">
                      {text.addHint}
                    </span>
                  </span>
                  <span class="settings-field-control">
                    <BranchPicker
                      id={fieldId}
                      label={text.addLabel}
                      describedBy={hintId}
                      client={client()}
                      projectId={props.projectId}
                      disabled={busy() || away()}
                      onPick={(branch) => addBranch(branch.name)}
                    />
                    <CancelAdd />
                  </span>
                </div>
              </Show>
            </div>
          </Show>
        </section>
        <Show when={project()} fallback={<p>{text.notChosenText}</p>}>
          {(held) => (
            <>
              <p>{describeStep(held().step, facts(), "long")}</p>
              <p class="muted">{checks(held())}</p>
              <Show when={chosenBy(held())}>
                {(who) => <p class="muted">{who()}</p>}
              </Show>
              <Show
                when={
                  held().step === "careful" &&
                  !props.alone &&
                  (props.ci === "connect_github" || props.ci === "not_github")
                }
              >
                <p class="muted">{text.noCi}</p>
              </Show>
            </>
          )}
        </Show>
        <Show when={unread()}>{(line) => <p>{line()}</p>}</Show>
        {/* The list skips a step that cannot be chosen, for the keyboard and a
            screen reader too, so its reason and its way out stand here. */}
        <Show when={blocked()}>
          {(why) => (
            <p class="muted">
              {text.blocked(stepName("careful"), why().replace("\n", " "))}{" "}
              <AddMakerLink />
            </p>
          )}
        </Show>
      </Show>
    </RowBlock>
  );
}
