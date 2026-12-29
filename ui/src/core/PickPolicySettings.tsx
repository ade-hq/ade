import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onSettled,
} from "solid-js";
import defaultPolicy from "../../../crates/ade-core/src/pick/default-policy.json";
import { modelName } from "../clients/model-name";
import type { CoreActions } from "../data/projects-source";
import { cutShort, neverSent } from "../data/start-reason";
import { CoreError, prepareOperation } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type { Pick_hold, Pick_revision } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { createPress } from "../shell/press";
import { language, strings } from "../strings";
import { documentPlace, type DocumentPlace } from "./document-place";
import { ErrorMessage, createAction, createAnswerView } from "./parts";
import {
  PickRuleForm,
  createRuleCatalogs,
  prepareRuleStrengths,
  isPolicyObject,
  sameValue,
  type Policy,
  type RuleIssue,
  type RuleKindId,
} from "./PickRuleForm";
import { PickRulesOverview } from "./PickRulesOverview";
import { policyLosses } from "./policy-losses";
import { pickPolicySetting, settingText } from "./settings-registry";
import "./pick-policy.css";

const text = strings.core.pickPolicy;

type OwnerConnection = ReturnType<CoreActions["terminalClient"]>;
type HoldArgs = Args<"pick.hold.set">;
type PolicySnapshot = {
  revision: Pick_revision;
  policy: Policy;
  release_kinds?: Policy;
  /** The file is damaged. `policy` has adehq's own rules then. */
  diagnostic?: CoreError;
  /** Where the damaged file is and what it holds, as far as it can be shown. */
  path?: string;
  text?: string;
};

function overviewTables(snapshot: PolicySnapshot): Policy {
  const kinds = snapshot.policy.kinds;
  return isPolicyObject(kinds)
    ? kinds
    : (snapshot.release_kinds ?? defaultPolicy.kinds);
}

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

function overlay(rules: Policy, own: Policy): Policy {
  const fields = Object.entries(own).map(([key, value]) => {
    const rule = rules[key];
    const inside = isPolicyObject(rule) && isPolicyObject(value);
    return [key, inside ? overlay(rule, value) : value] as const;
  });
  return { ...rules, ...Object.fromEntries(fields) };
}

/** A document of version 2 holds only changes: here to adehq's rules, or to the given ones. */
function wholePolicy(policy: Policy, rules: Policy = defaultPolicy): Policy {
  if (policy.version !== 2) return policy;
  return overlay(rules, { ...policy, version: rules.version });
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
      const { details } = error.payload;
      const revision = asRevision(details.revision);
      if (revision)
        return {
          revision,
          policy: defaultPolicy,
          diagnostic: error,
          path: typeof details.path === "string" ? details.path : undefined,
          // An editor counts a line break as one character.
          text:
            typeof details.text === "string"
              ? details.text.replaceAll("\r\n", "\n")
              : undefined,
        };
    }
    throw error;
  }
}

const savedLine = (copy?: string) =>
  copy === undefined ? text.saved : text.savedWithCopy(copy);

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

/** Why the file of the rules cannot be read, and where it is. */
function unreadableFile(error: unknown) {
  if (!(error instanceof CoreError) || error.code !== "os_error") return;
  const { path, reason, system } = error.payload.details;
  if (typeof path !== "string") return;
  if (reason === "no_access" || reason === "is_folder")
    return { path, why: text.unreadable[reason] };
  if (reason === "system" && typeof system === "string")
    return { path, why: text.unreadable.system(system) };
}

function PickError(props: { error: unknown }) {
  const error = props.error;
  if (error instanceof CoreError) {
    const { pointer, reason } = error.payload.details;
    if (typeof reason === "string") {
      return (
        <p class="core-error" role="alert">
          {typeof pointer !== "string" || reason === "malformed_json"
            ? reasonLabel(reason)
            : text.diagnostic(pointer || "/", reasonLabel(reason))}
        </p>
      );
    }
    return <ErrorMessage error={error} plain />;
  }
  if (cutShort(error) || neverSent(error))
    return <ErrorMessage error={error} />;
  return (
    <p class="core-error" role="alert">
      {error instanceof Error ? error.message : text.requestFailed}
    </p>
  );
}

