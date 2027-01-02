// Project «Настройки», «Слияние» (tasks.md 5.6, 9.2): the merge policy as
// plain choices. Who reviews, how many rounds, which checks a merge needs and
// the target branch. Only the owner changes it; each change is saved at once
// and applies to the next check.
import {
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  untrack,
  useContext,
} from "solid-js";
import { ErrorMessage, createAnswerView, useCore } from "../core/parts";
import { BranchPicker, offersProjectBranches } from "../core/BranchPicker";
import { Dropdown } from "../shell/Dropdown";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { settingText } from "../core/settings-registry";
import { createReadPacer } from "../usage/refresh";
import {
  TeamSourceContext,
  type Independence,
  type MergePolicy,
} from "../team/team-source";

const text = strings.overview.settings.merge;

type CiMode = MergePolicy["ci"]["mode"];

const independences: readonly Independence[] = ["vendor", "role", "none"];
const ciModes: readonly CiMode[] = ["required", "all", "none"];
const roundChoices = ["1", "2", "3", "4", "5"] as const;

/** «gate, quick» as the list of names. */
function names(value: string): string[] {
  return [
    ...new Set(
      value
        .split(",")
        .map((name) => name.trim())
        .filter(Boolean),
    ),
  ];
}

/** The named checks of mode `required`; null in the other modes. */
function requiredChecks(policy: MergePolicy): string[] | null {
  return policy.ci.mode === "required" ? policy.ci.checks : null;
}

