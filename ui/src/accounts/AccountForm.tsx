// Adding a home, creating an account and changing one (accounts.md 2.3, 2.4,
// 1.3): the questions of 1.4 (spending past the plan), 1.8 (the Claude
// Console sign-in) and 2.5 (another program writing the home) in plain words.
import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
} from "solid-js";
import { ClientName } from "../clients/ClientMark";
import type { AccountActions, CoreActions } from "../data/projects-source";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountGenerator,
  Common_AccountKind,
  Common_AccountOverage,
  Common_account_register_args,
} from "../ipc/wire.generated";
import { ActionError, Progress, createAction } from "../core/parts";
import { strings } from "../strings";
import { paidByKey } from "./clients";
import { accountErrorText } from "./errors";
import { UnmeasuredCeiling } from "./UnmeasuredCeiling";
import { unmeasured } from "./unmeasured";
import { paidDefault } from "./paid-billing";

const text = strings.accounts;
const form = text.form;

type Projection = Common_Account["projection"];

const kinds = ["subscription", "api_key", "prepaid"] as const;
const overages = ["unknown", "none", "possible"] as const;
const projections = ["none", "external", "ade"] as const;

export type AccountFormMode =
  | {
      kind: "register";
      /** A found home; null asks for the path. */
      path: string | null;
      /** Detection's hints for the found home (2.5). */
      generator: Common_AccountGenerator | null;
      /** The client already said a sign-in is there: nothing to sign in to. */
      signedIn?: boolean;
      /** That sign-in is with a key, so there is none to set up. */
      keySet?: boolean;
      /** How it is paid by what the client reports; the person confirms it. */
      proposed?: Common_AccountKind;
    }
  | { kind: "create" }
  | {
      kind: "update";
      account: Common_Account;
      generator: Common_AccountGenerator | null;
    };

interface Answers {
  label: string;
  kind: Common_AccountKind;
  overage: Common_AccountOverage;
  projection: Projection;
  makeDefault: boolean;
}

/** What the form starts with; one press in the wizard takes a folder on it. */
export function firstAnswers(
  client: Common_AccountClient,
  /** Live accounts of the client before this one, and whether one is its default. */
  count: number,
  hasDefault: boolean,
  generator: Common_AccountGenerator | null,
  kind: Common_AccountKind = "subscription",
): Answers {
  const name = text.clients[client];
  return {
    label: count === 0 ? name : `${name} ${count + 1}`,
    kind,
    overage: "unknown",
    projection: generator ? "external" : "none",
    // 1.6: the first account becomes the default. The core counts removed
    // accounts too, so the form asks for it whenever the client has no live
    // one, and offers it checked while the client has no default.
    makeDefault: count === 0 || !hasDefault,
  };
}

/** `account.register` with these answers. */
export function registerArgs(
  client: Common_AccountClient,
  path: string,
  answers: Answers,
): Common_account_register_args {
  return {
    client,
    path,
    label: answers.label,
    kind: answers.kind,
    ...(answers.kind === "subscription" ? { overage: answers.overage } : {}),
    projection: answers.projection,
    ...(answers.makeDefault ? { make_default: true } : {}),
  };
}

/** Where the key of an account that is paid by use goes: adehq keeps none. */
export const keyNoteFor = (
  client: Common_AccountClient,
  mode: AccountFormMode,
): string =>
  mode.kind === "register" && mode.keySet
    ? form.keySetNote
    : client === "open_code2"
      ? form.openCodeKeyNote
      : form.keyNote;

/** The core keeps a restored account's id and history but saves these answers. */
export const restoredNotice = (account: Common_Account) =>
  form.restored(
    account.label,
    billingText(account),
    text.projection[account.projection],
  );

function Choice<T extends string>(props: {
  legend: string;
  value: T;
  options: readonly T[];
  label: (option: T) => string;
  disabled: boolean;
  onChange: (value: T) => void;
}) {
  const name = createUniqueId();
  return (
    <fieldset class="accounts-choice" disabled={props.disabled}>
      <legend>{props.legend}</legend>
      <For each={props.options}>
        {(option) => (
          <label>
            <input
              type="radio"
              name={name}
              value={option}
              checked={props.value === option}
              onChange={() => props.onChange(option)}
            />
            <span>{props.label(option)}</span>
          </label>
        )}
      </For>
    </fieldset>
  );
}

