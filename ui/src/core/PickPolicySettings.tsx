import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onSettled,
} from "solid-js";
import defaultPolicy from "../../../crates/ade-core/src/pick/default-policy.json";
import type { CoreActions } from "../data/projects-source";
import { CoreError, prepareOperation } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type { Pick_hold, Pick_revision } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { createPress } from "../shell/press";
import { language, strings } from "../strings";
import { ErrorMessage, createAction } from "./parts";
import {
  PickRuleForm,
  isPolicyObject,
  type Policy,
  type RuleIssue,
} from "./PickRuleForm";
import { pickPolicySetting, settingText } from "./settings-registry";
import "./pick-policy.css";

const text = strings.core.pickPolicy;

type OwnerConnection = ReturnType<CoreActions["terminalClient"]>;
type HoldArgs = Args<"pick.hold.set">;
type PolicySnapshot = {
  revision: Pick_revision;
  policy: Policy;
  diagnostic?: CoreError;
};

function requiredClient(client: OwnerConnection) {
  if (client?.welcome.principal.kind !== "owner")
    throw new Error(text.disconnected);
  return client;
}

function asRevision(value: unknown): Pick_revision | undefined {
  if (!value || typeof value !== "object") return;
  if (
    "policy" in value &&
    typeof value.policy === "string" &&
    "engine" in value &&
    typeof value.engine === "number"
  )
    return { policy: value.policy, engine: value.engine };
}

function parsePolicy(draft: string): Policy {
  let policy: unknown;
  try {
    policy = JSON.parse(draft);
  } catch {
    throw new Error(text.invalidJson);
  }
  if (!isPolicyObject(policy)) throw new Error(text.objectRequired);
  if (new TextEncoder().encode(JSON.stringify(policy)).byteLength > 256 * 1024)
    throw new Error(text.tooLarge);

  // JSON.parse keeps only the final value of duplicate keys. Check the source
  // before the IPC client serializes it and the core loses that information.
  const fields: (Set<string> | null)[] = [];
  for (const match of draft.matchAll(/"(?:[^"\\]|\\.)*"\s*:?|[{}[\]]/gs)) {
    const token = match[0];
    if (token === "{") fields.push(new Set());
    else if (token === "[") fields.push(null);
    else if (token === "}" || token === "]") fields.pop();
    else if (token.endsWith(":")) {
      const key = JSON.parse(token.slice(0, -1)) as string;
      const object = fields.at(-1);
      if (object?.has(key)) throw new Error(text.duplicateKey(key));
      object?.add(key);
    }
  }
  return policy;
}

function sameValue(left: unknown, right: unknown): boolean {
  if (left === right) return true;
  if (Array.isArray(left) && Array.isArray(right))
    return (
      left.length === right.length &&
      left.every((value: unknown, index) => sameValue(value, right[index]))
    );
  if (!isPolicyObject(left) || !isPolicyObject(right)) return false;
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every(
      (key) => Object.hasOwn(right, key) && sameValue(left[key], right[key]),
    )
  );
}

function mergePolicy(base: Policy, draft: Policy, latest: Policy) {
  const overlaps: string[] = [];

  function mergeObject(
    base: Policy,
    draft: Policy,
    latest: Policy,
    path: string,
  ): Policy {
    const keys = new Set([
      ...Object.keys(latest),
      ...Object.keys(draft),
      ...Object.keys(base),
    ]);
    const fields: [string, unknown][] = [];
    for (const key of keys) {
      const before = Object.hasOwn(base, key) ? base[key] : undefined;
      const ours = Object.hasOwn(draft, key) ? draft[key] : undefined;
      const theirs = Object.hasOwn(latest, key) ? latest[key] : undefined;
      const field = `${path}/${key.replaceAll("~", "~0").replaceAll("/", "~1")}`;
      let value = ours;
      if (sameValue(ours, before)) value = theirs;
      else if (!sameValue(theirs, before) && !sameValue(ours, theirs)) {
        // Order is meaningful in a policy array. Keep the draft array intact
        // and ask the owner to review any edits on both sides.
        if (
          isPolicyObject(ours) &&
          isPolicyObject(theirs) &&
          (before === undefined || isPolicyObject(before))
        )
          value = mergeObject(before ?? {}, ours, theirs, field);
        else overlaps.push(field);
      }
      if (value !== undefined) fields.push([key, value]);
    }
    return Object.fromEntries(fields);
  }

  return { policy: mergeObject(base, draft, latest, ""), overlaps };
}