export function MergePolicySettings(props: {
  projectId: string;
  open: boolean;
}) {
  const source = useContext(TeamSourceContext);
  const core = useCore();
  const client = () => core?.terminalClient();
  const notice = useNotice();
  const titleId = createUniqueId();
  const reviewId = createUniqueId();
  const roundsId = createUniqueId();
  const ciId = createUniqueId();
  const checksId = createUniqueId();
  const checksHintId = createUniqueId();
  const targetId = createUniqueId();
  const [policy, setPolicy] = createSignal<MergePolicy | null | undefined>(
    undefined,
  );
  const [busy, setBusy] = createSignal(false);
  const [targetPreparing, setTargetPreparing] = createSignal(false);
  const locked = () => busy() || targetPreparing();
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  let reads: ReturnType<typeof createReadPacer> | undefined;
  let seen: number | undefined;
  let saves = 0;
  const revision = () => source.policyRevision?.(props.projectId);

  // The page saves all its choices at once. Read anew when the step changes
  // (strictness.md 3): a new target would else bring the old reviewer back.
  createEffect(
    () => (props.open ? props.projectId : undefined),
    (id) => {
      const getPolicy = source.getPolicy?.bind(source);
      if (id === undefined || !getPolicy) return;
      const visit = new AbortController();
      const { signal } = visit;
      const pacer = createReadPacer(0, async (background) => {
        const started = saves;
        try {
          const read = await getPolicy(id, background, signal);
          if (!signal.aborted && started === saves && !untrack(busy))
            setPolicy(read);
        } catch (cause) {
          // Nobody pressed for a later read, and what was read stays.
          if (!signal.aborted && !untrack(policy)) setError({ cause });
        }
      });
      reads = pacer;
      seen = untrack(revision);
      void pacer.poke(false);
      return () => {
        reads = undefined;
        pacer.stop();
        visit.abort();
      };
    },
  );
  createEffect(revision, (value) => {
    if (value === seen) return;
    seen = value;
    void reads?.poke(true);
  });

  const save = async (control: string, change: Partial<MergePolicy>) => {
    const current = policy();
    if (
      !current ||
      !source.setPolicy ||
      busy() ||
      (control !== "target" && targetPreparing())
    )
      return;
    answer.pressed(control);
    saves++;
    setBusy(true);
    setError(null);
    try {
      setPolicy(
        await source.setPolicy(props.projectId, { ...current, ...change }),
      );
      notice.say(text.saved);
    } catch (cause) {
      setError({ cause });
    } finally {
      saves++;
      setBusy(false);
    }
  };

  const refusal = (control?: string) => (
    <Show when={answer.at(control) && error()}>
      {(failure) => (
        <ErrorMessage error={failure().cause} place={answer.place} />
      )}
    </Show>
  );

  return (
    // Shown once the policy is read: a core without the task journal has none.
    <Show when={source.getPolicy && (policy() || error())}>
      <section
        class="settings-section merge-policy"
        aria-labelledby={titleId}
        aria-busy={locked() ? "true" : undefined}
      >
        <h4 id={titleId}>{text.title}</h4>
        <p class="muted settings-intro">
          {settingText("task_policy", "description")}
        </p>
        <Show when={policy()}>
          {(current) => (
            <div class="settings-group">
              <div class="settings-row">
                <span class="settings-row-text">
                  <span id={reviewId}>{text.review}</span>
                  <span class="muted">
                    {text.reviewHint[current().independence]}
                  </span>
                </span>
                <Dropdown<Independence>
                  label={text.review}
                  labelledBy={reviewId}
                  value={current().independence}
                  disabled={locked()}
                  saving={busy()}
                  options={independences.map((value) => ({
                    value,
                    label: text.independence[value],
                    hint: text.reviewHint[value],
                  }))}
                  onChange={(value) =>
                    void save("review", { independence: value })
                  }
                />
              </div>
              {refusal("review")}
              <div class="settings-row">
                <span class="settings-row-text">
                  <span id={roundsId}>{text.rounds}</span>
                  <span class="muted">{text.roundsHint}</span>
                </span>
                <Dropdown<string>
                  label={text.rounds}
                  labelledBy={roundsId}
                  value={String(current().maxRounds)}
                  disabled={locked()}
                  saving={busy()}
                  options={[
                    ...new Set([...roundChoices, String(current().maxRounds)]),
                  ].map((value) => ({
                    value,
                    label: text.roundsValue(Number(value)),
                  }))}
                  onChange={(value) =>
                    void save("rounds", { maxRounds: Number(value) })
                  }
                />
              </div>
              {refusal("rounds")}
              <div class="settings-row">
                <span class="settings-row-text">
                  <span id={ciId}>{text.checks}</span>
                  <span class="muted">{text.ciHint[current().ci.mode]}</span>
                </span>
                <Dropdown<CiMode>
                  label={text.checks}
                  labelledBy={ciId}
                  value={current().ci.mode}
                  disabled={locked()}
                  saving={busy()}
                  options={ciModes.map((value) => ({
                    value,
                    label: text.ci[value],
                  }))}
                  onChange={(mode) =>
                    void save("ci", {
                      ci:
                        mode === "required"
                          ? {
                              mode,
                              checks: requiredChecks(current()) ?? [],
                            }
                          : { mode },
                    })
                  }
                />
              </div>
              {refusal("ci")}
              <Show when={requiredChecks(current())}>
                {(checks) => (
                  <form
                    class="settings-row settings-field"
                    onSubmit={(event) => {
                      event.preventDefault();
                      const field =
                        event.currentTarget.elements.namedItem("checks");
                      if (field instanceof HTMLInputElement)
                        void save("checks", {
                          ci: { mode: "required", checks: names(field.value) },
                        });
                    }}
                  >
                    <span class="settings-row-text">
                      <label for={checksId}>{text.checkNames}</label>
                      <span id={checksHintId} class="muted">
                        {text.checkNamesHint}
                      </span>
                    </span>
                    <span class="settings-field-control">
                      <input
                        id={checksId}
                        name="checks"
                        translate="no"
                        autocomplete="off"
                        aria-describedby={checksHintId}
                        value={checks().join(", ")}
                      />
                      <button
                        type="submit"
                        class="ov-button"
                        disabled={locked()}
                      >
                        {text.save}
                      </button>
                    </span>
                  </form>
                )}
              </Show>
              {refusal("checks")}
              <Show
                when={offersProjectBranches(client())}
                fallback={
                  <form
                    class="settings-row settings-field"
                    onSubmit={(event) => {
                      event.preventDefault();
                      const field =
                        event.currentTarget.elements.namedItem("target");
                      const branch =
                        field instanceof HTMLInputElement
                          ? field.value.trim()
                          : "";
                      if (branch) void save("target", { target: branch });
                    }}
                  >
                    <span class="settings-row-text">
                      <label for={targetId}>{text.target}</label>
                      <span class="muted">{text.targetHint}</span>
                    </span>
                    <span class="settings-field-control">
                      <input
                        id={targetId}
                        name="target"
                        translate="no"
                        autocomplete="off"
                        required
                        value={current().target}
                      />
                      <button
                        type="submit"
                        class="ov-button"
                        disabled={locked()}
                      >
                        {text.save}
                      </button>
                    </span>
                  </form>
                }
              >
                <div class="settings-row settings-field">
                  <span class="settings-row-text">
                    <label for={targetId}>{text.target}</label>
                    <span class="muted">{text.targetHint}</span>
                  </span>
                  <BranchPicker
                    id={targetId}
                    label={text.target}
                    client={client()}
                    projectId={props.projectId}
                    disabled={busy()}
                    local={!current().requiresPushedHandin}
                    value={{
                      name: current().target,
                      remote: current().targetRemote ?? null,
                    }}
                    onPick={({ name, remote }) =>
                      save("target", { target: name, targetRemote: remote })
                    }
                    onBusy={setTargetPreparing}
                  />
                </div>
              </Show>
              {refusal("target")}
            </div>
          )}
        </Show>
        {refusal()}
      </section>
    </Show>
  );
}
