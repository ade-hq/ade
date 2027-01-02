import {
  For,
  Match,
  Show,
  Switch,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import { modelIdAttributes, modelName } from "../clients/model-name";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { languageName } from "../core/answer-language";
import { createAnswerView } from "../core/parts";
import { permissionName } from "../core/role-permission";
import { CoreError } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Accounts_import_account_choice as AccountChoice,
  Accounts_import_choices as Choices,
  Accounts_import_pin_choice as PinChoice,
  Accounts_import_quota as Quota,
  Accounts_import_role_choice as RoleChoice,
  Common_AccountKind,
  Common_AccountOverage,
} from "../ipc/wire.generated";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { language, strings } from "../strings";
import { PercentField } from "./AccountPlanEditor";
import { DefaultAccountOffer } from "./DefaultAccountOffer";
import { UnmeasuredCeiling } from "./UnmeasuredCeiling";
import { leftOutNote, rowNote, unmeasured } from "./unmeasured";
import { pickJsonFile } from "./folderPicker";
import { paidDefault } from "./paid-billing";

const text = strings.accounts.importRouter;
const kinds: Common_AccountKind[] = ["subscription", "api_key", "prepaid"];
const overages: Common_AccountOverage[] = ["none", "possible", "unknown"];
type Preview = Result<"account.import.preview">;
type Receipt = Result<"account.import.confirm">;
type Problem = { reason: string; file?: string; field?: string };
/** The choice that leaves a role's account to its project's plan. */
const byPlan = "by_plan";

function matchRows<T>(
  before: T[],
  after: T[],
  key: (row: T) => string,
  same: (old: T, current: T) => boolean,
) {
  const indices = new Map<string, number>();
  const present = new Set(after.map(key));
  before.forEach((row, index) => {
    const id = key(row);
    indices.set(id, indices.has(id) ? -1 : index);
  });
  const counts = new Map<string, number>();
  for (const row of after) {
    const id = key(row);
    counts.set(id, (counts.get(id) ?? 0) + 1);
  }
  return {
    matches: after.map((row) => {
      const id = key(row);
      const index = indices.get(id) ?? -1;
      const old = before[index];
      return old !== undefined && counts.get(id) === 1 && same(old, row)
        ? index
        : -1;
    }),
    removed: before.filter((row) => !present.has(key(row))),
  };
}

/** What the person said about one role of ADE; another role is asked anew. */
const noAnswers = {
  take_model: undefined,
  reread: undefined,
  standing: undefined,
} satisfies Partial<RoleChoice>;

/** Keep an answer over a refresh only while its role and what it compared are the same. */
function askAgain(
  shown: Preview | undefined,
  next: Preview,
  restored: ReturnType<typeof restoreChoices>,
) {
  let again = false;
  const same = (
    index: number,
    question: (row: RoleRow) => unknown[] | undefined,
  ) => {
    const row = next.roles[index];
    const old = shown?.roles.find(
      (item) => item.session_id === row?.session_id,
    );
    const about = (role: RoleRow | undefined) =>
      role &&
      JSON.stringify([
        role.project_id,
        role.key,
        role.disposition === "new",
        question(role),
      ]);
    return about(old) === about(row);
  };
  const changed = [...restored.changes.roles];
  const roles = restored.choices.roles?.map((choice, index) => {
    const model =
      choice.take_model !== undefined &&
      !same(
        index,
        ({ model }) =>
          model && [
            model.model,
            model.effort,
            model.current_model,
            model.current_effort,
          ],
      );
    const files =
      choice.reread !== undefined &&
      !same(index, ({ reread }) => reread?.files);
    if (!model && !files) return choice;
    again = true;
    changed[index] = true;
    return {
      ...choice,
      ...(model ? { take_model: undefined } : {}),
      ...(files ? { reread: undefined } : {}),
    };
  });
  return {
    again,
    choices: { ...restored.choices, roles },
    changes: { ...restored.changes, roles: changed },
  };
}

function restoreChoices(before: Preview, after: Preview, pending: Choices) {
  const same = (old: object, current: object) =>
    JSON.stringify(old) === JSON.stringify(current);
  const accounts = matchRows(
    before.accounts,
    after.accounts,
    (row) => row.source_id,
    same,
  );
  // Live usage can reorder candidates without changing the pin or its quotas.
  const pinSettings = (row: Preview["pins"][number]) => ({
    ...row,
    plan: row.plan && { ...row.plan, candidates: [] },
  });
  const pins = matchRows(
    before.pins,
    after.pins,
    (row) => JSON.stringify([row.name, row.project_id]),
    (old, current) => same(pinSettings(old), pinSettings(current)),
  );
  const roles = matchRows(
    before.roles,
    after.roles,
    (row) => row.session_id,
    (old, current) =>
      old.source_revision === current.source_revision &&
      old.project_id === current.project_id &&
      old.issue === current.issue,
  );
  const accountIndices = new Map(
    accounts.matches.flatMap((old, index) => (old < 0 ? [] : [[old, index]])),
  );
  const nativeAccounts = new Set(
    after.account_options.map((row) => row.selection),
  );
  const changedAccounts = new Set(
    after.accounts
      .filter((_, index) => accounts.matches[index] === -1)
      .map((row) => row.source_id)
      .concat(accounts.removed.map((row) => row.source_id)),
  );
  const changedPins = pins.matches.map((old) => old < 0);
  const changedRoles = roles.matches.map((old) => old < 0);

  // An answer was about the two values it stood beside.
  const ruleRow = (preview: Preview, id: string) =>
    preview.rules?.rows.find((row) => row.id === id);
  const rereadRow = (preview: Preview, id: string) =>
    preview.rereads?.find((row) => row.project_id === id);
  const choices: Choices = {
    holds_reviewed: pending.holds_reviewed,
    rules: pending.rules?.filter(({ id }) => {
      const old = ruleRow(before, id);
      const current = ruleRow(after, id);
      return old && current && same(old, current);
    }),
    rereads: pending.rereads?.filter(({ id }) => {
      const old = rereadRow(before, id);
      const current = rereadRow(after, id);
      return old && current && same(old, current);
    }),
    accounts: accounts.matches.map((old) => pending.accounts?.[old] ?? {}),
    pins: after.pins.map((row, index) => {
      const choice = pending.pins?.[pins.matches[index] ?? -1];
      if (!choice) return {};
      if (row.original.some((id) => changedAccounts.has(id))) {
        changedPins[index] = true;
        return { skip: choice.skip, share: choice.share };
      }
      return choice;
    }),
    roles: roles.matches.map((old, index) => {
      const choice = pending.roles?.[old];
      if (!choice) return {};
      let selection = choice.account;
      if (selection?.startsWith("source:")) {
        const target = accountIndices.get(
          Number(selection.slice("source:".length)),
        );
        selection = target === undefined ? null : `source:${target}`;
      } else if (selection && !nativeAccounts.has(selection)) {
        selection = null;
      }
      const project = choice.project_id;
      const projectRemoved =
        project != null && !after.projects.some((row) => row.id === project);
      if ((choice.account && !selection) || projectRemoved) {
        changedRoles[index] = true;
      }
      return {
        ...choice,
        account: selection,
        // The answer was about the list of an account that is gone.
        take_model:
          choice.account && !selection ? undefined : choice.take_model,
        ...(projectRemoved ? { ...noAnswers, project_id: null } : {}),
      };
    }),
  };
  return {
    choices,
    changes: {
      accounts: accounts.matches.map((old) => old < 0),
      pins: changedPins,
      roles: changedRoles,
      removed: [
        ...accounts.removed.map((row) => row.label),
        ...pins.removed.map((row) => row.name),
        ...roles.removed.map((row) => row.title),
      ],
    },
  };
}

function update<T extends object>(
  list: T[] | undefined,
  index: number,
  change: T,
): T[] {
  const rows = Array.from(
    { length: Math.max(index + 1, list?.length ?? 0) },
    (_, i) => list?.[i] ?? ({} as T),
  );
  rows[index] = { ...rows[index], ...change };
  return rows;
}

