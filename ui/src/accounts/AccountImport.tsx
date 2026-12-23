import { For, Show, createMemo, createSignal, createUniqueId } from "solid-js";
import type { AccountActions } from "../data/projects-source";
import { languageName } from "../core/answer-language";
import { permissionName } from "../core/role-permission";
import { pickPolicySetting, settingText } from "../core/settings-registry";
import { CoreError } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Accounts_import_account_choice as AccountChoice,
  Accounts_import_choices as Choices,
  Accounts_import_pin_choice as PinChoice,
  Accounts_import_quota as Quota,
  Accounts_import_role_choice as RoleChoice,
  Common_AccountKind,
  Common_AccountOverage,
} from "../ipc/wire.generated";
import { language, strings } from "../strings";
import { PercentField } from "./AccountPlanEditor";
import { pickJsonFile } from "./folderPicker";

const text = strings.accounts.importRouter;
const kinds: Common_AccountKind[] = ["subscription", "api_key", "prepaid"];
const overages: Common_AccountOverage[] = ["none", "possible", "unknown"];
type Preview = Result<"account.import.preview">;
type Receipt = Result<"account.import.confirm">;
type Problem = { reason: string; file?: string; field?: string };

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

  const choices: Choices = {
    holds_reviewed: pending.holds_reviewed,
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
        project_id: projectRemoved ? null : project,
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

function reason(key: string): string {
  return Object.hasOwn(text.reasons, key)
    ? text.reasons[key as keyof typeof text.reasons]
    : text.reasons.failed;
}

/** What the import does with the role's answer language, named in the file. */
function languageLine(
  role: string,
  found: NonNullable<Preview["roles"][number]["language"]>,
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
      return words.clientUnavailable;
  }
}

function disposition(key: string): string {
  return Object.hasOwn(text.dispositions, key)
    ? text.dispositions[key as keyof typeof text.dispositions]
    : key;
}

function percentage(value: number | null | undefined): string {
  return value == null ? text.keep : `${value}%`;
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

type Pin = Preview["pins"][number];
type SourceAccount = Preview["accounts"][number];

function omissionReason(code: string, account?: SourceAccount) {
  if (code === "in_overflow") return text.keptInOverflow;
  if (code === "zero_ceiling") return text.zeroCeiling;
  if (code === "duplicate") return text.duplicateAccount;
  if (!account) return text.missingAccount;
  if (account.disposition === "deferred") return text.deferredAccount;
  if (account.disposition === "skipped") return text.skippedAccount;
  return account.issue ? reason(account.issue) : text.noCandidate;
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

function ImportPlan(props: {
  accountLabel: (source: string) => string;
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
            </div>
          );
        }}
      </For>
    </section>
  );
}