/**
 * The width of texts in the field's font, in widths of a zero (`ch`). A tab takes more than one, and
 * an accent written as a character of its own takes none.
 */
function textWidths(field: HTMLTextAreaElement, texts: string[]) {
  const ruler = document.createElement("span");
  Object.assign(ruler.style, {
    position: "absolute",
    visibility: "hidden",
    whiteSpace: "pre",
    font: getComputedStyle(field).font,
  });
  document.body.append(ruler);
  const width = (text: string) => {
    ruler.textContent = text;
    return ruler.getBoundingClientRect().width;
  };
  // Browsers round the width of one character.
  const zero = width("0".repeat(1000)) / 1000;
  const widths = texts.map((text) => width(text) / zero);
  ruler.remove();
  return widths;
}

function PolicyDocument(props: {
  id: string;
  label: string;
  value: string;
  readonly: boolean;
  /** Marked in the text, and brought into sight once. */
  place?: DocumentPlace;
  visible: boolean;
  onInput?: (value: string) => void;
}) {
  let field: HTMLTextAreaElement | undefined;
  let revealed: DocumentPlace | undefined;
  const [measured, setMeasured] = createSignal<{
    place: DocumentPlace;
    column: number;
    length: number;
  }>();
  const mark = () => {
    const found = measured();
    if (!found || found.place !== props.place) return;
    return {
      "--place-line": String(found.place.line - 1),
      "--place-column": String(found.column),
      "--place-length": String(found.length),
    };
  };
  async function reveal(field: HTMLTextAreaElement, place: DocumentPlace) {
    const { offset, length } = place;
    field.setSelectionRange(offset, offset + length);
    const { scrollLeft, scrollTop } = field;
    // The browser loads the font for the first text in it. Until then the characters have the
    // width of another font, and over a long line the place is thousands of pixels away.
    await document.fonts.load(getComputedStyle(field).font).catch(() => []);
    await document.fonts.ready;
    if (props.place !== place) return;
    const start = props.value.lastIndexOf("\n", offset - 1) + 1;
    const [column = 0, end = 0] = textWidths(field, [
      props.value.slice(start, offset),
      props.value.slice(start, offset + length),
    ]);
    setMeasured({ place, column, length: end - column || 1 });
    onSettled(() => {
      // The person has moved the text meanwhile.
      if (field.scrollLeft !== scrollLeft || field.scrollTop !== scrollTop)
        return;
      const [left = 0, top = 0] = getComputedStyle(field)
        .backgroundPosition.split(" ")
        .map(Number.parseFloat);
      field.scrollTo(
        left - field.clientWidth / 2,
        top - field.clientHeight / 2,
      );
    });
  }
  createEffect(
    () => (props.visible ? props.place : undefined),
    (place) => {
      if (!field || !place || place === revealed) return;
      revealed = place;
      void reveal(field, place);
    },
  );
  return (
    <div>
      <label for={props.id}>{props.label}</label>
      <textarea
        id={props.id}
        ref={(element) => (field = element)}
        class="core-textarea pick-document"
        rows={8}
        wrap="off"
        spellcheck={false}
        autocomplete="off"
        translate="no"
        data-place={mark() ? "" : undefined}
        style={mark()}
        value={props.value}
        readonly={props.readonly}
        onInput={(event) => {
          props.onInput?.(event.currentTarget.value);
          // The same result as before changes no value, and the field still has what was typed.
          onSettled(() => {
            if (field && field.value !== props.value) field.value = props.value;
          });
        }}
      />
    </div>
  );
}

type Press = ReturnType<typeof createPress>;