function problem(cause: unknown): Problem {
  if (cause instanceof CoreError) {
    const details = cause.payload.details;
    if (typeof details?.reason === "string") {
      return {
        reason: details.reason,
        file: typeof details.file === "string" ? details.file : undefined,
        field: typeof details.field === "string" ? details.field : undefined,
      };
    }
  }
  return { reason: "failed" };
}

function reason(key: string, client?: Common_AccountClient | null): string {
  const words = Object.hasOwn(text.reasons, key)
    ? text.reasons[key as keyof typeof text.reasons]
    : text.reasons.failed;
  return typeof words === "function"
    ? words(client ? strings.accounts.clients[client] : undefined)
    : words;
}

/** What the import does with the role's answer language, named in the file. */
function languageLine(
  role: string,
  found: NonNullable<Preview["roles"][number]["language"]>,
  program?: string,
): string {
  const words = text.language;
  switch (found.status) {
    case "copied":
      return words.copied(languageName(found.answer_language));
    case "kept":
      return words.kept(languageName(found.answer_language));
    case "unknown":
      return words.unknown(role);
    case "client_unavailable":
      return words.clientUnavailable(program);
  }
}

function disposition(key: string): string {
  return Object.hasOwn(text.dispositions, key)
    ? text.dispositions[key as keyof typeof text.dispositions]
    : key;
}

function percentage(value: number | null | undefined): string {
  return value == null ? text.keep : strings.percentOf(value);
}

/** A field of the source files, as its file and place. */
function FieldPath(props: { path: string }) {
  return (
    <code>
      <For each={props.path.split("/")}>
        {(segment, index) => (
          <>
            <Show when={index() > 0}>
              /<wbr />
            </Show>
            {segment}
          </>
        )}
      </For>
    </code>
  );
}

/** Plain words for a rule that is named inside a block of the source files. */
function fieldWords(path: string): string | undefined {
  const words = text.fields;
  switch (path.split("/").at(-1)) {
    case "noClaudeReviews":
      return words.noClaudeReviews;
    case "standingAstra":
      return words.standingAstra;
    case "grantOnly":
      return words.grantOnly;
    case "budgetUsd":
    case "taskCapUsd":
    case "projectCaps":
    case "weeklyMax":
    case "perTaskMax":
      return words.ceiling;
    case "exclude":
      return words.exclude;
    case "notes":
      return path === "compact.json/duty/notes" ? words.dutyNotes : undefined;
  }
}

function FieldList(props: { fields: string[] }) {
  return (
    <ul>
      <For each={props.fields}>
        {(field) => (
          <li>
            <FieldPath path={field} />
            <Show when={fieldWords(field)}>{(words) => <p>{words()}</p>}</Show>
          </li>
        )}
      </For>
    </ul>
  );
}

/** A choice of a row under its label; the first option leaves it open. */
function ImportChoice<T extends string>(props: {
  label: string;
  value: T | null | undefined;
  open?: string;
  options: DropdownOption<T | "">[];
  change: (value: T | null) => void;
}) {
  const id = createUniqueId();
  return (
    <div class="project-account-field">
      <label for={id}>{props.label}</label>
      <Dropdown<T | "">
        id={id}
        label={props.label}
        value={props.value ?? ""}
        options={[
          { value: "", label: props.open ?? text.choose },
          ...props.options,
        ]}
        onChange={(value) => props.change(value === "" ? null : value)}
      />
    </div>
  );
}

/** Two answers to one difference between the router and ADE; neither is chosen beforehand. */
function ImportAnswer(props: {
  legend: string;
  describedBy?: string;
  take: string;
  keep: string;
  value: boolean | undefined;
  change: (take: boolean) => void;
}) {
  const name = createUniqueId();
  return (
    <fieldset class="import-answer" aria-describedby={props.describedBy}>
      <legend class="visually-hidden">{props.legend}</legend>
      <For each={[true, false]}>
        {(take) => (
          <label>
            <input
              type="radio"
              name={name}
              checked={props.value === take}
              onChange={() => props.change(take)}
            />
            <span>{take ? props.take : props.keep}</span>
          </label>
        )}
      </For>
    </fieldset>
  );
}

type Rule = NonNullable<Preview["rules"]>["rows"][number];
type Effort = Extract<Rule, { rule: "effort" }>["efforts"][number];
type Reserve = Extract<Rule, { rule: "claude_reserve" }>["router"];

/** Zero new sessions is the one value of the router that the policy cannot hold. */
function ruleAsked(row: Rule): boolean {
  return row.rule !== "burst" || row.router !== null;
}

function effortName(client: Effort["client"]): string {
  if (client === null) return "Fable";
  return client === "claude_code"
    ? strings.team.clients.claude
    : strings.accounts.clients[client];
}

function reserveValue(reserve: Reserve): string {
  if (!reserve.enabled) return text.rules.reserveOff;
  return text.rules.reserveOn(
    reserve.stay_kinds
      .map((kind) =>
        strings.core.pickPolicy.kinds[kind].toLocaleLowerCase(language()),
      )
      .join(", "),
  );
}

/** A rule in words: its name, both values, and what the person should know before choosing. */
function ruleWords(row: Rule): {
  title: string;
  now: string;
  router?: string;
  help: string[];
} {
  const words = text.rules;
  switch (row.rule) {
    case "fable": {
      const value = (allowed: boolean) =>
        allowed ? words.allowed : words.notAllowed;
      return {
        title: words.fable,
        now: value(row.current),
        router: value(row.router),
        help: [],
      };
    }
    case "effort": {
      const line = (level: (entry: Effort) => string) =>
        row.efforts
          .map((entry) => `${effortName(entry.client)} ${level(entry)}`)
          .join(", ");
      const missing = row.efforts.flatMap((entry) => entry.router_level ?? []);
      return {
        title: words.effort,
        now: line((entry) => entry.current),
        router: line((entry) => entry.router_level ?? entry.router),
        help: [...new Set(missing)].map(words.noLevel),
      };
    }
    case "claude_reserve":
      return {
        title: words.claudeReserve,
        now: reserveValue(row.current),
        router: reserveValue(row.router),
        help: [],
      };
    case "burst": {
      const now = row.current.join(", ");
      return row.router === null
        ? { title: words.burst, now, help: [words.burstNone] }
        : {
            title: words.burst,
            now,
            router: String(row.router),
            help: [words.burstHelp],
          };
    }
    case "account_reserve":
      return {
        title: words.accountReserve(row.label),
        now: words.reserveAmount(row.current),
        router: words.reserveAmount(row.router),
        help: row.router > 0 ? [words.accountReserveHelp(row.router)] : [],
      };
    case "project_pause": {
      const value = (paused: boolean) => (paused ? words.paused : words.active);
      return {
        title: words.project(row.name),
        now: value(row.current),
        router: value(row.router),
        help: [words.pauseHelp],
      };
    }
  }
}

/** The router's rules beside the pick policy's. A rule is written only when it is taken. */
function ImportRules(props: {
  rules: NonNullable<Preview["rules"]>;
  choices: Choices["rules"];
  change: (id: string, take: boolean) => void;
}) {
  const words = text.rules;
  return (
    <>
      <h3>{words.title}</h3>
      <Show
        when={!props.rules.damaged}
        fallback={<p class="accounts-warning">{words.damaged}</p>}
      >
        <p>{words.intro}</p>
        <For each={props.rules.rows}>
          {(row) => {
            const rule = ruleWords(row);
            return (
              <article class="import-row">
                <h4>{rule.title}</h4>
                <Show when={rule.now}>
                  <p>{words.now(rule.now)}</p>
                </Show>
                <Show when={rule.router}>
                  {(value) => <p>{words.router(value())}</p>}
                </Show>
                <For each={rule.help}>
                  {(line) => <p class="muted">{line}</p>}
                </For>
                <Show when={ruleAsked(row)}>
                  <ImportAnswer
                    legend={rule.title}
                    take={text.take}
                    keep={text.keepOwn}
                    value={
                      props.choices?.find((choice) => choice.id === row.id)
                        ?.take
                    }
                    change={(take) => props.change(row.id, take)}
                  />
                </Show>
              </article>
            );
          }}
        </For>
      </Show>
    </>
  );
}

type RoleRow = Preview["roles"][number];
type RoleModel = NonNullable<RoleRow["model"]>;