export function AccountImport(props: { actions: AccountActions }) {
  const title = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  const [paths, setPaths] = createSignal({ accounts: "", compact: "" });
  const [choices, setChoices] = createSignal<Choices>({});
  const [preview, setPreview] = createSignal<Preview>();
  const accountsBySource = createMemo(
    () =>
      new Map(preview()?.accounts.map((row) => [row.source_id, row] as const)),
  );
  const rules = () => preview()?.without_effect ?? [];
  const skipped = () =>
    preview()?.not_imported.filter((field) => !rules().includes(field)) ?? [];
  const accountLabel = (source: string) =>
    accountsBySource().get(source)?.label || source;
  const [receipt, setReceipt] = createSignal<Receipt>();
  const [failure, setFailure] = createSignal<Problem>();
  const [busy, setBusy] = createSignal(false);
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
    edit({ ...choices(), roles: update(choices().roles, index, choice) });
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
      baseline = fresh;
      setChoices(restored.choices);
      setChanges(restored.changes);
      showPreview(next);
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
  async function confirm() {
    const current = preview();
    if (!current?.ready || dirty()) return;
    setBusy(true);
    setFailure(undefined);
    try {
      setReceipt(
        await props.actions.importConfirm({ preview_id: current.preview_id }),
      );
      cancelPreview();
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
                      <Show when={rules().length > 0}>
                        <section
                          class="accounts-warning import-fields"
                          aria-labelledby={`${title}-rules`}
                        >
                          <strong id={`${title}-rules`}>
                            {text.withoutEffect}
                          </strong>
                          <p>{text.withoutEffectHelp}</p>
                          <ul>
                            <For each={rules()}>
                              {(field) => (
                                <li>
                                  <FieldPath path={field} />
                                  <Show
                                    when={field === "accounts.json/burstMax"}
                                  >
                                    <p>
                                      {text.burstPlace(
                                        settingText(pickPolicySetting, "label"),
                                        strings.core.pickPolicy.advanced,
                                      )}
                                    </p>
                                  </Show>
                                </li>
                              )}
                            </For>
                          </ul>
                        </section>
                      </Show>
                      <Show when={skipped().length > 0}>
                        <details class="import-fields">
                          <summary>
                            <span>{text.notImported}</span>{" "}
                            <span class="muted">{skipped().length}</span>
                          </summary>
                          <ul>
                            <For each={skipped()}>
                              {(field) => (
                                <li>
                                  <FieldPath path={field} />
                                </li>
                              )}
                            </For>
                          </ul>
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
                      <h3>{text.accounts}</h3>
                      <For each={result().accounts}>
                        {(row, index) => {
                          const picked = () => choices().accounts?.[index()];
                          const cap = Math.min(
                            row.reserve_ceiling ?? 101,
                            row.switch_ceiling ?? 101,
                          );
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
                                    {reason(issue())}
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
                                    <label>
                                      {text.replacement}
                                      <select
                                        value={picked()?.replacement ?? ""}
                                        onChange={(event) =>
                                          account(index(), {
                                            replacement:
                                              event.currentTarget.value || null,
                                          })
                                        }
                                      >
                                        <option value="">{text.choose}</option>
                                        <For
                                          each={result().account_options.filter(
                                            (item) =>
                                              item.client === "qwen_code" &&
                                              !item.selection.startsWith(
                                                "source:",
                                              ),
                                          )}
                                        >
                                          {(item) => (
                                            <option value={item.selection}>
                                              {item.label} · {item.home}
                                            </option>
                                          )}
                                        </For>
                                      </select>
                                    </label>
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
                                    <label>
                                      {text.kind}
                                      <select
                                        value={picked()?.kind ?? ""}
                                        onChange={(event) =>
                                          account(index(), {
                                            kind: (event.currentTarget.value ||
                                              null) as Common_AccountKind | null,
                                          })
                                        }
                                      >
                                        <option value="">{text.choose}</option>
                                        <For each={kinds}>
                                          {(kind) => (
                                            <option value={kind}>
                                              {text.kinds[kind]}
                                            </option>
                                          )}
                                        </For>
                                      </select>
                                    </label>
                                    <label>
                                      {text.overage}
                                      <select
                                        value={picked()?.overage ?? ""}
                                        onChange={(event) =>
                                          account(index(), {
                                            overage: (event.currentTarget
                                              .value ||
                                              null) as Common_AccountOverage | null,
                                          })
                                        }
                                      >
                                        <option value="">{text.choose}</option>
                                        <For each={overages}>
                                          {(overage) => (
                                            <option value={overage}>
                                              {text.overages[overage]}
                                            </option>
                                          )}
                                        </For>
                                      </select>
                                    </label>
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
                                        {text.makeDefault}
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
                                    <p>{text.default}</p>
                                  </Show>
                                  <Show
                                    when={
                                      (picked()?.kind ?? row.kind) ===
                                      "subscription"
                                    }
                                  >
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
                                        percentage(row.current_ceiling),
                                        percentage(row.ceiling),
                                      )}
                                    </p>
                                    <Show when={cap <= 100}>
                                      <p>
                                        {text.ceilingHint(
                                          cap,
                                          row.reserve_ceiling,
                                          row.switch_ceiling,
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
                                    </Show>
                                  }
                                >
                                  {(plan) => (
                                    <ImportPlan
                                      accountLabel={accountLabel}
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
                              <Show when={row.effort_deferred}>
                                <p>{text.effortDeferred}</p>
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
                                    {languageLine(row.title, found())}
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
                                    <label>
                                      {text.project}
                                      <select
                                        value={picked()?.project_id ?? ""}
                                        onChange={(event) =>
                                          role(index(), {
                                            project_id:
                                              event.currentTarget.value || null,
                                          })
                                        }
                                      >
                                        <option value="">{text.choose}</option>
                                        <For each={result().projects}>
                                          {(project) => (
                                            <option value={project.id}>
                                              {project.name}
                                            </option>
                                          )}
                                        </For>
                                      </select>
                                    </label>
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
                                <label>
                                  {text.roleAccount}
                                  <select
                                    value={picked()?.account ?? ""}
                                    onChange={(event) =>
                                      role(index(), {
                                        account:
                                          event.currentTarget.value || null,
                                      })
                                    }
                                  >
                                    <option value="">{text.choose}</option>
                                    <For each={result().account_options}>
                                      {(option) => (
                                        <option value={option.selection}>
                                          {option.label} ·{" "}
                                          {
                                            strings.accounts.clients[
                                              option.client
                                            ]
                                          }
                                          {option.selection ===
                                          row.suggested_account
                                            ? ` · ${text.suggested}`
                                            : ""}
                                        </option>
                                      )}
                                    </For>
                                  </select>
                                </label>
                              </Show>
                            </article>
                          );
                        }}
                      </For>
                    </fieldset>
                  )}
                </Show>
                <Show when={failure()}>
                  {(error) => (
                    <p class="accounts-warning" role="alert">
                      {error().file} {error().field} {reason(error().reason)}
                    </p>
                  )}
                </Show>
                <Show when={preview()}>
                  <p class="muted">{text.reviewHint}</p>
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
                      disabled={busy() || dirty() || !preview()?.ready}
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
              </>
            }
          >
            {(done) => (
              <>
                <p role="status">
                  {text.receipt(done().accounts, done().pins, done().roles)}
                </p>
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