async function readPolicy(
  client: ReturnType<typeof requiredClient>,
): Promise<PolicySnapshot> {
  try {
    return await client.request("pick.policy.get", {});
  } catch (error) {
    if (error instanceof CoreError && error.code === "invalid_pick_policy") {
      const revision = asRevision(error.payload.details.revision);
      if (revision)
        return { revision, policy: defaultPolicy, diagnostic: error };
    }
    throw error;
  }
}

function reasonLabel(reason: string) {
  return Object.hasOwn(text.reasons, reason)
    ? text.reasons[reason as keyof typeof text.reasons]
    : text.invalidValue;
}

function ruleIssue(error: unknown): RuleIssue | undefined {
  if (!(error instanceof CoreError) || error.code !== "invalid_pick_policy")
    return;
  const { pointer, reason } = error.payload.details;
  if (typeof pointer !== "string" || typeof reason !== "string") return;
  const match = /^\/kinds\/([^/]+)(?:\/(\d+)(?:\/([^/]+))?)?(?:\/|$)/.exec(
    pointer,
  );
  const kind = match?.[1];
  if (match && kind && Object.hasOwn(text.kinds, kind)) {
    return {
      kind,
      index: match[2] === undefined ? undefined : Number(match[2]),
      field: match[3],
      message: reasonLabel(reason),
    };
  }
}

function PickError(props: { error: unknown }) {
  const error = props.error;
  if (error instanceof CoreError) {
    const { pointer, reason } = error.payload.details;
    if (typeof reason === "string") {
      return (
        <p class="core-error" role="alert">
          {text.diagnostic(
            typeof pointer === "string" && pointer ? pointer : "/",
            reasonLabel(reason),
          )}
        </p>
      );
    }
    return <ErrorMessage error={error} plain />;
  }
  return (
    <p class="core-error" role="alert">
      {error instanceof Error ? error.message : text.requestFailed}
    </p>
  );
}

type Press = ReturnType<typeof createPress>;