/** A model and an effort in one phrase; a role without either runs at its client's default. */
function modelPair(model: string | null, effort: string | null): string {
  return text.model.pair(model && modelName(model), effort);
}

/** The preview looked at the role that the project and the key name now. */
function sameTarget(row: RoleRow, choice: RoleChoice | undefined) {
  return (
    (choice?.key ?? row.key) === row.key &&
    (choice?.project_id ?? row.project_id) === row.project_id
  );
}

/** The preview checked the file's model against the role and the account the row shows now. */
function modelChecked(row: RoleRow, choice: RoleChoice | undefined) {
  return (
    sameTarget(row, choice) &&
    row.selected_account != null &&
    row.selected_account === choice?.account &&
    !choice.by_plan &&
    (!row.issue ||
      row.issue === "choose_role_model" ||
      row.issue === "role_occupied")
  );
}

/** Whether the role's model waits for the person: it differs, or its client does not list it. */
function modelAsked(row: RoleRow, choice: RoleChoice | undefined) {
  const model = row.model;
  if (!model || choice?.skip || !modelChecked(row, choice)) return false;
  if (model.outcome === "unchanged") return false;
  return row.disposition !== "new" || model.status === "not_listed";
}

/** The model and effort of the router's role beside those the role has. */
function ImportModel(props: {
  row: RoleRow;
  model: RoleModel;
  client: string;
  choice: RoleChoice | undefined;
  change: (take: boolean) => void;
}) {
  const words = text.model;
  const id = createUniqueId();
  const existing = () => props.row.disposition !== "new";
  const checked = () => modelChecked(props.row, props.choice);
  const missing = () => checked() && props.model.status === "not_listed";
  const differs = () => existing() && props.model.outcome !== "unchanged";
  return (
    <>
      <Show
        when={differs()}
        fallback={
          <p id={`${id}-router`} {...modelIdAttributes(props.model.model)}>
            {words.row(
              props.model.model && modelName(props.model.model),
              props.model.effort,
            )}
          </p>
        }
      >
        <p id={`${id}-now`} {...modelIdAttributes(props.model.current_model)}>
          {words.now(
            modelPair(props.model.current_model, props.model.current_effort),
          )}
        </p>
        <p id={`${id}-router`} {...modelIdAttributes(props.model.model)}>
          {words.router(modelPair(props.model.model, props.model.effort))}
        </p>
      </Show>
      <Show when={missing()}>
        <p class="accounts-warning">{words.notListed(props.client)}</p>
      </Show>
      <Show
        when={
          checked() && props.model.model && props.model.status === "not_checked"
        }
      >
        <p class="muted">{words.notChecked}</p>
      </Show>
      <Show when={checked() && props.model.effort_unsupported}>
        <p class="accounts-warning">
          {words.effortUnsupported(props.client, props.model.effort ?? "")}
        </p>
      </Show>
      <Show when={modelAsked(props.row, props.choice)}>
        <ImportAnswer
          legend={words.question(props.row.title)}
          describedBy={differs() ? `${id}-now ${id}-router` : `${id}-router`}
          take={existing() ? text.take : words.startWith}
          keep={existing() ? text.keepOwn : words.clientDefault(props.client)}
          value={props.choice?.take_model}
          change={props.change}
        />
      </Show>
    </>
  );
}

type RoleReread = NonNullable<RoleRow["reread"]>;
type Refused = RoleReread["refused"][number];
type ProjectReread = NonNullable<Preview["rereads"]>[number];

function FileNames(props: { files: string[] }) {
  return (
    <For each={props.files}>
      {(file, index) => (
        <>
          {index() > 0 ? ", " : ""}
          <FieldPath path={file} />
        </>
      )}
    </For>
  );
}

/** The files of the router's list that ADE cannot use, each with the reason. */
function RefusedFiles(props: { files: Refused[] }) {
  const words = text.reread;
  return (
    <For each={props.files}>
      {(entry) => (
        <p class="muted">
          {entry.reason === "not_markdown" ? (
            words.notMarkdown(entry.file)
          ) : (
            <>
              <FieldPath path={entry.file} />:{" "}
              {entry.reason === "outside"
                ? words.outside
                : entry.reason === "native"
                  ? words.native
                  : words.missing}
            </>
          )}
        </p>
      )}
    </For>
  );
}

/** The preview read the list for the role, the account and the seat the row shows now. */
function rereadChecked(row: RoleRow, choice: RoleChoice | undefined) {
  if (
    !sameTarget(row, choice) ||
    (row.standing != null &&
      (choice?.standing ?? row.standing) !== row.standing)
  )
    return false;
  return choice?.by_plan
    ? row.by_plan === true
    : row.selected_account != null && row.selected_account === choice?.account;
}

/** The two files a role rereads after a compaction, out of the router's list. */
function ImportReread(props: {
  row: RoleRow;
  reread: RoleReread;
  choice: RoleChoice | undefined;
  change: (reread: NonNullable<RoleChoice["reread"]>) => void;
}) {
  const words = text.reread;
  const chosen = () => ({
    corrections: props.reread.corrections,
    restart: props.reread.restart,
    ...props.choice?.reread,
  });
  const left = () =>
    props.reread.files.filter(
      (file) => file !== chosen().corrections && file !== chosen().restart,
    );
  const file = (key: "corrections" | "restart") => (
    <ImportChoice
      label={
        key === "corrections"
          ? strings.control.role.correctionsPath
          : strings.control.role.restartPath
      }
      value={chosen()[key]}
      open={words.notChosen}
      options={props.reread.files
        .filter(
          (name) =>
            name !== chosen()[key === "restart" ? "corrections" : "restart"],
        )
        .map((name) => ({ value: name, label: name }))}
      change={(value) => props.change({ ...chosen(), [key]: value })}
    />
  );
  return (
    <>
      <h5>{strings.control.role.compactionSettings}</h5>
      <Show
        when={
          props.reread.status !== "client_unavailable" &&
          props.reread.status !== "seat_unavailable"
        }
      >
        <p class="muted">{strings.control.projectCompaction.intro}</p>
      </Show>
      <Switch>
        <Match when={props.reread.status === "client_unavailable"}>
          <p class="muted">
            {words.client(strings.accounts.clients[props.reread.client])}
          </p>
        </Match>
        <Match when={props.reread.status === "seat_unavailable"}>
          <p class="muted">{words.standingOnly}</p>
        </Match>
        <Match when={props.reread.status === "kept"}>
          <p>
            <FileNames
              files={[props.reread.corrections, props.reread.restart].flatMap(
                (name) => name ?? [],
              )}
            />
          </p>
          <p class="muted">{words.kept}</p>
        </Match>
        <Match when={true}>
          {file("corrections")}
          {file("restart")}
          <p
            class={
              chosen().corrections && chosen().restart
                ? "muted"
                : "accounts-warning"
            }
          >
            {props.reread.limit != null
              ? words.tooLong(props.reread.limit)
              : chosen().corrections && chosen().restart
                ? words.enabled(strings.control.role.compactionSettings)
                : words.incomplete}
          </p>
          <Show when={left().length > 0}>
            <p class="muted">
              {words.left} <FileNames files={left()} />
            </p>
          </Show>
          <RefusedFiles files={props.reread.refused} />
        </Match>
      </Switch>
    </>
  );
}

function rereadAsked(row: ProjectReread): boolean {
  return row.differs && row.limit == null;
}