function PolicyEditor(props: { core: CoreActions; press: Press }) {
  const action = createAction(props.core);
  const { hold } = props.press;
  const catalogs = createRuleCatalogs(props.core.accounts, hold);
  const [draft, setDraft] = createSignal("");
  const [base, setBase] = createSignal<PolicySnapshot>();
  const [loadFailure, setLoadError] = createSignal<{ cause: unknown }>();
  const [collision, setConflict] = createSignal<{ latest?: PolicySnapshot }>();
  const [overlaps, setReview] = createSignal<string[]>([]);
  const [discarding, setDiscarding] = createSignal(false);
  /** The names of the projects, while the person confirms adehq's rules. */
  const [taking, setTaking] = createSignal<Map<string, string>>();
  /** The editor holds a draft of its own and not the damaged file's text. */
  const [ownDraft, setOwnDraft] = createSignal(false);
  const [savedNow, setSaved] = createSignal<{ copy?: string }>();
  // The core's answers stand over the buttons.
  const loadError = hold(loadFailure);
  const conflict = hold(collision);
  const review = hold(overlaps);
  const saved = hold(savedNow);
  const actionError = hold(action.error);
  // Nobody pressed for the first reading, before which there are no rules here.
  const answer = createAnswerView(
    actionError,
    () => action.running() && base() !== undefined,
    { error: action.error },
  );
  const working = hold(action.running);
  const [advanced, setAdvanced] = createSignal(false);
  const [ownRules, setOwnRules] = createSignal(false);
  let policyForm: HTMLFormElement | undefined;
  let ownHeading: HTMLHeadingElement | undefined;
  let automaticHeading: HTMLHeadingElement | undefined;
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
  const locked = () => action.running() || discarding() || !!taking();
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
    setSaved(undefined);
    action.clear();
    setDraft(document);
  }
  const damaged = createMemo(() => {
    const current = conflict() ? conflict()?.latest : base();
    return current?.diagnostic ? current : undefined;
  });
  const diagnostic = () => damaged()?.diagnostic;
  const place = createMemo(() => {
    const file = damaged();
    const details = file?.diagnostic?.payload.details;
    if (file?.text === undefined || typeof details?.reason !== "string") return;
    const pointer = typeof details.pointer === "string" ? details.pointer : "";
    return documentPlace(file.text, details.reason, pointer);
  });
  /** The text of the damaged file that the editor was opened with. */
  const fileText = () => (base()?.diagnostic ? base()?.text : undefined);
  const repairing = () => !!base()?.diagnostic && !ownDraft();
  /** A file that is no text or too large cannot be edited here. */
  const editable = () => !repairing() || fileText() !== undefined;
  // The form shows whole rules, and a file under repair may hold only changes.
  const formPolicy = () => {
    const policy = repairing() ? undefined : parsed();
    return policy && wholePolicy(policy);
  };

  function openOwnRules(kind?: RuleKindId) {
    if (blocked()) return;
    if (kind && formPolicy()) setAdvanced(false);
    setOwnRules(true);
    onSettled(() => {
      const target = kind
        ? policyForm?.querySelector<HTMLDetailsElement>(
            `.pick-rule-kind[data-pick-kind="${kind}"]`,
          )
        : undefined;
      const group = target?.parentElement?.closest<HTMLDetailsElement>(
        "details.pick-rule-group",
      );
      if (target && group && !advanced()) {
        group.open = true;
        target.open = true;
        target.querySelector("summary")?.focus();
      } else ownHeading?.focus();
    });
  }
  const comparison = () => {
    const latest = conflict()?.latest ?? (review().length ? base() : undefined);
    if (!latest?.diagnostic) return latest;
  };
  const formatted = (policy: Policy) => JSON.stringify(policy, null, 2);
  const original = (current: PolicySnapshot) =>
    current.diagnostic ? (current.text ?? "") : formatted(current.policy);
  const changed = () => {
    const current = base();
    return current !== undefined && draft() !== original(current);
  };
  const unchanged = () => !!base() && !base()?.diagnostic && !changed();

  createEffect(
    () => loadError() ?? diagnostic() ?? conflict(),
    (issue) => {
      if (issue && !manualEditing()) {
        setOwnRules(true);
        setAdvanced(true);
      }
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
    setTaking(undefined);
    return action.run(async () => {
      const current = await loadPolicy();
      if (!current) return;
      setBase(current);
      setDraft(original(current));
      setOwnDraft(false);
      setSaved(undefined);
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

  /**
   * Changes written over a file in force are laid over its rules at once. What the text does not
   * name stays, and the person sees the whole result before the save.
   */
  function write(document: string) {
    const current = base();
    let result = document;
    if (current && !current.diagnostic)
      try {
        const policy = parsePolicy(document);
        if (policy.version === 2)
          result = formatted(wholePolicy(policy, current.policy));
      } catch {
        // The text is not finished.
      }
    edit(result);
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
        const merged = mergePolicy(
          initial.policy,
          wholePolicy(policy),
          latest.policy,
        );
        // Every rule that a text of changes names is the person's.
        const named = policy.version === 2;
        setDraft(
          formatted(named ? wholePolicy(policy, latest.policy) : merged.policy),
        );
        setReview(merged.overlaps);
      }
      setBase(latest);
      setOwnDraft(!!latest.diagnostic);
      setConflict(undefined);
    });
  }

  function save(event: SubmitEvent) {
    event.preventDefault();
    if (blocked() || !editable()) return;
    replace(() => {
      const policy = parsePolicy(draft());
      prepareRuleStrengths(policy, base()?.policy);
      return policy;
    });
  }

  /** adehq's rules are a file without a change. */
  function takeRelease() {
    replace(() => ({ version: 2 }));
  }

  function confirmTaking() {
    if (blocked()) return;
    void action.run(async () => {
      const client = requiredClient(props.core.terminalClient());
      // Without the names the confirmation shows the ids.
      const { projects } = await client
        .request("project.list", {})
        .catch(() => ({ projects: [] }));
      setTaking(new Map(projects.map(({ id, name }) => [id, name])));
    });
  }

  function replace(document: () => Policy) {
    const initial = base();
    if (!initial || conflict() || action.running() || manualEditing()) return;
    void action.run(async (track) => {
      const policy = document();
      const client = requiredClient(props.core.terminalClient());
      const operation = prepareOperation("pick.policy.replace", {
        policy,
        expected_revision: initial.revision,
      });
      track(operation.opId);
      try {
        const { revision, damaged_copy } = await operation.attempt(client);
        const stored = await readPolicy(client).catch(() => undefined);
        const current =
          stored?.revision.policy === revision.policy &&
          stored.revision.engine === revision.engine &&
          !stored.diagnostic
            ? stored
            : {
                revision,
                policy: wholePolicy(policy),
                release_kinds: initial.release_kinds,
              };
        setBase(current);
        setDraft(original(current));
        setOwnDraft(false);
        setTaking(undefined);
        setReview([]);
        setSaved({ copy: damaged_copy });
      } catch (error) {
        if (!(error instanceof CoreError) || error.code !== "conflict")
          throw error;
        setConflict({});
        setTaking(undefined);
        setSaved(undefined);
        setReview([]);
        const latest = await loadPolicy(client);
        if (latest) setConflict({ latest });
      }
    });
  }

  /** What goes with the file, or nothing when its text cannot be read. */
  const losses = () => {
    const names = taking();
    if (!names) return;
    let policy: Policy;
    try {
      policy = parsePolicy(ownDraft() ? (fileText() ?? "") : draft());
    } catch {
      return;
    }
    const lost = policyLosses(policy);
    const accounts = props.core.accounts()?.list() ?? [];
    const joined = (ids: string[], name: (id: string) => string) =>
      [...new Set(ids.map(name))].join(", ");
    const project = (id: string) => names.get(id) ?? id;
    const account = (id: string) =>
      accounts.find((item) => item.id === id)?.label ?? id;
    const kind = (id: string) =>
      Object.hasOwn(text.kinds, id)
        ? text.kinds[id as keyof typeof text.kinds]
        : id;
    const { loss } = text;
    return [
      lost.pausedProjects.length &&
        loss.pauses(joined(lost.pausedProjects, project)),
      lost.models.length && loss.models(joined(lost.models, modelName)),
      lost.limits && loss.limits,
      lost.accounts.length && loss.accounts(joined(lost.accounts, account)),
      lost.reserve && loss.reserve,
      lost.fallback && loss.fallback,
      lost.kinds.length && loss.kinds(joined(lost.kinds, kind)),
      lost.projects.length && loss.projects(joined(lost.projects, project)),
    ].filter((line) => typeof line === "string");
  };

  const form = (
    <form
      class="core-form pick-form"
      ref={(element) => (policyForm = element)}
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
        <Show when={base() && editable()}>
          <Show
            when={formPolicy()}
            fallback={<p class="muted">{text.editJson}</p>}
          >
            {(policy) => (
              <PickRuleForm
                policy={policy()}
                projects={props.core.cachedProjects() ?? []}
                accounts={props.core.accounts}
                release={base()?.release_kinds}
                catalogs={catalogs}
                disabled={locked()}
                manualEditor={manualEditor}
                issue={issue()}
                onChange={(next) => edit(formatted(next))}
              />
            )}
          </Show>
        </Show>
      </div>
      <Show when={loadError()} keyed>
        {(problem) => (
          <div class="pick-damaged">
            <p>{text.loadFailed}</p>
            <Show
              when={unreadableFile(problem.cause)}
              fallback={<PickError error={problem.cause} />}
            >
              {(file) => (
                <>
                  <p class="core-error" role="alert">
                    {file().why} {text.correctFile}
                  </p>
                  <p>{text.file(file().path)}</p>
                  <p>{text.damagedStarts}</p>
                </>
              )}
            </Show>
          </div>
        )}
      </Show>
      <Show when={diagnostic()} keyed>
        {(problem) => (
          <div class="pick-damaged">
            <p>
              {conflict()
                ? text.currentInvalid
                : ownDraft()
                  ? text.damagedDraft
                  : editable()
                    ? text.damaged
                    : text.damagedHidden}
            </p>
            <PickError error={problem} />
            <Show when={damaged()?.path}>
              {(path) => <p>{text.file(path())}</p>}
            </Show>
            <Show when={place()}>
              {(found) => (
                <p>
                  {text.place(found().line, found().column)}{" "}
                  <code translate="no">
                    {found().before}
                    <mark>{found().marked}</mark>
                    {found().after}
                  </code>
                </p>
              )}
            </Show>
            <p>{text.damagedStarts}</p>
          </div>
        )}
      </Show>
      <details
        class="pick-policy-advanced"
        hidden={!editable() || (!!loadError() && !base())}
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
          <Show when={base() && editable()}>
            <Show when={!repairing()}>
              <p class="muted">{text.returnToForm}</p>
            </Show>
            <p class="muted">{text.jsonOnly}</p>
            <div
              class="pick-policy-documents"
              data-comparing={
                comparison() || (ownDraft() && fileText()) ? "" : undefined
              }
            >
              <PolicyDocument
                id="pick-policy-document"
                label={text.document}
                value={draft()}
                readonly={blocked()}
                place={
                  !conflict() && repairing() && draft() === fileText()
                    ? place()
                    : undefined
                }
                visible={advanced()}
                onInput={write}
              />
              <Show when={ownDraft() ? fileText() : undefined}>
                {(file) => (
                  <PolicyDocument
                    id="pick-damaged-document"
                    label={text.damagedText}
                    value={file()}
                    readonly
                    place={place()}
                    visible={advanced()}
                  />
                )}
              </Show>
              <Show when={comparison()}>
                {(latest) => (
                  <PolicyDocument
                    id="pick-current-document"
                    label={text.currentPolicy}
                    value={formatted(latest().policy)}
                    readonly
                    visible={advanced()}
                  />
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
      <Show when={working() || (saved() && !manualEditorId())}>
        <p class="muted" role="status" id="pick-policy-status">
          {working() ? text.working : savedLine(saved()?.copy)}
        </p>
      </Show>
      <Show when={unchanged() && !conflict() && !working() && !discarding()}>
        <p class="muted" id="pick-policy-unchanged">
          {text.unchanged}
        </p>
      </Show>
      <Show when={taking()}>
        <div
          class="core-confirm pick-losses"
          role="group"
          aria-label={text.takeRelease}
        >
          <Show when={losses()} fallback={<p>{text.lossesUnknown}</p>}>
            {(lines) => (
              <Show when={lines().length}>
                <p>{text.losses}</p>
                <ul>
                  <For each={lines()}>{(line) => <li>{line}</li>}</For>
                </ul>
              </Show>
            )}
          </Show>
          <button
            class="danger"
            type="button"
            disabled={action.running()}
            onClick={takeRelease}
          >
            {text.takeRelease}
          </button>
          <button
            class="quiet"
            type="button"
            disabled={action.running()}
            onClick={() => {
              action.clear();
              setTaking(undefined);
            }}
          >
            {text.cancel}
          </button>
        </div>
      </Show>
      <Show
        when={discarding() || taking()}
        fallback={
          <div class="core-form-actions">
            <Show when={base() && editable()}>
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
            <Show when={base()?.diagnostic && !conflict()}>
              <button
                type="button"
                disabled={blocked()}
                onClick={confirmTaking}
              >
                {text.takeRelease}
              </button>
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
        <Show when={discarding()}>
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
      </Show>
      <Show when={advanced() || !formPolicy() || !issue()}>
        <Show when={actionError()} keyed>
          {(error) => (
            <div class="press-answer" ref={answer.place}>
              <PickError error={error} />
            </div>
          )}
        </Show>
      </Show>
      <Show when={base()?.diagnostic && !conflict()}>
        <p class="muted">{text.copyNote}</p>
      </Show>
    </form>
  );

  return (
    <div class="pick-settings">
      <div hidden={ownRules()}>
        <h4 ref={(element) => (automaticHeading = element)} tabindex={-1}>
          {text.automaticTitle}
        </h4>
        <Show
          when={base()}
          fallback={
            <p class="muted" role="status">
              {text.working}
            </p>
          }
        >
          {(current) => (
            <PickRulesOverview
              tables={overviewTables(current())}
              release={current().release_kinds ?? defaultPolicy.kinds}
              accounts={props.core.accounts}
              catalogs={catalogs}
              onSetModel={openOwnRules}
            />
          )}
        </Show>
        <button
          class="quiet pick-step"
          type="button"
          onClick={() => openOwnRules()}
        >
          {text.ownTitle}
        </button>
      </div>
      <div hidden={!ownRules()}>
        <button
          class="quiet pick-step"
          type="button"
          disabled={blocked()}
          onClick={() => {
            setOwnRules(false);
            onSettled(() => automaticHeading?.focus());
          }}
        >
          {text.automaticBack}
        </button>
        <h4 ref={(element) => (ownHeading = element)} tabindex={-1}>
          {text.ownTitle}
        </h4>
        <p class="muted">{text.ownHelp}</p>
        <button
          class="quiet pick-undo"
          type="button"
          disabled={blocked() || !changed() || !!conflict() || repairing()}
          onClick={() => {
            const current = base();
            if (current && !blocked() && !conflict() && !repairing()) {
              setOwnDraft(false);
              setReview([]);
              edit(original(current));
            }
          }}
        >
          {text.undoChanges}
        </button>
        {form}
        <HoldsEditor core={props.core} press={props.press} />
      </div>
    </div>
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
  // Nobody pressed for the first reading, before which there is no list here.
  const answer = createAnswerView(
    actionError,
    () => action.running() && holds() !== undefined,
    { error: action.error },
  );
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
    }, "shown");
  }

  onSettled(() => {
    void refresh();
  });

  function hold(args: HoldArgs) {
    answer.pressed();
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
    answer.pressed("lift");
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

  const refusal = (control?: string) => (
    <Show when={answer.at(control) && actionError()} keyed>
      {(error) => (
        <div class="press-answer" ref={answer.place}>
          <PickError error={error} />
        </div>
      )}
    </Show>
  );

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
            {refusal("lift")}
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
              onClick={() => {
                answer.pressed();
                void refresh();
              }}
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
      {refusal()}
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
      <PolicyEditor core={props.core} press={press} />
    </>
  );
}