function PolicyEditor(props: { core: CoreActions; press: Press }) {
  const action = createAction(props.core);
  const { hold } = props.press;
  const [draft, setDraft] = createSignal("");
  const [base, setBase] = createSignal<PolicySnapshot>();
  const [loadFailure, setLoadError] = createSignal<{ cause: unknown }>();
  const [collision, setConflict] = createSignal<{ latest?: PolicySnapshot }>();
  const [overlaps, setReview] = createSignal<string[]>([]);
  const [discarding, setDiscarding] = createSignal(false);
  const [savedNow, setSaved] = createSignal(false);
  // The core's answers stand over the buttons.
  const loadError = hold(loadFailure);
  const conflict = hold(collision);
  const review = hold(overlaps);
  const saved = hold(savedNow);
  const actionError = hold(action.error);
  const working = hold(action.running);
  const [advanced, setAdvanced] = createSignal(false);
  const [manualEditorId, setManualEditorId] = createSignal<string>();
  // Event handlers need the current editor before Solid flushes the view.
  let activeManualEditorId: string | undefined;
  const parsed = createMemo(() => {
    try {
      return parsePolicy(draft());
    } catch {
      return undefined;
    }
  });
  const issue = createMemo(() => ruleIssue(actionError()));
  const locked = () => action.running() || discarding();
  const manualEditing = () => !!manualEditorId() || !!activeManualEditorId;
  const blocked = () => locked() || manualEditing();
  const manualEditor = {
    activeId: manualEditorId,
    open(id: string) {
      if (blocked() || advanced()) return false;
      activeManualEditorId = id;
      setManualEditorId(id);
      return true;
    },
    close(id: string) {
      if (activeManualEditorId !== id) return;
      activeManualEditorId = undefined;
      setManualEditorId(undefined);
    },
  };
  function edit(document: string) {
    // Apply releases the editor and updates the draft in the same turn.
    if (locked() || activeManualEditorId) return;
    setSaved(false);
    action.clear();
    setDraft(document);
  }
  const diagnostic = () =>
    conflict() ? conflict()?.latest?.diagnostic : base()?.diagnostic;
  const comparison = () => {
    const latest = conflict()?.latest ?? (review().length ? base() : undefined);
    if (!latest?.diagnostic) return latest;
  };
  const formatted = (policy: Policy) => JSON.stringify(policy, null, 2);
  const changed = () => {
    const current = base();
    return current !== undefined && draft() !== formatted(current.policy);
  };
  const unchanged = () => !!base() && !base()?.diagnostic && !changed();

  createEffect(
    () => loadError() ?? diagnostic() ?? conflict(),
    (issue) => {
      if (issue && !manualEditing()) setAdvanced(true);
    },
  );

  async function loadPolicy(client = props.core.terminalClient()) {
    setLoadError(undefined);
    try {
      return await readPolicy(requiredClient(client));
    } catch (cause) {
      setLoadError({ cause });
    }
  }

  function load() {
    if (manualEditing() || action.running()) return;
    setDiscarding(false);
    return action.run(async () => {
      const current = await loadPolicy();
      if (!current) return;
      setBase(current);
      setDraft(formatted(current.policy));
      setSaved(false);
      setConflict(undefined);
      setReview([]);
    });
  }

  onSettled(() => {
    void load();
  });

  function loadLatest() {
    if (blocked()) return;
    void action.run(async () => {
      const latest = await loadPolicy();
      if (latest) setConflict({ latest });
    });
  }

  function rebase() {
    const initial = base();
    const latest = conflict()?.latest;
    if (!initial || !latest || blocked()) return;
    void action.run(async () => {
      const policy = parsePolicy(draft());
      if (latest.diagnostic) {
        setReview([]);
      } else {
        const merged = mergePolicy(initial.policy, policy, latest.policy);
        setDraft(formatted(merged.policy));
        setReview(merged.overlaps);
      }
      setBase(latest);
      setConflict(undefined);
    });
  }

  function save(event: SubmitEvent) {
    event.preventDefault();
    const initial = base();
    if (!initial || conflict() || blocked()) return;
    void action.run(async (track) => {
      const policy = parsePolicy(draft());
      const client = requiredClient(props.core.terminalClient());
      const operation = prepareOperation("pick.policy.replace", {
        policy,
        expected_revision: initial.revision,
      });
      track(operation.opId);
      try {
        const { revision } = await operation.attempt(client);
        const stored = await readPolicy(client).catch(() => undefined);
        const current =
          stored?.revision.policy === revision.policy &&
          stored.revision.engine === revision.engine &&
          !stored.diagnostic
            ? stored
            : { revision, policy };
        setBase(current);
        setDraft(formatted(current.policy));
        setReview([]);
        setSaved(true);
      } catch (error) {
        if (!(error instanceof CoreError) || error.code !== "conflict")
          throw error;
        setConflict({});
        setSaved(false);
        setReview([]);
        const latest = await loadPolicy(client);
        if (latest) setConflict({ latest });
      }
    });
  }

  const form = (
    <form
      class="core-form pick-form"
      novalidate
      onPointerDown={props.press.begin}
      onSubmit={save}
    >
      <Show when={conflict()}>
        <p class="pick-conflict" role="status" id="pick-policy-conflict">
          {text.conflict}
        </p>
      </Show>
      <div hidden={advanced()}>
        <Show when={base()}>
          <Show when={parsed()} fallback={<p class="muted">{text.editJson}</p>}>
            {(policy) => (
              <PickRuleForm
                policy={policy()}
                accounts={props.core.accounts}
                disabled={locked()}
                manualEditor={manualEditor}
                issue={issue()}
                hold={hold}
                onChange={(next) => edit(formatted(next))}
              />
            )}
          </Show>
        </Show>
      </div>
      <Show when={loadError()} keyed>
        {(problem) => (
          <div>
            <p>{text.loadFailed}</p>
            <PickError error={problem.cause} />
          </div>
        )}
      </Show>
      <Show when={diagnostic()} keyed>
        {(problem) => (
          <div>
            <p>{conflict() ? text.currentInvalid : text.repairHint}</p>
            <PickError error={problem} />
          </div>
        )}
      </Show>
      <details
        class="pick-policy-advanced"
        open={advanced()}
        onToggle={(event) => {
          if (manualEditing()) {
            event.currentTarget.open = false;
            return;
          }
          setAdvanced(event.currentTarget.open);
        }}
      >
        <summary
          aria-disabled={manualEditorId() ? "true" : undefined}
          onClick={(event) => {
            if (manualEditing()) event.preventDefault();
          }}
        >
          {text.advanced}
        </summary>
        <div>
          <Show when={base()}>
            <p class="muted">{text.returnToForm}</p>
            <p class="muted">{text.jsonOnly}</p>
            <div
              class="pick-policy-documents"
              data-comparing={comparison() ? "" : undefined}
            >
              <div>
                <label for="pick-policy-document">{text.document}</label>
                <textarea
                  id="pick-policy-document"
                  class="core-textarea pick-document"
                  rows={8}
                  wrap="off"
                  spellcheck={false}
                  autocomplete="off"
                  translate="no"
                  value={draft()}
                  readonly={blocked()}
                  onInput={(event) => edit(event.currentTarget.value)}
                />
              </div>
              <Show when={comparison()}>
                {(latest) => (
                  <div>
                    <label for="pick-current-document">
                      {text.currentPolicy}
                    </label>
                    <textarea
                      id="pick-current-document"
                      class="core-textarea pick-document"
                      rows={8}
                      wrap="off"
                      translate="no"
                      readonly
                      value={formatted(latest().policy)}
                    />
                  </div>
                )}
              </Show>
            </div>
          </Show>
        </div>
      </details>
      <Show when={conflict()?.latest}>
        {(latest) => (
          <p class="muted">
            {latest().diagnostic ? text.rebaseRepair : text.rebaseHelp}
          </p>
        )}
      </Show>
      <Show when={review().length}>
        <div class="pick-rebase-review" role="status">
          <p>{text.reviewOverlap}</p>
          <ul>
            <For each={review()}>
              {(path) => (
                <li>
                  <code>{path}</code>
                </li>
              )}
            </For>
          </ul>
        </div>
      </Show>
      <Show when={advanced() || !parsed() || !issue()}>
        <Show when={actionError()} keyed>
          {(error) => <PickError error={error} />}
        </Show>
      </Show>
      <Show when={working() || (saved() && !manualEditorId())}>
        <p class="muted" role="status" id="pick-policy-status">
          {working() ? text.working : text.saved}
        </p>
      </Show>
      <Show when={unchanged() && !conflict() && !working() && !discarding()}>
        <p class="muted" id="pick-policy-unchanged">
          {text.unchanged}
        </p>
      </Show>
      <Show
        when={discarding()}
        fallback={
          <div class="core-form-actions">
            <Show when={base()}>
              <button
                class="primary"
                type="submit"
                disabled={blocked() || !!conflict() || unchanged()}
                aria-describedby={
                  manualEditorId() ??
                  (working()
                    ? "pick-policy-status"
                    : conflict()
                      ? "pick-policy-conflict"
                      : unchanged()
                        ? "pick-policy-unchanged"
                        : undefined)
                }
              >
                {base()?.diagnostic ? text.repair : text.save}
              </button>
            </Show>
            <Show when={conflict()}>
              <Show
                when={conflict()?.latest}
                fallback={
                  <button
                    type="button"
                    disabled={blocked()}
                    onClick={loadLatest}
                  >
                    {text.loadLatest}
                  </button>
                }
              >
                <button type="button" disabled={blocked()} onClick={rebase}>
                  {text.rebase}
                </button>
              </Show>
            </Show>
            <button
              class="quiet"
              type="button"
              disabled={blocked()}
              onClick={() => {
                if (blocked()) return;
                if (changed() || conflict()) setDiscarding(true);
                else void load();
              }}
            >
              {changed() || conflict() ? text.discard : text.reload}
            </button>
          </div>
        }
      >
        <div class="core-confirm" role="group" aria-label={text.discard}>
          <p>{text.discardPrompt}</p>
          <button class="danger" type="button" onClick={() => void load()}>
            {text.confirmDiscard}
          </button>
          <button
            class="quiet"
            type="button"
            onClick={() => setDiscarding(false)}
          >
            {text.keepDraft}
          </button>
        </div>
      </Show>
    </form>
  );

  return form;
}