/** The files every role of a project rereads: those ADE has beside the router's. */
function ImportProjectFiles(props: {
  row: ProjectReread;
  take: boolean | undefined;
  change: (take: boolean) => void;
}) {
  const words = text.reread;
  const rulesDiffer = () =>
    props.row.current_rules.join("\n") !== props.row.rules.join("\n");
  const decisionsDiffer = () =>
    props.row.current_decisions !== props.row.decisions;
  const files = (rules: string[], decisions: string | null) => (
    <>
      <Show when={rulesDiffer()}>
        <Show when={rules.length > 0} fallback={words.none}>
          <FileNames files={rules} />
        </Show>
      </Show>
      <Show when={decisionsDiffer()}>
        {rulesDiffer() ? "; " : ""}
        <Show when={decisions} fallback={words.noDecisions}>
          {(file) => (
            <>
              {words.decisions} <FieldPath path={file()} />
            </>
          )}
        </Show>
      </Show>
    </>
  );
  return (
    <article class="import-row">
      <h4>{words.project(props.row.name)}</h4>
      <Show when={props.row.differs}>
        <p>
          {text.rules.now("")}
          {files(props.row.current_rules, props.row.current_decisions)}
        </p>
        <p>
          {text.rules.router("")}
          {files(props.row.rules, props.row.decisions)}
        </p>
      </Show>
      <RefusedFiles files={props.row.refused} />
      <Show when={props.row.limit != null}>
        <p class="accounts-warning">{words.tooLong(props.row.limit ?? 0)}</p>
      </Show>
      <Show when={rereadAsked(props.row)}>
        <p class="muted">{words.whole}</p>
        <p class="muted">
          {words.projectHelp(strings.control.role.compactionSettings)}
        </p>
        <ImportAnswer
          legend={words.project(props.row.name)}
          take={text.take}
          keep={text.keepOwn}
          value={props.take}
          change={props.change}
        />
      </Show>
    </article>
  );
}

type Pin = Preview["pins"][number];
type SourceAccount = Preview["accounts"][number];

function omissionReason(code: string, account?: SourceAccount) {
  if (code === "in_overflow") return text.keptInOverflow;
  if (code === "zero_ceiling") return text.zeroCeiling;
  if (code === "duplicate") return text.duplicateAccount;
  if (!account) return text.missingAccount;
  if (account.disposition === "deferred") return text.deferredAccount;
  if (account.disposition === "skipped") return text.skippedAccount;
  return account.issue
    ? reason(account.issue, account.client)
    : text.noCandidate;
}

function pinStatus(
  row: Pin,
  choice: PinChoice | undefined,
  pendingReview: boolean,
) {
  if (choice?.skip || row.disposition === "skipped") return "pinSkip";
  if (
    !choice?.apply ||
    !row.project_id ||
    !row.reduced.length ||
    (row.issue && !(row.issue === "confirm_reduced_pin" && choice.reduced))
  )
    return "pinKeep";
  if (row.disposition !== "unchanged") return "pinUpdate";
  return pendingReview ? "pinPendingReview" : "pinUnchanged";
}

type Held = Pick<Common_Account, "client" | "kind" | "label">;

function ImportPlan(props: {
  accountLabel: (source: string) => string;
  /** The source account's client and kind, where the import knows them. */
  held: (source: string) => Held | undefined;
  plan: NonNullable<Pin["plan"]>;
  currentShare: number | null;
  willSave: boolean;
  choice?: PinChoice;
  onQuotaInput: () => void;
  update: (choice: Partial<PinChoice>) => void;
}) {
  const disabled = () => !props.choice?.apply || props.choice.skip;
  const switching = () => props.choice?.auto_move ?? props.plan.auto_move;
  function updateQuota(quota: Quota) {
    props.update({
      quotas: [
        ...(props.choice?.quotas ?? []).filter(
          (entry) => entry.source_id !== quota.source_id,
        ),
        quota,
      ],
    });
  }
  return (
    <section
      class="import-plan"
      onInput={(event) => {
        if (
          event.target instanceof HTMLInputElement &&
          event.target.type === "number"
        )
          props.onQuotaInput();
      }}
    >
      <strong>{text.byKind}</strong>
      <dl class="import-candidates">
        <For each={props.plan.candidates}>
          {(candidate) => (
            <div>
              <dt>{strings.core.pickPolicy.kinds[candidate.kind]}</dt>
              <dd>
                {candidate.accounts.join(" → ") ||
                  (candidate.kind === "review"
                    ? strings.accounts.plan.reviewSubject
                    : text.noCandidate)}
                <Show when={candidate.model}>
                  {(model) => <span class="muted"> · {model()}</span>}
                </Show>
              </dd>
              <Show
                when={
                  candidate.kind === "standing" && !candidate.accounts.length
                }
              >
                <dd class="import-role-help">
                  {candidate.policy_clients?.length
                    ? text.standingHelp(
                        new Intl.ListFormat(language(), {
                          type: "disjunction",
                        }).format(
                          candidate.policy_clients.map(
                            (client) => strings.accounts.clients[client],
                          ),
                        ),
                        props.willSave,
                      )
                    : text.standingFallback(props.willSave)}
                </dd>
              </Show>
            </div>
          )}
        </For>
      </dl>
      <p class="muted">{text.candidateNote}</p>
      <strong>
        {props.willSave
          ? props.plan.managed
            ? text.keepPlan
            : text.adoptPlan
          : text.proposedPlan}
      </strong>
      <Show
        when={
          props.willSave && !props.plan.managed && props.currentShare != null
        }
      >
        <p>{text.oldShare(percentage(props.currentShare))}</p>
      </Show>
      <label>
        <input
          type="checkbox"
          checked={switching()}
          disabled={disabled()}
          onChange={(event) =>
            props.update({
              auto_move: event.currentTarget.checked,
            })
          }
        />
        {strings.accounts.plan.automatic}
      </label>
      <p>
        {props.willSave
          ? text.switchChange(props.plan.current_auto_move, switching())
          : text.switchPreview(switching())}
      </p>
      <Show when={props.willSave && switching()}>
        <p>{strings.accounts.plan.handover}</p>
      </Show>
      <For each={props.plan.quotas}>
        {(quota) => {
          const label = () => props.accountLabel(quota.source_id);
          const current = () =>
            props.choice?.quotas?.find(
              (entry) => entry.source_id === quota.source_id,
            ) ?? quota;
          return (
            <div class="import-quota">
              <strong>
                {label()}
                <Show when={label() !== quota.source_id}>
                  <small class="muted"> ({quota.source_id})</small>
                </Show>
              </strong>
              <PercentField
                label={strings.accounts.plan.weekly}
                value={current().limit_share_percent}
                disabled={disabled()}
                change={(value) =>
                  updateQuota({
                    ...current(),
                    limit_share_percent: value,
                  })
                }
              />
              <PercentField
                label={strings.accounts.plan.short}
                value={current().five_hour_share_percent}
                disabled={disabled()}
                change={(value) =>
                  updateQuota({
                    ...current(),
                    five_hour_share_percent: value,
                  })
                }
              />
              <Show
                when={rowNote(props.held(quota.source_id), [
                  current().limit_share_percent,
                  current().five_hour_share_percent,
                ])}
              >
                {(note) => <p class="muted">{note()}</p>}
              </Show>
            </div>
          );
        }}
      </For>
    </section>
  );
}

/** Counts of 0 say nothing beside another line of the same receipt. */
function receiptShown(receipt: Receipt): boolean {
  return (
    receipt.accounts + receipt.pins + receipt.roles > 0 ||
    !(receipt.rules || receipt.languages?.length || receipt.permissions?.length)
  );
}

/** What became of the rules, which are written after everything else. */
function SavedRules(props: {
  rules: NonNullable<Receipt["rules"]>;
  busy: boolean;
  retry: () => void;
}) {
  const words = text.rules;
  return (
    <Show
      when={props.rules.state !== "saved"}
      fallback={<p role="status">{words.saved(props.rules.count)}</p>}
    >
      <p class="accounts-warning" role="alert">
        {words.notSaved}
      </p>
      <Show
        when={props.rules.state === "not_saved"}
        fallback={
          <p>
            {props.rules.state === "changed" ? words.changed : words.expired}
          </p>
        }
      >
        <button
          type="button"
          class="primary"
          disabled={props.busy}
          onClick={() => props.retry()}
        >
          {words.saveAgain}
        </button>
      </Show>
    </Show>
  );
}

