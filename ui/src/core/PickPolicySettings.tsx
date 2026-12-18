import { For, Show, createSignal, onSettled } from "solid-js";
import defaultPolicy from "../../../crates/ade-core/src/pick/default-policy.json";
import type { CoreActions } from "../data/projects-source";
import { CoreError, prepareOperation } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type { Pick_hold, Pick_revision } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { language, strings } from "../strings";
import { ErrorMessage, createAction } from "./parts";
import { pickPolicySetting, settingText } from "./settings-registry";
import "./pick-policy.css";

const text = strings.core.pickPolicy;

type OwnerConnection = ReturnType<CoreActions["terminalClient"]>;
type HoldArgs = Args<"pick.hold.set">;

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

function parsePolicy(draft: string): Record<string, unknown> {
  if (new TextEncoder().encode(draft).byteLength > 256 * 1024)
    throw new Error(text.tooLarge);
  let policy: unknown;
  try {
    policy = JSON.parse(draft);
  } catch {
    throw new Error(text.invalidJson);
  }
  if (!policy || typeof policy !== "object" || Array.isArray(policy))
    throw new Error(text.objectRequired);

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
  return policy as Record<string, unknown>;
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
            reason,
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

function PolicyEditor(props: { core: CoreActions }) {
  const action = createAction(props.core);
  const [draft, setDraft] = createSignal("");
  const [savedDraft, setSavedDraft] = createSignal("");
  const [revision, setRevision] = createSignal<Pick_revision>();
  const [repair, setRepair] = createSignal<CoreError>();
  const [conflict, setConflict] = createSignal<Pick_revision>();
  const [saved, setSaved] = createSignal(false);

  function load() {
    return action.run(async () => {
      const client = requiredClient(props.core.terminalClient());
      try {
        const current = await client.request("pick.policy.get", {});
        const formatted = JSON.stringify(current.policy, null, 2);
        setDraft(formatted);
        setSavedDraft(formatted);
        setRevision(current.revision);
        setRepair(undefined);
      } catch (error) {
        const repairRevision =
          error instanceof CoreError && error.code === "invalid_pick_policy"
            ? asRevision(error.payload.details.revision)
            : undefined;
        if (!repairRevision || !(error instanceof CoreError)) throw error;
        setDraft(JSON.stringify(defaultPolicy, null, 2));
        setRevision(repairRevision);
        setRepair(error);
      }
      setSaved(false);
      setConflict(undefined);
    });
  }

  onSettled(() => {
    void load();
  });

  function save(event: SubmitEvent) {
    event.preventDefault();
    const expected = revision();
    if (!expected || action.running() || conflict()) return;
    void action.run(async (track) => {
      const source = draft();
      const policy = parsePolicy(source);
      const client = requiredClient(props.core.terminalClient());
      const operation = prepareOperation("pick.policy.replace", {
        policy,
        expected_revision: expected,
      });
      track(operation.opId);
      try {
        const result = await operation.attempt(client);
        setRevision(result.revision);
        setSavedDraft(source);
        setRepair(undefined);
        setSaved(true);
      } catch (error) {
        if (error instanceof CoreError && error.code === "conflict") {
          const current = asRevision(error.payload.details.revision);
          if (current) {
            setConflict(current);
            return;
          }
        }
        throw error;
      }
    });
  }

  return (
    <form class="core-form pick-form" onSubmit={save}>
      <Show when={repair()} keyed>
        {(problem) => (
          <>
            <p>{text.repairHint}</p>
            <PickError error={problem} />
          </>
        )}
      </Show>
      <Show when={revision()}>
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
          readonly={action.running()}
          onInput={(event) => {
            setSaved(false);
            action.clear();
            setDraft(event.currentTarget.value);
          }}
        />
      </Show>
      <Show when={conflict()}>
        {(current) => (
          <p class="core-error" role="alert">
            {text.conflict(current().policy.slice(0, 12), current().engine)}
          </p>
        )}
      </Show>
      <Show when={action.error()} keyed>
        {(error) => <PickError error={error} />}
      </Show>
      <Show when={action.running() || saved()}>
        <p class="muted" role="status">
          {action.running() ? text.working : text.saved}
        </p>
      </Show>
      <div class="core-form-actions">
        <Show when={revision()}>
          <button
            class="primary"
            type="submit"
            disabled={
              action.running() ||
              !!conflict() ||
              (!repair() && draft() === savedDraft())
            }
          >
            {repair() ? text.repair : text.save}
          </button>
        </Show>
        <button
          class="quiet"
          type="button"
          disabled={action.running()}
          onClick={() => void load()}
        >
          {conflict() || (revision() && draft() !== savedDraft())
            ? text.discard
            : text.reload}
        </button>
      </div>
    </form>
  );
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

function HoldsEditor(props: { core: CoreActions }) {
  const action = createAction(props.core);
  const [holds, setHolds] = createSignal<Pick_hold[]>();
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
  const [until, setUntil] = createSignal("");
  const [reason, setReason] = createSignal("");
  const accounts = () => props.core.accounts()?.list() ?? [];
  const accountName = (id: string) =>
    accounts().find((account) => account.id === id)?.label ?? id;
  const projectName = (id: string) =>
    projects().find((project) => project.id === id)?.name ?? id;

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
    const expiry = new Date(until());
    if (!Number.isFinite(expiry.getTime())) return;
    hold({
      project_id: projectId(),
      account_id: accountId(),
      why: reason().trim(),
      until: expiry.toISOString(),
    });
  }

  function lift(record: Pick_hold) {
    void action.run(async (track) => {
      const client = requiredClient(props.core.terminalClient());
      const operation = prepareOperation("pick.hold.lift", {
        project_id: projectId(),
        account_id: record.account_id,
        hold_id: record.hold_id,
      });
      track(operation.opId);
      await operation.attempt(client);
      setHolds((list) =>
        list?.filter((item) => item.hold_id !== record.hold_id),
      );
    });
  }

  return (
    <section
      class="pick-holds"
      aria-labelledby="pick-holds-title"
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
                      <span>{record.why}</span>
                    </span>
                    <button
                      class="quiet"
                      type="button"
                      disabled={action.running() || !projectId() || editing()}
                      onClick={() => lift(record)}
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
      <Show
        when={editing()}
        fallback={
          <div class="core-form-actions">
            <button
              type="button"
              disabled={
                action.running() || !projects().length || !accounts().length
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
              disabled={action.running()}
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
                    options={projects().map((project) => ({
                      value: project.id,
                      label: project.name,
                    }))}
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
                type="datetime-local"
                value={until()}
                required
                disabled={action.running()}
                onInput={(event) => setUntil(event.currentTarget.value)}
              />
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
                  <ul>
                    <For each={next().impact.projects}>
                      {(id) => <li translate="no">{projectName(id)}</li>}
                    </For>
                  </ul>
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
      <Show when={action.error()} keyed>
        {(error) => <PickError error={error} />}
      </Show>
      <Show when={action.running()}>
        <p class="muted" role="status">
          {text.working}
        </p>
      </Show>
    </section>
  );
}

export function PickPolicySettings(props: { core: CoreActions }) {
  return (
    <>
      <h3>{settingText(pickPolicySetting, "label")}</h3>
      <p class="muted">{settingText(pickPolicySetting, "description")}</p>
      <PolicyEditor core={props.core} />
      <HoldsEditor core={props.core} />
    </>
  );
}