type HoldImpact = { token: string; projects: string[]; outside: number };

function readImpact(error: unknown): HoldImpact | undefined {
  if (!(error instanceof CoreError) || error.code !== "hold_last_room") return;
  const { confirm_impact, plans, outside_scope_count } = error.payload.details;
  if (typeof confirm_impact !== "string" || !Array.isArray(plans)) return;
  const projects = plans.flatMap((plan: unknown) =>
    plan &&
    typeof plan === "object" &&
    "project_id" in plan &&
    typeof plan.project_id === "string"
      ? [plan.project_id]
      : [],
  );
  if (
    projects.length !== plans.length ||
    typeof outside_scope_count !== "number"
  )
    return;
  return { token: confirm_impact, projects, outside: outside_scope_count };
}

function expiryLabel(until: string): string {
  return new Intl.DateTimeFormat(language(), {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(new Date(until));
}

function parseLocalExpiry(value: string): Date | undefined {
  const localized = language() === "ru";
  const match = (
    localized
      ? /^(\d{2})\.(\d{2})\.(\d{4}) (\d{2}):(\d{2})$/
      : /^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2})$/
  ).exec(value.trim());
  if (!match) return;
  const year = Number(match[localized ? 3 : 1]);
  const month = Number(match[2]) - 1;
  const day = Number(match[localized ? 1 : 3]);
  const hour = Number(match[4]);
  const minute = Number(match[5]);
  const date = new Date(year, month, day, hour, minute);
  if (
    date.getFullYear() === year &&
    date.getMonth() === month &&
    date.getDate() === day &&
    date.getHours() === hour &&
    date.getMinutes() === minute
  )
    return date;
}