export function AccountImport(props: {
  core: CoreActions;
  actions: AccountActions;
}) {
  const title = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  const [paths, setPaths] = createSignal({ accounts: "", compact: "" });
  const [choices, setChoices] = createSignal<Choices>({});
  const [preview, setPreview] = createSignal<Preview>();
  const accountsBySource = createMemo(
    () =>
      new Map(preview()?.accounts.map((row) => [row.source_id, row] as const)),
  );
  const inert = () => preview()?.without_effect ?? [];
  const skipped = () =>
    preview()?.not_imported.filter((field) => !inert().includes(field)) ?? [];
  const accountLabel = (source: string) =>
    accountsBySource().get(source)?.label || source;
  const held = (source: string) => {
    const row = accountsBySource().get(source);
    return row?.client
      ? {
          client: row.client,
          kind: row.kind ?? ("subscription" as const),
          label: row.label || source,
        }
      : undefined;
  };
  /** The differences that still wait for an answer; the import cannot be confirmed before. */
  const unanswered = createMemo(() => {
    const roles = preview()?.roles.filter((row, index) => {
      const choice = choices().roles?.[index];
      return modelAsked(row, choice) && choice?.take_model === undefined;
    });
    const rules = preview()?.rules?.rows.filter(
      (row) =>
        ruleAsked(row) &&
        !choices().rules?.some((choice) => choice.id === row.id),
    );
    const rereads = preview()?.rereads?.filter(
      (row) =>
        rereadAsked(row) &&
        !choices().rereads?.some((choice) => choice.id === row.project_id),
    );
    return (roles?.length ?? 0) + (rules?.length ?? 0) + (rereads?.length ?? 0);
  });
  const [receipt, setReceipt] = createSignal<Receipt>();
  const [defaultOffers, setDefaultOffers] = createSignal<Preview["accounts"]>(
    [],
  );
  const [failure, setFailure] = createSignal<Problem>();
  const [busy, setBusy] = createSignal(false);
  const answer = createAnswerView(failure, busy);
  const [dirty, setDirty] = createSignal(false);
  const [pendingPinReviews, setPendingPinReviews] = createSignal(
    new Set<number>(),
  );
  const [changes, setChanges] =
    createSignal<ReturnType<typeof restoreChoices>["changes"]>();
  let baseline: Preview | undefined;

  function edit(next: Choices) {
    setChoices(next);
    setDirty(true);
  }
  function markPlanPending(index: number) {
    if (preview()?.pins[index]?.disposition === "unchanged")
      setPendingPinReviews((pending) =>
        pending.has(index) ? pending : new Set(pending).add(index),
      );
  }
  function account(index: number, choice: Partial<AccountChoice>) {
    // A changed mapping can remove a row or point a quota at a different home.
    const source = preview()?.accounts[index]?.source_id;
    const remapped =
      "skip" in choice ||
      "kind" in choice ||
      "replacement" in choice ||
      ("ceiling" in choice &&
        (choice.ceiling === 0 || preview()?.accounts[index]?.ceiling === 0)) ||
      "reviewed" in choice;
    const pins = choices().pins?.map((pin, i) => {
      if (
        !remapped ||
        !source ||
        !preview()?.pins[i]?.original.includes(source)
      )
        return pin;
      markPlanPending(i);
      return {
        ...pin,
        apply: false,
        reduced: false,
        quotas: pin.quotas?.filter((row) => row.source_id !== source),
      };
    });
    edit({
      ...choices(),
      pins,
      accounts: update(choices().accounts, index, choice),
    });
  }
  function pin(index: number, choice: Partial<PinChoice>) {
    edit({ ...choices(), pins: update(choices().pins, index, choice) });
  }
  function editPlan(index: number, choice: Partial<PinChoice>) {
    markPlanPending(index);
    pin(index, choice);
  }
  function role(index: number, choice: Partial<RoleChoice>) {
    const row = preview()?.roles[index];
    const old = choices().roles?.[index];
    const other =
      ("key" in choice && choice.key !== (old?.key ?? row?.key)) ||
      ("project_id" in choice &&
        choice.project_id !== (old?.project_id ?? row?.project_id));
    edit({
      ...choices(),
      roles: update(
        choices().roles,
        index,
        other ? { ...choice, ...noAnswers } : choice,
      ),
    });
  }
  function rule(id: string, take: boolean) {
    const others = choices().rules?.filter((choice) => choice.id !== id) ?? [];
    edit({ ...choices(), rules: [...others, { id, take }] });
  }
  function projectFiles(id: string, take: boolean) {
    const others =
      choices().rereads?.filter((choice) => choice.id !== id) ?? [];
    edit({ ...choices(), rereads: [...others, { id, take }] });
  }
  function cancelPreview() {
    const previous = preview();
    setPreview(undefined);
    if (previous) release(previous);
  }
  function release(previous: Preview) {
    void props.actions
      .importCancel({ preview_id: previous.preview_id })
      .catch(() => undefined);
  }
  function resetChoices() {
    baseline = undefined;
    setChanges(undefined);
    setChoices({});
  }
  function close() {
    cancelPreview();
    resetChoices();
    setPaths({ accounts: "", compact: "" });
    setReceipt(undefined);
    setDefaultOffers([]);
    setFailure(undefined);
  }
  async function pick(name: "accounts" | "compact") {
    setBusy(true);
    try {
      const path = await pickJsonFile(text.selectFile(`${name}.json`));
      if (path) {
        cancelPreview();
        resetChoices();
        setPaths({ ...paths(), [name]: path });
        setFailure(undefined);
      }
    } catch (cause) {
      setFailure(problem(cause));
    } finally {
      setBusy(false);
    }
  }
  function requestPreview(previous?: Preview, decisions: Choices = choices()) {
    const files = paths();
    return props.actions.importPreview({
      accounts_path: files.accounts,
      compact_path: files.compact,
      previous_preview_id: previous?.preview_id,
      choices: decisions,
    });
  }
  function showPreview(next: Preview) {
    cancelPreview();
    setPendingPinReviews(new Set<number>());
    setPreview(next);
    setDirty(false);
  }
  async function refreshPreview() {
    const fresh = await requestPreview(undefined, {});
    if (!baseline) {
      baseline = fresh;
      showPreview(fresh);
      return;
    }
    const restored = restoreChoices(baseline, fresh, choices());
    try {
      const next = await requestPreview(fresh, restored.choices);
      const asked = askAgain(preview(), next, restored);
      baseline = fresh;
      setChoices(asked.choices);
      setChanges(asked.changes);
      showPreview(next);
      // This preview still counts with the answer that was taken back.
      if (asked.again) setDirty(true);
    } finally {
      release(fresh);
    }
  }
  async function review() {
    setBusy(true);
    setFailure(undefined);
    try {
      const previous = preview();
      const next = await requestPreview(previous);
      // A shortened list can change again while the account choices are edited.
      // Ask for approval of the exact order now shown.
      const changed = next.pins.map(
        (row, i) =>
          choices().pins?.[i]?.apply &&
          JSON.stringify(previous?.pins[i]?.reduced) !==
            JSON.stringify(row.reduced),
      );
      if (changed.some(Boolean)) {
        setChoices({
          ...choices(),
          pins: choices().pins?.map((choice, i) => (changed[i] ? {} : choice)),
        });
        showPreview(next);
        setDirty(true);
        return;
      }
      baseline ??= next;
      showPreview(next);
    } catch (cause) {
      setDirty(true);
      const error = problem(cause);
      if (
        error.reason === "destination_changed" ||
        error.reason === "source_changed" ||
        error.reason === "preview_expired"
      ) {
        try {
          await refreshPreview();
        } catch (refreshError) {
          setFailure(problem(refreshError));
        }
      } else {
        setFailure(error);
      }
    } finally {
      setBusy(false);
    }
  }
  /** The core needs the preview for another try at the rules file, so it stays until then. */
  function settle(result: Receipt) {
    setReceipt(result);
    if (result.rules?.state !== "not_saved") cancelPreview();
  }
  async function saveRules() {
    const current = preview();
    if (!current) return;
    setBusy(true);
    setFailure(undefined);
    try {
      settle(
        await props.actions.importConfirm({ preview_id: current.preview_id }),
      );
    } catch (cause) {
      setFailure(problem(cause));
    } finally {
      setBusy(false);
    }
  }
  async function confirm() {
    const current = preview();
    if (!current?.ready || dirty() || unanswered()) return;
    const accounts = props.actions.list();
    const candidates = current.accounts.filter(
      (row) =>
        row.disposition === "new" &&
        row.kind === "subscription" &&
        row.home &&
        row.client &&
        paidDefault(accounts, row.client),
    );
    setBusy(true);
    setFailure(undefined);
    try {
      const result = await props.actions.importConfirm({
        preview_id: current.preview_id,
      });
      if (result.accounts > 0) setDefaultOffers(candidates);
      settle(result);
    } catch (cause) {
      const error = problem(cause);
      if (
        ["source_changed", "destination_changed", "preview_expired"].includes(
          error.reason,
        )
      ) {
        setDirty(true);
        try {
          await refreshPreview();
        } catch (refreshError) {
          setFailure(problem(refreshError));
        }
      } else {
        setFailure(error);
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <button type="button" class="quiet" onClick={() => dialog?.showModal()}>
        {text.title}
      </button>
      <dialog
        class="core-dialog account-import"
        aria-labelledby={title}
        ref={(element) => (dialog = element)}
        onCancel={(event) => {
          if (busy()) event.preventDefault();
        }}
        onClose={close}
      >
        <form
          class="core-form"
          onSubmit={(event) => {
            event.preventDefault();
            void review();
          }}
        >
          <h2 id={title}>{text.title}</h2>
          <Show
            when={receipt()}
            fallback={
              <>
                <p>{text.intro}</p>
                <fieldset disabled={busy()} class="import-files">
                  <For each={["accounts", "compact"] as const}>
                    {(name) => (
                      <div>
                        <button
                          type="button"
                          class="quiet"
                          onClick={() => void pick(name)}
                        >
                          {text.selectFile(`${name}.json`)}
                        </button>
                        <Show when={paths()[name]}>
                          <code>{paths()[name]}</code>
                        </Show>
                      </div>
                    )}
                  </For>
                </fieldset>
                <Show when={preview()}>
                  {(result) => (
                    <fieldset
                      class="import-review"
                      disabled={busy()}
                      onInput={() => setDirty(true)}
                    >
                      <p>{text.homePolicy}</p>
                      <p>{text.deferred}</p>
                      <Show when={inert().length > 0}>
                        <section
                          class="accounts-warning import-fields"
                          aria-labelledby={`${title}-rules`}
                        >
                          <strong id={`${title}-rules`}>
                            {text.withoutEffect}
                          </strong>
                          <p>{text.withoutEffectHelp}</p>
                          <FieldList fields={inert()} />
                        </section>
                      </Show>
                      <Show when={skipped().length > 0}>
                        <details class="import-fields">
                          <summary>
                            <span>{text.notImported}</span>{" "}
                            <span class="muted">{skipped().length}</span>
                          </summary>
                          <FieldList fields={skipped()} />
                        </details>
                      </Show>
                      <Show when={changes()}>
                        {(changed) => (
                          <div role="status">
                            <p>{text.refreshed}</p>
                            <Show when={changed().removed.length > 0}>
                              <p>
                                {text.removed(changed().removed.join(", "))}
                              </p>
                            </Show>
                          </div>
                        )}
                      </Show>
                      <label>
                        <input
                          type="checkbox"
                          checked={choices().holds_reviewed ?? false}
                          onChange={(event) =>
                            edit({
                              ...choices(),
                              holds_reviewed: event.currentTarget.checked,
                            })
                          }
                        />
                        {text.holds}
                      </label>
                      <Show when={result().rules}>
                        {(rules) => (
                          <ImportRules
                            rules={rules()}
                            choices={choices().rules}
                            change={rule}
                          />
                        )}
                      </Show>
                      <h3>{text.accounts}</h3>
                      <For each={result().accounts}>
                        {(row, index) => {
                          const picked = () => choices().accounts?.[index()];
                          /** The client, where the use of its subscriptions is never measured. */
                          const neverMeasured = () =>
                            row.client &&
                            unmeasured({
                              client: row.client,
                              kind: "subscription",
                            })
                              ? row.client
                              : undefined;
                          return (
                            <article class="import-row">
                              <h4>
                                {row.label}
                                <Show when={row.client}>
                                  {(client) => (
                                    <> · {strings.accounts.clients[client()]}</>
                                  )}
                                </Show>
                              </h4>
                              <Show when={changes()?.accounts[index()]}>
                                <p class="accounts-warning">
                                  {text.rowChanged}
                                </p>
                              </Show>
                              <Show when={row.label !== row.source_id}>
                                <code>{row.source_id}</code>
                              </Show>
                              <span>{disposition(row.disposition)}</span>
                              <Show when={row.home}>
                                <code>{row.home}</code>
                              </Show>
                              <Show when={row.issue}>
                                {(issue) => (
                                  <p class="accounts-warning">
                                    {reason(issue(), row.client)}
                                  </p>
                                )}
                              </Show>
                              <Show when={row.disposition !== "deferred"}>
                                <label>
                                  <input
                                    type="checkbox"
                                    checked={picked()?.skip ?? false}
                                    onChange={(event) =>
                                      account(index(), {
                                        skip: event.currentTarget.checked,
                                      })
                                    }
                                  />
                                  {text.skip}
                                </label>
                                <Show when={!picked()?.skip}>
                                  <Show when={row.replacement_required}>
                                    <ImportChoice
                                      label={text.replacement}
                                      value={picked()?.replacement}
                                      options={result()
                                        .account_options.filter(
                                          (item) =>
                                            item.client === "qwen_code" &&
                                            !item.selection.startsWith(
                                              "source:",
                                            ),
                                        )
                                        .map((item) => ({
                                          value: item.selection,
                                          label: `${item.label} · ${item.home}`,
                                        }))}
                                      change={(replacement) =>
                                        account(index(), { replacement })
                                      }
                                    />
                                  </Show>
                                  <Show when={row.review}>
                                    <label>
                                      <input
                                        type="checkbox"
                                        checked={picked()?.reviewed ?? false}
                                        onChange={(event) =>
                                          account(index(), {
                                            reviewed:
                                              event.currentTarget.checked,
                                          })
                                        }
                                      />
                                      {text.reviewPolicy}
                                    </label>
                                  </Show>
                                  <Show
                                    when={
                                      row.disposition !== "reuse" &&
                                      !row.replacement_required
                                    }
                                  >
                                    <label>
                                      {text.label}
                                      <input
                                        type="text"
                                        maxlength={80}
                                        value={picked()?.label ?? row.label}
                                        onInput={(event) =>
                                          account(index(), {
                                            label: event.currentTarget.value,
                                          })
                                        }
                                      />
                                    </label>
                                    <ImportChoice
                                      label={text.kind}
                                      value={picked()?.kind}
                                      options={kinds.map((kind) => ({
                                        value: kind,
                                        label: text.kinds[kind],
                                      }))}
                                      change={(kind) =>
                                        account(index(), { kind })
                                      }
                                    />
                                    <ImportChoice
                                      label={text.overage}
                                      value={picked()?.overage}
                                      options={overages.map((overage) => ({
                                        value: overage,
                                        label: text.overages[overage],
                                      }))}
                                      change={(overage) =>
                                        account(index(), { overage })
                                      }
                                    />
                                    <Show
                                      when={
                                        row.issue === "choose_client_default" ||
                                        picked()?.make_default
                                      }
                                    >
                                      <label>
                                        <input
                                          type="checkbox"
                                          checked={
                                            picked()?.make_default ?? false
                                          }
                                          onChange={(event) =>
                                            account(index(), {
                                              make_default:
                                                event.currentTarget.checked,
                                            })
                                          }
                                        />
                                        {text.makeDefault(
                                          row.client
                                            ? strings.accounts.clients[
                                                row.client
                                              ]
                                            : undefined,
                                        )}
                                      </label>
                                    </Show>
                                  </Show>
                                  <Show
                                    when={
                                      row.disposition === "reuse" &&
                                      row.kind &&
                                      row.overage
                                    }
                                  >
                                    <p>
                                      {text.kinds[row.kind ?? "subscription"]} ·{" "}
                                      {text.overages[row.overage ?? "unknown"]}
                                    </p>
                                  </Show>
                                  <Show when={row.is_default}>
                                    <p>
                                      {text.default(
                                        row.client
                                          ? strings.accounts.clients[row.client]
                                          : undefined,
                                      )}
                                    </p>
                                  </Show>
                                  <Show
                                    when={
                                      (picked()?.kind ?? row.kind) ===
                                      "subscription"
                                    }
                                  >
                                    <Show
                                      when={neverMeasured()}
                                      fallback={
                                        <label>
                                          {text.ceiling}
                                          <input
                                            type="number"
                                            min="0"
                                            max="100"
                                            step="1"
                                            value={picked()?.ceiling ?? ""}
                                            onInput={(event) =>
                                              account(index(), {
                                                ceiling:
                                                  event.currentTarget.value ===
                                                  ""
                                                    ? null
                                                    : event.currentTarget
                                                        .valueAsNumber,
                                              })
                                            }
                                          />
                                        </label>
                                      }
                                    >
                                      {(client) => (
                                        <UnmeasuredCeiling
                                          client={client()}
                                          standing={
                                            picked()?.ceiling == null
                                              ? row.current_ceiling || null
                                              : null
                                          }
                                          paused={picked()?.ceiling === 0}
                                          pause={(on) =>
                                            account(index(), {
                                              ceiling: on ? 0 : null,
                                            })
                                          }
                                        />
                                      )}
                                    </Show>
                                    <p>
                                      {text.change(
                                        percentage(row.current_ceiling),
                                        percentage(row.ceiling),
                                      )}
                                    </p>
                                    <Show
                                      when={
                                        row.switch_ceiling != null &&
                                        !neverMeasured()
                                      }
                                    >
                                      <p>
                                        {text.ceilingHint(
                                          row.switch_ceiling ?? 0,
                                        )}
                                      </p>
                                    </Show>
                                    <Show when={row.paused}>
                                      <p>{text.paused}</p>
                                    </Show>
                                  </Show>
                                </Show>
                              </Show>
                            </article>
                          );
                        }}
                      </For>
                      <h3>{text.pins}</h3>
                      <p>{text.pinPolicy}</p>
                      <For each={result().pins}>
                        {(row, index) => {
                          const picked = () => choices().pins?.[index()];
                          const status = () =>
                            pinStatus(
                              row,
                              picked(),
                              pendingPinReviews().has(index()),
                            );
                          const statusText = () => {
                            const key = status();
                            return key === "pinPendingReview"
                              ? text.pinPendingReview(text.refresh)
                              : text[key];
                          };
                          const excluded = row.omitted?.filter(
                            (item) => item.reason !== "duplicate",
                          );
                          const applyLabel = () => {
                            if (excluded?.length)
                              return text.applyWithout(
                                excluded
                                  .map((item) => accountLabel(item.source_id))
                                  .join(", "),
                              );
                            if (row.omitted?.length) return text.applyOnce;
                            return row.reduced.length < row.original.length
                              ? text.applyReduced
                              : text.applyPin;
                          };
                          return (
                            <article class="import-row">
                              <h4>{row.name}</h4>
                              <Show when={changes()?.pins[index()]}>
                                <p class="accounts-warning">
                                  {text.rowChanged}
                                </p>
                              </Show>
                              <p class="muted" aria-live="polite">
                                {statusText()}
                              </p>
                              <dl class="import-orders">
                                <div>
                                  <dt>{text.sourceOrder}</dt>
                                  <dd>
                                    {row.original.map(accountLabel).join(" → ")}
                                  </dd>
                                </div>
                                <Show
                                  when={
                                    row.project_id &&
                                    (row.plan ||
                                      row.reduced.length ||
                                      row.issue === "pin_empty")
                                  }
                                >
                                  <div>
                                    <dt>{text.currentOrder}</dt>
                                    <dd>
                                      {row.current.join(" → ") ||
                                        (row.plan?.managed
                                          ? text.noAccounts
                                          : text.noPlan)}
                                    </dd>
                                  </div>
                                  <div>
                                    <dt>{text.proposedOrder}</dt>
                                    <dd>
                                      {row.reduced
                                        .map(accountLabel)
                                        .join(" → ") || text.noAccounts}
                                    </dd>
                                  </div>
                                </Show>
                              </dl>
                              <For each={row.omitted}>
                                {(item) => (
                                  <p class="import-omission">
                                    <strong>
                                      {accountLabel(item.source_id)}
                                    </strong>{" "}
                                    {omissionReason(
                                      item.reason,
                                      accountsBySource().get(item.source_id),
                                    )}
                                  </p>
                                )}
                              </For>
                              <Show
                                when={
                                  picked()?.skip &&
                                  row.issue === "confirm_reduced_pin"
                                    ? undefined
                                    : row.issue
                                }
                              >
                                {(issue) => (
                                  <p class="accounts-warning">
                                    {reason(issue())}
                                  </p>
                                )}
                              </Show>
                              <Show when={row.project_id}>
                                <label>
                                  <input
                                    type="checkbox"
                                    checked={picked()?.apply ?? false}
                                    disabled={
                                      picked()?.skip || !row.reduced.length
                                    }
                                    onChange={(event) =>
                                      pin(index(), {
                                        apply: event.currentTarget.checked,
                                        reduced:
                                          event.currentTarget.checked &&
                                          row.reduced.length <
                                            row.original.length,
                                      })
                                    }
                                  />
                                  {applyLabel()}
                                </label>

                                <Show
                                  when={row.plan}
                                  fallback={
                                    <Show
                                      when={
                                        !row.issue &&
                                        row.disposition !== "skipped"
                                      }
                                    >
                                      <label>
                                        {text.share}
                                        <input
                                          type="number"
                                          min="0"
                                          max="100"
                                          step="1"
                                          value={picked()?.share ?? ""}
                                          disabled={picked()?.skip}
                                          onInput={(event) =>
                                            pin(index(), {
                                              share:
                                                event.currentTarget.value === ""
                                                  ? null
                                                  : event.currentTarget
                                                      .valueAsNumber,
                                            })
                                          }
                                        />
                                      </label>
                                      <p>
                                        {text.change(
                                          percentage(row.current_share),
                                          percentage(row.share),
                                        )}
                                      </p>
                                      <Show
                                        when={leftOutNote(
                                          row.reduced.flatMap(
                                            (source) => held(source) ?? [],
                                          ),
                                          picked()?.share ?? row.share,
                                        )}
                                      >
                                        {(note) => (
                                          <p class="muted">{note()}</p>
                                        )}
                                      </Show>
                                    </Show>
                                  }
                                >
                                  {(plan) => (
                                    <ImportPlan
                                      accountLabel={accountLabel}
                                      held={held}
                                      plan={plan()}
                                      currentShare={row.current_share}
                                      willSave={status() === "pinUpdate"}
                                      choice={picked()}
                                      onQuotaInput={() =>
                                        markPlanPending(index())
                                      }
                                      update={(choice) =>
                                        editPlan(index(), choice)
                                      }
                                    />
                                  )}
                                </Show>
                              </Show>
                              <label>
                                <input
                                  type="checkbox"
                                  checked={picked()?.skip ?? false}
                                  onChange={(event) =>
                                    pin(index(), {
                                      skip: event.currentTarget.checked,
                                    })
                                  }
                                />
                                {text.skipPlan}
                              </label>
                            </article>
                          );
                        }}
                      </For>
                      <Show when={result().roles.length > 0}>
                        <h3>{text.roles}</h3>
                      </Show>
                      <For each={result().roles}>
                        {(row, index) => {
                          const picked = () => choices().roles?.[index()];
                          const client = () => {
                            const option = result().account_options.find(
                              (item) => item.selection === picked()?.account,
                            );
                            return option
                              ? strings.accounts.clients[option.client]
                              : "";
                          };
                          return (
                            <article class="import-row">
                              <h4>{row.title}</h4>
                              <Show when={changes()?.roles[index()]}>
                                <p class="accounts-warning">
                                  {text.rowChanged}
                                </p>
                              </Show>
                              <span>
                                {disposition(row.disposition)} ·{" "}
                                {text.seats[row.seat]}
                              </span>
                              <p>
                                {text.session} <code>{row.session_id}</code>
                              </p>
                              <Show when={!picked()?.by_plan && row.model}>
                                {(model) => (
                                  <ImportModel
                                    row={row}
                                    model={model()}
                                    client={client()}
                                    choice={picked()}
                                    change={(take_model) =>
                                      role(index(), { take_model })
                                    }
                                  />
                                )}
                              </Show>
                              <Show when={row.language}>
                                {(found) => (
                                  <p
                                    class={
                                      found().status === "unknown"
                                        ? "accounts-warning"
                                        : undefined
                                    }
                                  >
                                    {languageLine(
                                      row.title,
                                      found(),
                                      client() ||
                                        (row.reread &&
                                          strings.accounts.clients[
                                            row.reread.client
                                          ]),
                                    )}
                                  </p>
                                )}
                              </Show>
                              <Show when={row.permission}>
                                {(permission) => (
                                  <p>
                                    {text.permission.row(
                                      permissionName(permission()),
                                    )}
                                  </p>
                                )}
                              </Show>
                              <Show when={row.issue}>
                                {(issue) => (
                                  <p class="accounts-warning">
                                    {reason(issue())}
                                  </p>
                                )}
                              </Show>
                              <label>
                                <input
                                  type="checkbox"
                                  checked={picked()?.skip ?? false}
                                  onChange={(event) =>
                                    role(index(), {
                                      skip: event.currentTarget.checked,
                                    })
                                  }
                                />
                                {text.skip}
                              </label>
                              <Show
                                when={
                                  !picked()?.skip &&
                                  row.issue !== "source_project_unavailable"
                                }
                              >
                                <Show
                                  when={row.project_id && !picked()?.project_id}
                                  fallback={
                                    <ImportChoice
                                      label={text.project}
                                      value={picked()?.project_id}
                                      options={result().projects.map(
                                        (project) => ({
                                          value: project.id,
                                          label: project.name,
                                        }),
                                      )}
                                      change={(project_id) =>
                                        role(index(), { project_id })
                                      }
                                    />
                                  }
                                >
                                  <p>
                                    {text.project}{" "}
                                    {
                                      result().projects.find(
                                        (project) =>
                                          project.id === row.project_id,
                                      )?.name
                                    }
                                  </p>
                                </Show>
                                <label>
                                  {text.roleKey}
                                  <input
                                    type="text"
                                    value={picked()?.key ?? row.key}
                                    onInput={(event) =>
                                      role(index(), {
                                        key: event.currentTarget.value,
                                      })
                                    }
                                  />
                                </label>
                                <Show when={picked()?.key == null}>
                                  <button
                                    type="button"
                                    class="quiet"
                                    onClick={() =>
                                      role(index(), { key: row.key })
                                    }
                                  >
                                    {text.useKey}
                                  </button>
                                </Show>
                                <Show when={row.standing != null}>
                                  <label>
                                    <input
                                      type="checkbox"
                                      checked={
                                        picked()?.standing ??
                                        row.standing === true
                                      }
                                      onChange={(event) =>
                                        role(index(), {
                                          standing: event.currentTarget.checked,
                                        })
                                      }
                                    />
                                    {text.standing}
                                  </label>
                                  <p class="muted">{text.standingRoleHelp}</p>
                                </Show>
                                <ImportChoice
                                  label={text.roleAccount}
                                  value={
                                    picked()?.by_plan
                                      ? byPlan
                                      : picked()?.account
                                  }
                                  options={[
                                    ...(row.by_plan != null || picked()?.by_plan
                                      ? [{ value: byPlan, label: text.byPlan }]
                                      : []),
                                    ...result().account_options.map(
                                      (option) => ({
                                        value: option.selection,
                                        label: [
                                          option.label,
                                          strings.accounts.clients[
                                            option.client
                                          ],
                                          ...(option.selection ===
                                          row.suggested_account
                                            ? [text.suggested]
                                            : []),
                                        ].join(" · "),
                                      }),
                                    ),
                                  ]}
                                  change={(value) =>
                                    role(index(), {
                                      account: value === byPlan ? null : value,
                                      by_plan: value === byPlan,
                                      take_model: undefined,
                                    })
                                  }
                                />
                                <Show
                                  when={picked()?.by_plan || picked()?.account}
                                >
                                  <p class="muted">
                                    {picked()?.by_plan
                                      ? text.byPlanHelp
                                      : text.ownAccount(row.by_plan != null)}
                                  </p>
                                </Show>
                                <Show
                                  when={
                                    rereadChecked(row, picked()) && row.reread
                                  }
                                >
                                  {(reread) => (
                                    <ImportReread
                                      row={row}
                                      reread={reread()}
                                      choice={picked()}
                                      change={(reread) =>
                                        role(index(), { reread })
                                      }
                                    />
                                  )}
                                </Show>
                              </Show>
                            </article>
                          );
                        }}
                      </For>
                      <Show when={result().rereads?.length}>
                        <h3>{strings.control.role.compactionSettings}</h3>
                        <p class="muted">
                          {strings.control.projectCompaction.intro}
                        </p>
                      </Show>
                      <For each={result().rereads}>
                        {(row) => (
                          <ImportProjectFiles
                            row={row}
                            take={
                              choices().rereads?.find(
                                (choice) => choice.id === row.project_id,
                              )?.take
                            }
                            change={(take) =>
                              projectFiles(row.project_id, take)
                            }
                          />
                        )}
                      </For>
                    </fieldset>
                  )}
                </Show>
                <Show when={preview()}>
                  <p class="muted">{text.reviewHint}</p>
                </Show>
                <Show when={unanswered()}>
                  {(count) => <p role="status">{text.left(count())}</p>}
                </Show>
                <div class="core-form-actions">
                  <button
                    type="submit"
                    class="quiet"
                    disabled={busy() || !paths().accounts || !paths().compact}
                  >
                    {preview() ? text.refresh : text.preview}
                  </button>
                  <Show when={preview()}>
                    <button
                      type="button"
                      class="primary"
                      disabled={
                        busy() ||
                        dirty() ||
                        !preview()?.ready ||
                        unanswered() > 0
                      }
                      onClick={() => void confirm()}
                    >
                      {text.confirm}
                    </button>
                  </Show>
                  <button
                    type="button"
                    class="quiet"
                    disabled={busy()}
                    onClick={() => dialog?.close()}
                  >
                    {text.cancel}
                  </button>
                </div>
                <Show when={failure()}>
                  {(error) => (
                    <p
                      class="accounts-warning press-answer"
                      role="alert"
                      ref={answer.place}
                    >
                      {error().file} {error().field} {reason(error().reason)}
                    </p>
                  )}
                </Show>
              </>
            }
          >
            {(done) => (
              <>
                <Show when={receiptShown(done())}>
                  <p role="status">
                    {text.receipt(done().accounts, done().pins, done().roles)}
                  </p>
                </Show>
                <For each={defaultOffers()}>
                  {(row) => (
                    <Show
                      when={props.actions
                        .list()
                        .find(
                          (account) =>
                            account.client === row.client &&
                            account.home.canonical_path === row.home &&
                            account.kind === "subscription",
                        )}
                    >
                      {(account) => (
                        <DefaultAccountOffer
                          core={props.core}
                          actions={props.actions}
                          account={account()}
                          onDone={() =>
                            setDefaultOffers((offers) =>
                              offers.filter((offer) => offer !== row),
                            )
                          }
                        />
                      )}
                    </Show>
                  )}
                </For>
                <Show when={done().rules}>
                  {(rules) => (
                    <SavedRules
                      rules={rules()}
                      busy={busy()}
                      retry={() => void saveRules()}
                    />
                  )}
                </Show>
                <Show when={failure()}>
                  {(error) => (
                    <p
                      class="accounts-warning press-answer"
                      role="alert"
                      ref={answer.place}
                    >
                      {reason(error().reason)}
                    </p>
                  )}
                </Show>
                <Show when={done().languages?.length}>
                  <p>{text.language.saved}</p>
                  <ul>
                    <For each={done().languages}>
                      {(entry) => (
                        <li>
                          <span translate="no">{entry.title}</span>:{" "}
                          {languageName(entry.answer_language)}
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
                <Show when={done().permissions?.length}>
                  <p>{text.permission.saved}</p>
                  <ul>
                    <For each={done().permissions}>
                      {(entry) => (
                        <li>
                          <span translate="no">{entry.title}</span>:{" "}
                          {permissionName(entry.permission)}
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
                <button
                  type="button"
                  class="quiet"
                  onClick={() => dialog?.close()}
                >
                  {text.close}
                </button>
              </>
            )}
          </Show>
        </form>
      </dialog>
    </>
  );
}
