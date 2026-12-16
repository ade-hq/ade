import { For, Show, createSignal, createUniqueId } from "solid-js";
import type { AccountActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Accounts_import_account_choice as AccountChoice,
  Accounts_import_choices as Choices,
  Accounts_import_pin_choice as PinChoice,
  Accounts_import_role_choice as RoleChoice,
  Common_AccountKind,
  Common_AccountOverage,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { pickJsonFile } from "./folderPicker";

const text = strings.accounts.importRouter;
const kinds: Common_AccountKind[] = ["subscription", "api_key", "prepaid"];
const overages: Common_AccountOverage[] = ["none", "possible", "unknown"];
type Preview = Result<"account.import.preview">;
type Receipt = Result<"account.import.confirm">;
type Problem = { reason: string; file?: string; field?: string };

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

function disposition(key: string): string {
  return Object.hasOwn(text.dispositions, key)
    ? text.dispositions[key as keyof typeof text.dispositions]
    : key;
}

function percentage(value: number | null | undefined): string {
  return value == null ? text.keep : `${value}%`;
}

export function AccountImport(props: { actions: AccountActions }) {
  const title = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  const [paths, setPaths] = createSignal({ accounts: "", compact: "" });
  const [choices, setChoices] = createSignal<Choices>({});
  const [preview, setPreview] = createSignal<Preview>();
  const [receipt, setReceipt] = createSignal<Receipt>();
  const [failure, setFailure] = createSignal<Problem>();
  const [busy, setBusy] = createSignal(false);
  const [dirty, setDirty] = createSignal(false);

  function edit(next: Choices) {
    setChoices(next);
    setDirty(true);
  }
  function account(index: number, choice: Partial<AccountChoice>) {
    edit({ ...choices(), accounts: update(choices().accounts, index, choice) });
  }
  function pin(index: number, choice: Partial<PinChoice>) {
    edit({ ...choices(), pins: update(choices().pins, index, choice) });
  }
  function role(index: number, choice: Partial<RoleChoice>) {
    edit({ ...choices(), roles: update(choices().roles, index, choice) });
  }
  function cancelPreview() {
    const previous = preview();
    setPreview(undefined);
    if (previous) {
      void props.actions
        .importCancel({ preview_id: previous.preview_id })
        .catch(() => undefined);
    }
  }
  function close() {
    cancelPreview();
    setChoices({});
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
        setChoices({});
        setPaths({ ...paths(), [name]: path });
        setFailure(undefined);
      }
    } catch (cause) {
      setFailure(problem(cause));
    } finally {
      setBusy(false);
    }
  }
  async function review() {
    setBusy(true);
    setFailure(undefined);
    try {
      const files = paths();
      const next = await props.actions.importPreview({
        accounts_path: files.accounts,
        compact_path: files.compact,
        previous_preview_id: preview()?.preview_id,
        choices: choices(),
      });
      cancelPreview();
      setPreview(next);
      setDirty(false);
    } catch (cause) {
      setDirty(true);
      const error = problem(cause);
      setFailure(error);
      if (
        error.reason === "source_changed" ||
        error.reason === "preview_expired"
      ) {
        cancelPreview();
        setChoices({});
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
      setFailure(error);
      if (
        ["source_changed", "destination_changed", "preview_expired"].includes(
          error.reason,
        )
      ) {
        setDirty(true);
        if (error.reason === "source_changed") {
          cancelPreview();
          setChoices({});
        }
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
                    <fieldset class="import-review" disabled={busy()}>
                      <p>{text.homePolicy}</p>
                      <p>{text.deferred}</p>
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
                          return (
                            <article class="import-row">
                              <h4>{row.name}</h4>
                              <span>{disposition(row.disposition)}</span>
                              <p>
                                {text.sourceOrder} {row.original.join(" → ")}
                              </p>
                              <Show when={row.issue}>
                                {(issue) => (
                                  <p class="accounts-warning">
                                    {reason(issue())}
                                  </p>
                                )}
                              </Show>
                              <Show when={row.project_id}>
                                <p>
                                  {text.currentOrder}{" "}
                                  {row.current.join(" → ") || text.empty}
                                </p>
                                <p>
                                  {text.proposedOrder}{" "}
                                  {row.reduced.join(" → ") || text.empty}
                                </p>
                                <label>
                                  <input
                                    type="checkbox"
                                    checked={picked()?.apply ?? false}
                                    disabled={picked()?.skip}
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
                                  {row.reduced.length < row.original.length
                                    ? text.applyReduced
                                    : text.applyPin}
                                </label>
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
                                            : event.currentTarget.valueAsNumber,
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
                                {text.skip}
                              </label>
                            </article>
                          );
                        }}
                      </For>
                      <h3>{text.roles}</h3>
                      <For each={result().roles}>
                        {(row, index) => {
                          const picked = () => choices().roles?.[index()];
                          return (
                            <article class="import-row">
                              <h4>{row.title}</h4>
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
                              <Show when={!picked()?.skip}>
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