function HoldsEditor(props: { core: CoreActions; press: Press }) {
  const action = createAction(props.core);
  const { hold: held } = props.press;
  const [listed, setHolds] = createSignal<Pick_hold[]>();
  // The list and the lines under it stand over the policy's buttons too.
  const holds = held(listed);
  const actionError = held(action.error);
  const working = held(action.running);
  const [projects, setProjects] = createSignal<{ id: string; name: string }[]>(
    [],
  );
  const [projectId, setProjectId] = createSignal("");
  const [accountId, setAccountId] = createSignal("");
  const [editing, setEditing] = createSignal(false);
  const [confirmation, setConfirmation] = createSignal<{
    impact: HoldImpact;
    args: HoldArgs;
  }>();
  const [lifting, setLifting] = createSignal<Pick_hold>();
  const [liftProject, setLiftProject] = createSignal("");
  const [until, setUntil] = createSignal("");
  const [invalidUntil, setInvalidUntil] = createSignal(false);
  const [reason, setReason] = createSignal("");
  const accounts = () => props.core.accounts()?.list() ?? [];
  const accountName = (id: string) =>
    accounts().find((account) => account.id === id)?.label ?? id;
  const projectName = (id: string) =>
    projects().find((project) => project.id === id)?.name ?? id;
  const projectOptions = () =>
    projects().map((project) => ({
      value: project.id,
      label: project.name,
    }));

  function refresh() {
    return action.run(async () => {
      const client = requiredClient(props.core.terminalClient());
      const [response, list] = await Promise.all([
        client.request("pick.hold.list", {}),
        client.request("project.list", {}),
      ]);
      setHolds(response.holds);
      setProjects(list.projects);
      setProjectId((selected) =>
        list.projects.some((project) => project.id === selected)
          ? selected
          : (list.projects[0]?.id ?? ""),
      );
    });
  }

  onSettled(() => {
    void refresh();
  });

  function hold(args: HoldArgs) {
    void action.run(async (track) => {
      const client = requiredClient(props.core.terminalClient());
      const operation = prepareOperation("pick.hold.set", args);
      track(operation.opId);
      try {
        const { hold: record } = await operation.attempt(client);
        setHolds((list) => [
          record,
          ...(list ?? []).filter(
            (item) => item.account_id !== record.account_id,
          ),
        ]);
        setConfirmation(undefined);
        setEditing(false);
        setUntil("");
        setReason("");
      } catch (error) {
        const impact = readImpact(error);
        if (!impact) throw error;
        setConfirmation({ args, impact });
      }
    });
  }

  function submit(event: SubmitEvent) {
    event.preventDefault();
    if (
      action.running() ||
      confirmation() ||
      !projectId() ||
      !accountId() ||
      !reason().trim()
    )
      return;
    const expiry = parseLocalExpiry(until());
    if (!expiry) {
      setInvalidUntil(true);
      return;
    }
    hold({
      project_id: projectId(),
      account_id: accountId(),
      why: reason().trim(),
      until: expiry.toISOString(),
    });
  }

  function lift(record: Pick_hold, project: string) {
    void action.run(async (track) => {
      const client = requiredClient(props.core.terminalClient());
      const operation = prepareOperation("pick.hold.lift", {
        project_id: project,
        account_id: record.account_id,
        hold_id: record.hold_id,
      });
      track(operation.opId);
      await operation.attempt(client);
      setHolds((list) =>
        list?.filter((item) => item.hold_id !== record.hold_id),
      );
      setLifting(undefined);
    });
  }

  return (
    <section
      class="pick-holds"
      aria-labelledby="pick-holds-title"
      onPointerDown={props.press.begin}
      data-pick-holds=""
    >
      <h4 id="pick-holds-title">{text.holds}</h4>
      <Show when={holds()}>
        {(list) => (
          <Show
            when={list().length}
            fallback={<p class="muted">{text.noHolds}</p>}
          >
            <ul class="settings-group pick-hold-list">
              <For each={list()}>
                {(record) => (
                  <li class="settings-row">
                    <span class="settings-row-text">
                      <strong translate="no">
                        {accountName(record.account_id)}
                      </strong>
                      <span class="muted">
                        {text.expires(expiryLabel(record.until))}
                      </span>
                      <span class="muted">{record.why}</span>
                    </span>
                    <button
                      class="quiet"
                      type="button"
                      disabled={
                        action.running() ||
                        !projects().length ||
                        editing() ||
                        !!lifting()
                      }
                      onClick={() => {
                        action.clear();
                        setLiftProject("");
                        setLifting(record);
                      }}
                    >
                      {text.lift}
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        )}
      </Show>
      <Show when={lifting()}>
        {(record) => (
          <div class="core-form pick-form" role="group" aria-label={text.lift}>
            <p>{text.liftScope(accountName(record().account_id))}</p>
            <label for="pick-lift-project">{text.project}</label>
            <Dropdown
              id="pick-lift-project"
              label={text.project}
              value={liftProject()}
              options={[
                { value: "", label: text.chooseProject, disabled: true },
                ...projectOptions(),
              ]}
              disabled={action.running()}
              onChange={setLiftProject}
            />
            <div class="core-form-actions">
              <button
                class="primary"
                type="button"
                disabled={action.running() || !liftProject()}
                onClick={() => lift(record(), liftProject())}
              >
                {text.confirmLift}
              </button>
              <button
                class="quiet"
                type="button"
                disabled={action.running()}
                onClick={() => {
                  action.clear();
                  setLifting(undefined);
                }}
              >
                {text.cancel}
              </button>
            </div>
          </div>
        )}
      </Show>
      <Show
        when={editing()}
        fallback={
          <div class="core-form-actions">
            <button
              type="button"
              disabled={
                action.running() ||
                !projects().length ||
                !accounts().length ||
                !!lifting()
              }
              onClick={() => {
                action.clear();
                setEditing(true);
              }}
            >
              {text.add}
            </button>
            <button
              class="quiet"
              type="button"
              disabled={action.running() || !!lifting()}
              onClick={() => void refresh()}
            >
              {text.refresh}
            </button>
          </div>
        }
      >
        <Show
          when={confirmation()}
          fallback={
            <form class="core-form pick-form" onSubmit={submit}>
              <p class="muted">{text.holdScope}</p>
              <div class="pick-hold-fields">
                <div>
                  <label for="pick-hold-project">{text.project}</label>
                  <Dropdown
                    id="pick-hold-project"
                    label={text.project}
                    value={projectId()}
                    options={projectOptions()}
                    disabled={action.running()}
                    onChange={setProjectId}
                  />
                </div>
                <div>
                  <label for="pick-hold-account">{text.account}</label>
                  <Dropdown
                    id="pick-hold-account"
                    label={text.account}
                    value={accountId()}
                    options={[
                      { value: "", label: text.chooseAccount, disabled: true },
                      ...accounts().map((account) => ({
                        value: account.id,
                        label: account.label,
                      })),
                    ]}
                    disabled={action.running()}
                    onChange={setAccountId}
                  />
                </div>
              </div>
              <label for="pick-until">{text.until}</label>
              <input
                id="pick-until"
                type="text"
                autocomplete="off"
                placeholder={text.untilFormat}
                aria-invalid={invalidUntil() ? "true" : undefined}
                aria-describedby={
                  invalidUntil()
                    ? "pick-until-format pick-until-error"
                    : "pick-until-format"
                }
                value={until()}
                required
                disabled={action.running()}
                onInput={(event) => {
                  setInvalidUntil(false);
                  setUntil(event.currentTarget.value);
                }}
              />
              <span class="muted" id="pick-until-format">
                {text.untilFormat}
              </span>
              <Show when={invalidUntil()}>
                <p class="core-error" id="pick-until-error" role="alert">
                  {text.untilInvalid}
                </p>
              </Show>
              <label for="pick-reason">{text.reason}</label>
              <input
                id="pick-reason"
                type="text"
                value={reason()}
                maxlength={1024}
                required
                disabled={action.running()}
                onInput={(event) => setReason(event.currentTarget.value)}
              />
              <div class="core-form-actions">
                <button
                  class="primary"
                  type="submit"
                  disabled={action.running() || !accountId()}
                >
                  {text.set}
                </button>
                <button
                  class="quiet"
                  type="button"
                  disabled={action.running()}
                  onClick={() => {
                    action.clear();
                    setEditing(false);
                  }}
                >
                  {text.cancel}
                </button>
              </div>
            </form>
          }
        >
          {(next) => (
            <div
              class="pick-impact"
              role="group"
              aria-labelledby="pick-impact-title"
            >
              <h4 id="pick-impact-title">{text.impact}</h4>
              <Show
                when={next().impact.projects.length || next().impact.outside}
                fallback={<p>{text.noImpact}</p>}
              >
                <p>
                  {text.confirmScope(
                    accountName(next().args.account_id),
                    expiryLabel(next().args.until),
                  )}
                </p>
                <Show when={next().impact.projects.length}>
                  <p>
                    <strong>{text.affectedProjects}</strong>{" "}
                    <span translate="no">
                      {next().impact.projects.map(projectName).join(", ")}
                    </span>
                  </p>
                </Show>
              </Show>
              <Show when={next().impact.outside}>
                {(count) => <p>{text.otherProjects(count())}</p>}
              </Show>
              <div class="core-form-actions">
                <button
                  class="danger"
                  type="button"
                  disabled={action.running()}
                  onClick={() =>
                    hold({
                      ...next().args,
                      confirm_impact: next().impact.token,
                    })
                  }
                >
                  {text.confirm}
                </button>
                <button
                  class="quiet"
                  type="button"
                  disabled={action.running()}
                  onClick={() => {
                    action.clear();
                    setConfirmation(undefined);
                  }}
                >
                  {text.backToHold}
                </button>
              </div>
            </div>
          )}
        </Show>
      </Show>
      <Show when={actionError()} keyed>
        {(error) => <PickError error={error} />}
      </Show>
      <Show when={working()}>
        <p class="muted" role="status">
          {text.working}
        </p>
      </Show>
    </section>
  );
}

export function PickPolicySettings(props: { core: CoreActions }) {
  const press = createPress();
  return (
    <>
      <h3>{settingText(pickPolicySetting, "label")}</h3>
      <p class="muted">{settingText(pickPolicySetting, "description")}</p>
      <HoldsEditor core={props.core} press={press} />
      <PolicyEditor core={props.core} press={press} />
    </>
  );
}