/** How an account is paid, as the card and the restored notice say it. */
export function billingText(account: Common_Account): string {
  // A sign-in with a key is paid by use, whatever was said of the account before.
  if (paidByKey(account)) return text.kind.api_key;
  const kind = text.kind[account.kind];
  return account.kind === "subscription"
    ? `${kind}, ${text.overage[account.overage]}`
    : kind;
}

/** The add-account text for Claude Code (accounts.md 1.8). */
export function ClaudeSignInNote() {
  return (
    <div class="accounts-note">
      <p>{text.claude.subscription}</p>
      <p>{text.claude.console}</p>
      <p>{text.claude.ownConsole}</p>
    </div>
  );
}

export function AccountForm(props: {
  core: CoreActions;
  actions: AccountActions;
  client: Common_AccountClient;
  mode: AccountFormMode;
  /** Live accounts of the client before this one. */
  count: number;
  /** Whether one of them is the client's default. */
  hasDefault: boolean;
  onDone: (notice: string | null) => void;
  onCancel: () => void;
}) {
  const mode = props.mode;
  const existing = mode.kind === "update" ? mode.account : null;
  const clientName = text.clients[props.client];
  const action = createAction(props.core);
  const pathId = createUniqueId();
  const labelId = createUniqueId();
  const labelHint = createUniqueId();
  const defaultHint = createUniqueId();
  const [path, setPath] = createSignal(
    mode.kind === "register" ? (mode.path ?? "") : "",
  );
  const first = firstAnswers(
    props.client,
    props.count,
    props.hasDefault,
    mode.kind === "register" ? mode.generator : null,
    mode.kind === "register" ? mode.proposed : undefined,
  );
  const [label, setLabel] = createSignal(existing?.label ?? first.label);
  const [kind, setKind] = createSignal<Common_AccountKind>(
    existing?.kind ?? first.kind,
  );
  const [ceiling, setCeiling] = createSignal(
    String(existing?.limit_ceiling_percent ?? ""),
  );
  /** The ceiling from before that the end of a pause brings back, until it is removed. */
  const [kept, setKept] = createSignal(
    String(existing?.limit_ceiling_percent || ""),
  );
  const [overage, setOverage] = createSignal<Common_AccountOverage>(
    existing?.overage ?? first.overage,
  );
  const [projection, setProjection] = createSignal<Projection>(
    existing?.projection ?? first.projection,
  );
  const [confirmed, setConfirmed] = createSignal(false);
  const [chosenDefault, setChosenDefault] = createSignal<boolean>();
  const currentPaidDefault = () =>
    mode.kind === "update"
      ? undefined
      : paidDefault(props.actions.list(), props.client);
  const suggestion = () =>
    kind() === "subscription" ? currentPaidDefault() : undefined;
  const beganWithoutDefault = !props.hasDefault;
  const initialReasonHolds = () =>
    beganWithoutDefault ? !props.hasDefault : !!currentPaidDefault();
  const [suggestedDefault, setSuggestedDefault] =
    createSignal(initialReasonHolds());
  // Only an account-list change withdraws the initial offer. Changing the
  // payment kind can hide it until the person returns to a subscription.
  createEffect(initialReasonHolds, (holds) => {
    if (!holds) setSuggestedDefault(false);
  });
  const makeDefault = () =>
    chosenDefault() ??
    (suggestedDefault() &&
      initialReasonHolds() &&
      (beganWithoutDefault || kind() === "subscription"));

  const generatorManagesHome =
    mode.kind !== "create" &&
    (mode.kind === "register"
      ? mode.generator !== null
      : mode.account.projection !== "ade" && mode.generator !== null);
  const asksProjection =
    !generatorManagesHome &&
    (mode.kind === "register" ||
      (mode.kind === "update" && mode.account.home.origin === "adopted"));
  // An adopted home becomes ADE's to write only on the owner's word (2.5).
  const needsConfirm = () =>
    asksProjection && projection() === "ade" && existing?.projection !== "ade";
  const generator = () =>
    mode.kind === "create" ? null : (mode.generator ?? null);
  // An update sends only what differs: an unchanged `projection: ade` would
  // ask again, and a request with nothing to change is refused.
  const changes = (account: Common_Account) => {
    const name = label().trim();
    const limitCeiling = ceiling() === "" ? null : Number(ceiling());
    return {
      ...(name !== account.label ? { label: name } : {}),
      ...(kind() !== account.kind ? { kind: kind() } : {}),
      ...(kind() === "subscription" &&
      limitCeiling !== (account.limit_ceiling_percent ?? null)
        ? { limit_ceiling_percent: limitCeiling }
        : {}),
      ...(kind() === "subscription" && overage() !== account.overage
        ? { overage: overage() }
        : {}),
      ...(asksProjection && projection() !== account.projection
        ? {
            projection: projection(),
            ...(needsConfirm() ? { confirm_sole_writer: true } : {}),
          }
        : {}),
    };
  };
  const ready = () =>
    !action.running() &&
    label().trim().length > 0 &&
    (mode.kind !== "register" || path().trim().length > 0) &&
    (!needsConfirm() || confirmed()) &&
    (existing === null || Object.keys(changes(existing)).length > 0);

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!ready()) return;
    const name = label().trim();
    const subscription = kind() === "subscription";
    const confirm = needsConfirm() ? { confirm_sole_writer: true } : {};
    const defaults = makeDefault() ? { make_default: true } : {};
    let notice: string | null = null;
    const done = await action.run(async (track) => {
      if (mode.kind === "register") {
        const result = await props.actions.register(
          {
            ...registerArgs(props.client, path().trim(), {
              label: name,
              kind: kind(),
              overage: overage(),
              projection: projection(),
              makeDefault: makeDefault(),
            }),
            ...confirm,
          },
          track,
        );
        if (result.outcome === "restored")
          notice = restoredNotice(result.account);
      } else if (mode.kind === "create") {
        await props.actions.create(
          {
            client: props.client,
            label: name,
            kind: kind(),
            ...(subscription ? { overage: overage() } : {}),
            ...defaults,
          },
          track,
        );
      } else {
        await props.actions.update({
          account_id: mode.account.id,
          ...changes(mode.account),
        });
      }
    });
    if (done) props.onDone(notice);
  }

  return (
    <form
      class="core-form accounts-form"
      onSubmit={(event) => void submit(event)}
    >
      <h5>
        <ClientName client={props.client}>
          {mode.kind === "register"
            ? form.registerTitle(clientName)
            : mode.kind === "create"
              ? form.createTitle(clientName)
              : form.editTitle(mode.account.label)}
        </ClientName>
      </h5>
      <Show when={mode.kind === "register"}>
        <Show
          when={mode.kind === "register" && mode.path}
          fallback={
            <>
              <label for={pathId}>{form.path(clientName)}</label>
              <input
                id={pathId}
                name="account-home"
                type="text"
                required
                autocomplete="off"
                spellcheck={false}
                translate="no"
                value={path()}
                disabled={action.running()}
                onInput={(event) => {
                  action.clear();
                  // A confirmation covers the folder it was given for (2.5).
                  setConfirmed(false);
                  setPath(event.currentTarget.value);
                }}
              />
            </>
          }
        >
          {(found) => (
            <p class="path" translate="no">
              {found()}
            </p>
          )}
        </Show>
      </Show>
      <Show when={mode.kind === "create"}>
        <p class="muted">{form.createNote(clientName)}</p>
      </Show>

      <label for={labelId}>{form.label}</label>
      <input
        id={labelId}
        name="account-label"
        type="text"
        required
        maxlength={80}
        autocomplete="off"
        aria-describedby={labelHint}
        value={label()}
        disabled={action.running()}
        onInput={(event) => {
          action.clear();
          setLabel(event.currentTarget.value);
        }}
      />
      <p id={labelHint} class="muted">
        {form.labelHint}
      </p>

      <Show when={!existing?.key}>
        <Choice
          legend={form.kind}
          value={kind()}
          options={kinds}
          label={(option) => text.kind[option]}
          disabled={action.running()}
          onChange={setKind}
        />
      </Show>
      <Show
        when={kind() === "subscription"}
        fallback={
          <Show when={!existing?.key}>
            <p class="muted">{keyNoteFor(props.client, mode)}</p>
          </Show>
        }
      >
        <Choice
          legend={form.overage}
          value={overage()}
          options={overages}
          label={(option) => form.overageChoice[option]}
          disabled={action.running()}
          onChange={setOverage}
        />
        <p class="muted">{form.overageNote}</p>
        <Show when={existing}>
          <Show
            when={unmeasured({ client: props.client, kind: kind() })}
            fallback={
              <>
                <label>
                  {text.ceiling.percent}
                  <input
                    type="number"
                    min="0"
                    max="100"
                    step="1"
                    value={ceiling()}
                    placeholder={text.ceiling.none}
                    disabled={action.running()}
                    onInput={(event) => setCeiling(event.currentTarget.value)}
                  />
                </label>
                <p class="muted">
                  {text.ceiling.hint} {text.ceiling.note}
                </p>
              </>
            }
          >
            <UnmeasuredCeiling
              client={props.client}
              standing={Number(ceiling()) > 0 ? Number(ceiling()) : null}
              paused={ceiling() === "0"}
              disabled={action.running()}
              pause={(on) => setCeiling(on ? "0" : kept())}
              remove={() => {
                setKept("");
                setCeiling("");
              }}
            />
          </Show>
        </Show>
        <Show
          when={
            props.client === "claude_code" &&
            mode.kind !== "update" &&
            !(mode.kind === "register" && mode.signedIn)
          }
        >
          <ClaudeSignInNote />
        </Show>
        <Show when={mode.kind === "register" && mode.signedIn}>
          <p class="muted">{form.alreadySignedIn}</p>
        </Show>
      </Show>

      <Show when={mode.kind === "register" && generatorManagesHome}>
        <p class="muted">{text.generator.afterRegister}</p>
      </Show>
      <Show when={asksProjection}>
        <Choice
          legend={form.projection}
          value={projection()}
          options={projections}
          label={(option) => form.projectionChoice[option]}
          disabled={action.running()}
          onChange={(value) => {
            setProjection(value);
            setConfirmed(false);
          }}
        />
      </Show>
      <Show when={needsConfirm()}>
        <div class="accounts-note accounts-sole-writer">
          <p>{form.soleWriter}</p>
          <Show
            when={generator()}
            fallback={
              <p>
                {mode.kind === "register" && !mode.path
                  ? form.notChecked
                  : form.noHints}
              </p>
            }
          >
            {(found) => (
              <>
                <p>{form.hints}</p>
                <ul class="accounts-hints">
                  <For each={found().evidence}>
                    {(line) => <li translate="no">{line}</li>}
                  </For>
                </ul>
              </>
            )}
          </Show>
          <p class="muted">{form.hintsNote}</p>
          <label class="accounts-check">
            <input
              type="checkbox"
              checked={confirmed()}
              disabled={action.running()}
              onChange={(event) => setConfirmed(event.currentTarget.checked)}
            />
            <span>{form.confirmSoleWriter}</span>
          </label>
        </div>
      </Show>

      <Show when={mode.kind !== "update" && props.count > 0}>
        <div class="accounts-default-choice">
          <label class="accounts-check">
            <input
              type="checkbox"
              checked={makeDefault()}
              disabled={action.running()}
              aria-describedby={suggestion() ? defaultHint : undefined}
              onChange={(event) =>
                setChosenDefault(event.currentTarget.checked)
              }
            />
            <span>{form.makeDefault}</span>
          </label>
          <Show when={suggestion()}>
            {(current) => (
              <p id={defaultHint} class="muted accounts-default-reason">
                {text.paidDefault(current().label)}
              </p>
            )}
          </Show>
        </div>
      </Show>

      <Progress
        action={action}
        what={
          mode.kind === "register"
            ? form.registering
            : mode.kind === "create"
              ? form.creating
              : form.saving
        }
      />
      <div class="core-form-actions">
        <button class="primary" type="submit" disabled={!ready()}>
          {mode.kind === "register"
            ? form.register
            : mode.kind === "create"
              ? form.create
              : form.save}
        </button>
        <button
          class="quiet"
          type="button"
          disabled={action.running()}
          onClick={() => props.onCancel()}
        >
          {text.cancel}
        </button>
      </div>
      <ActionError action={action} texts={accountErrorText} />
    </form>
  );
}
