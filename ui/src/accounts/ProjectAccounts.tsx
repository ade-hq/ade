import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  untrack,
} from "solid-js";
import { ClientName } from "../clients/ClientMark";
import { Dropdown } from "../shell/Dropdown";
import { useNotice } from "../shell/notice";
import { createPress } from "../shell/press";
import { ErrorMessage, createAction } from "../core/parts";
import { createKept, sameStamp } from "../data/kept";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { notConnected } from "../data/start-reason";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountProjectEntry,
  Common_AccountProjectSettings,
  Common_AccountProjectShare,
  Common_AccountSpendCap,
} from "../ipc/wire.generated";
import { language, strings } from "../strings";
import { settingText } from "../core/settings-registry";
import { createPacer, LIMITS_MS } from "../usage/refresh";
import { accountErrorText } from "./errors";
import { shareText } from "./gates";
import { leftOutNote, zeroLimitNote } from "./unmeasured";
import { accountLine } from "./account-line";
import {
  amountText,
  currencyDigits,
  groupedAmount,
  plainAmount,
  readAmount,
} from "./spend-amount";
import "./accounts.css";

/** The project's last reading, shown at once on the next visit to «Настройки». */
const keptProject = createKept<{
  settings: Common_AccountProjectSettings;
  shares: Common_AccountProjectShare[];
}>();

const accountsText = strings.accounts;
const text = accountsText.project;
/** The share's choices besides the current one: all limits, then whole percents. */
const sharePresets = ["", "75", "50", "25"];

/** An account's name after its client's mark (ADE-23e). */
function AccountName(props: {
  account: { client: Common_AccountClient } | undefined;
  name: string;
}) {
  return (
    <Show when={props.account} fallback={props.name}>
      {(account) => (
        <ClientName client={account().client}>{props.name}</ClientName>
      )}
    </Show>
  );
}
const periods = ["day", "week", "month"] as const;

type CapDraft = Omit<Common_AccountSpendCap, "amount_minor"> & {
  amount: string;
};
type EntryDraft = Omit<Common_AccountProjectEntry, "spend_cap"> & {
  cap: CapDraft | null;
};

/** The cap to store, or null while the form does not hold a whole one. */
function capToStore(cap: CapDraft): Common_AccountSpendCap | null {
  const amount = readAmount(cap.amount, cap.currency);
  return "minor" in amount
    ? {
        amount_minor: amount.minor,
        currency: cap.currency,
        period: cap.period,
      }
    : null;
}

/** Why the typed amount is refused, in words for the field. */
function amountRefusal({ amount, currency }: CapDraft): string | null {
  const reading = readAmount(amount, currency);
  if ("minor" in reading) return null;
  switch (reading.problem) {
    case null:
      return null;
    case "zero":
      return text.amountProblem.zero;
    case "format":
      return text.amountProblem.format(amountText(1250, currency, language()));
    case "digits":
      return text.amountProblem.digits(currency, currencyDigits(currency));
    case "large":
      return text.amountProblem.large(
        amountText(Number.MAX_SAFE_INTEGER, currency, language()),
      );
  }
}

/** What a limit of the project does not do on the accounts it lists (accounts.md 4.4). */
function LimitNotes(props: {
  accounts: readonly Common_Account[];
  limit: number | null;
  /** The class of a box around the lines, where the page has no column for them. */
  box?: string;
}) {
  const lines = () =>
    [
      leftOutNote(props.accounts, props.limit),
      props.limit === 0 ? zeroLimitNote(props.accounts) : null,
    ].filter((line) => line !== null);
  const said = () => (
    <For each={lines()}>{(line) => <p class="muted">{line}</p>}</For>
  );
  return (
    <Show when={lines().length > 0}>
      <Show when={props.box} fallback={said()}>
        {(box) => <div class={box()}>{said()}</div>}
      </Show>
    </Show>
  );
}

export function ProjectAccounts(props: {
  core: CoreActions;
  actions: AccountActions;
  projectId: string;
}) {
  const heading = createUniqueId();
  onSettled(() => {
    if (location.hash === "#project-account-plan")
      document.getElementById("project-account-plan")?.scrollIntoView();
  });
  const moveLabelId = createUniqueId();
  const moveNoteId = createUniqueId();
  const shareId = createUniqueId();
  const shareNoteId = createUniqueId();
  const notice = useNotice();
  const action = createAction(props.core);
  // The last reading is shown at once, for reading only (`verified`), and
  // only while the accounts are as they were when it was read.
  const known = keptProject.read(props.actions, props.projectId, [
    props.actions.list(),
    props.actions.projectRevision(props.projectId),
  ]);
  const [saved, setSaved] = createSignal<
    Common_AccountProjectSettings | undefined
  >(known?.settings);
  const [shares, setShares] = createSignal<Common_AccountProjectShare[]>(
    known?.shares ?? [],
  );
  // True once the core has answered `account.project.get` since the last
  // change in the accounts; until then Edit and Save are off, so a policy
  // is never saved from a kept copy of an older one.
  const [verified, setVerified] = createSignal(false);
  const [loadError, setLoadError] = createSignal<unknown>();
  const [retry, setRetry] = createSignal(0);
  const [draft, setDraft] = createSignal<{
    base: Common_AccountProjectSettings;
    entries: EntryDraft[];
    share: string;
  }>();
  const [candidate, setCandidate] = createSignal("");
  // The account whose amount is being edited. Its field holds no spaces of ours
  // meanwhile, so deleting a digit of «1 250» leaves «150» and not «1 50».
  const [editedAmount, setEditedAmount] = createSignal<string>();
  const addId = createUniqueId();

  const scope = createMemo(
    () =>
      [props.actions, props.projectId, props.core.terminalClient()] as const,
    { equals: sameStamp },
  );
  const inputs = createMemo(
    () =>
      [
        scope(),
        props.actions.projectRevision(props.projectId),
        // Shares follow the accounts' readings (accounts.md 4.4).
        props.actions.list(),
        retry(),
      ] as const,
    { equals: sameStamp },
  );
  let active = true;
  const pacer = createPacer(LIMITS_MS, async () => {
    const asked = untrack(inputs);
    const [from, revision, list] = asked;
    const [actions, id, client] = from;
    if (!client) return;
    try {
      const result = await actions.getProject(id);
      if (!active || untrack(scope) !== from) return;
      const current = untrack(inputs) === asked;
      if (current || !untrack(saved)) {
        setSaved(result.settings);
        setShares(result.shares ?? []);
      }
      if (!current) return;
      setVerified(true);
      keptProject.write(actions, id, [list, revision], {
        settings: result.settings,
        shares: result.shares ?? [],
      });
    } catch (error) {
      if (active && untrack(inputs) === asked && !notConnected(error))
        setLoadError(error);
    }
  });
  createEffect(inputs, () => {
    setLoadError(undefined);
    setVerified(false);
    pacer.poke();
  });
  onCleanup(() => {
    active = false;
    pacer.stop();
  });

  const stale = () => {
    const base = draft()?.base;
    return base && JSON.stringify(base) !== JSON.stringify(saved());
  };
  // What the core says over the form's buttons.
  const press = createPress();
  const shownStale = press.hold(stale);
  const shownError = press.hold(action.error);
  /** The accounts that the project lists, or all of them when it lists none. */
  const listed = (entries: readonly { account_id: string }[]) => {
    const all = props.actions.list();
    return entries.length
      ? all.filter((account) =>
          entries.some((entry) => entry.account_id === account.id),
        )
      : all;
  };
  const available = () =>
    props.actions
      .list()
      .filter(
        (account) =>
          !draft()?.entries.some((entry) => entry.account_id === account.id),
      );

  function edit(base: Common_AccountProjectSettings) {
    action.clear();
    setCandidate("");
    setDraft({
      base,
      share: String(base.limit_share_percent ?? ""),
      entries: base.allowed.map(({ spend_cap, ...entry }) => ({
        ...entry,
        cap: spend_cap
          ? {
              amount: plainAmount(
                amountText(
                  spend_cap.amount_minor,
                  spend_cap.currency,
                  language(),
                ),
              ),
              currency: spend_cap.currency,
              period: spend_cap.period,
            }
          : null,
      })),
    });
  }

  function changeEntries(editEntries: (items: EntryDraft[]) => EntryDraft[]) {
    setDraft(
      (current) =>
        current && { ...current, entries: editEntries(current.entries) },
    );
  }

  function changeCap(
    id: string,
    update: (cap: CapDraft | null) => CapDraft | null,
  ) {
    changeEntries((items) =>
      items.map((item) =>
        item.account_id === id ? { ...item, cap: update(item.cap) } : item,
      ),
    );
  }

  /** The field shows the amount to edit, with the caret where it was. */
  function editAmount(id: string, field: HTMLInputElement) {
    if (editedAmount() === id) return;
    const shown = field.value;
    const plain = plainAmount(shown);
    if (plain !== shown) {
      const place = (at: number | null) =>
        shown.slice(0, at ?? shown.length).replace(/\s/g, "").length;
      const [start, end] = [
        place(field.selectionStart),
        place(field.selectionEnd),
      ];
      field.value = plain;
      field.setSelectionRange(start, end);
    }
    setEditedAmount(id);
  }

  /** The field shows the amount grouped again, once it is left or saved. */
  function leaveAmount() {
    const id = editedAmount();
    if (id === undefined) return;
    changeCap(id, (cap) => cap && { ...cap, amount: plainAmount(cap.amount) });
    setEditedAmount(undefined);
  }

  function move(index: number, offset: number) {
    changeEntries((items) => {
      const next = [...items];
      next.splice(index + offset, 0, ...next.splice(index, 1));
      return next;
    });
  }

  function add() {
    const account = available().find(({ id }) => id === candidate());
    if (!account || (draft()?.entries.length ?? 0) >= 64) return;
    changeEntries((items) => [
      ...items,
      { account_id: account.id, client: account.client, cap: null },
    ]);
    setCandidate("");
  }

  const ready = () => {
    const current = draft();
    return (
      current &&
      !stale() &&
      verified() &&
      !loadError() &&
      !action.running() &&
      current.entries.every(({ cap }) => cap === null || capToStore(cap))
    );
  };

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const current = draft();
    if (!current || !ready()) return;
    const edited = editedAmount();
    const field = document.activeElement;
    leaveAmount();
    const done = await action.run(async () => {
      const settings = await props.actions.setProject({
        project_id: props.projectId,
        auto_move: saved()?.auto_move ?? false,
        limit_share_percent:
          current.share === "" ? null : Number(current.share),
        allowed: current.entries.map(({ cap, ...entry }) => ({
          ...entry,
          spend_cap: cap && capToStore(cap),
        })),
      });
      setSaved(settings);
      setDraft(undefined);
    });
    // A refused save leaves the form open. A field that kept the focus gets no
    // event of its own, so it goes back to the digits alone here.
    if (
      !done &&
      edited !== undefined &&
      field instanceof HTMLInputElement &&
      field === document.activeElement
    )
      editAmount(edited, field);
  }

  const registered = (id: string) =>
    props.actions.list().find((item) => item.id === id);
  const accountName = (id: string) => {
    const account = registered(id);
    return account
      ? `${accountsText.clients[account.client]} · ${account.label}`
      : accountsText.start.unknownAccount;
  };

  const lineOf = (entry: Common_AccountProjectEntry) => {
    const account = registered(entry.account_id);
    return accountLine(
      account?.kind === "subscription"
        ? (account.limit_ceiling_percent ?? null)
        : undefined,
      entry.spend_cap,
      language(),
    );
  };

  // ADE-167: the share is a select of its own that saves at once, with the
  // saved accounts unchanged; any other whole number comes from «Изменить».
  const shareValue = (settings: Common_AccountProjectSettings) =>
    settings.limit_share_percent == null
      ? ""
      : String(settings.limit_share_percent);
  const shareLabel = (value: string) =>
    value === "" ? text.allLimits : strings.percentOf(Number(value));
  const shareOptions = (settings: Common_AccountProjectSettings) => {
    const current = shareValue(settings);
    const values = sharePresets.includes(current)
      ? sharePresets
      : [
          "",
          ...[...sharePresets.slice(1), current].sort(
            (a, b) => Number(b) - Number(a),
          ),
        ];
    return values.map((value) => ({ value, label: shareLabel(value) }));
  };
  const setShare = (settings: Common_AccountProjectSettings, value: string) =>
    action.run(async () => {
      const next = await props.actions.setProject({
        project_id: props.projectId,
        auto_move: settings.auto_move,
        limit_share_percent: value === "" ? null : Number(value),
        allowed: settings.allowed,
      });
      setSaved(next);
      notice.say(text.shareChanged(shareLabel(shareValue(next))));
    }, "shown");

  const setAutoMove = (
    settings: Common_AccountProjectSettings,
    enabled: boolean,
  ) =>
    action.run(async () => {
      const next = await props.actions.setProject({
        project_id: props.projectId,
        limit_share_percent: settings.limit_share_percent,
        allowed: settings.allowed,
        auto_move: enabled,
      });
      setSaved(next);
    }, "shown");

  return (
    <section
      id="project-account-plan"
      class="project-accounts settings-section"
      aria-labelledby={heading}
      tabindex={-1}
    >
      <h4 id={heading}>{text.title}</h4>
      <p class="muted">{settingText("project_accounts", "description")}</p>
      <div class="settings-group">
        <Show when={!draft() && saved()}>
          {(settings) => (
            <>
              <div class="settings-row project-accounts-preferred">
                <span class="settings-row-text">
                  <Show
                    when={settings().allowed.length > 0}
                    fallback={<span>{text.empty}</span>}
                  >
                    <span>{text.preferred}</span>
                    <ol class="project-account-list">
                      <For each={settings().allowed}>
                        {(entry) => (
                          <li>
                            <span>
                              <AccountName
                                account={registered(entry.account_id)}
                                name={accountName(entry.account_id)}
                              />
                            </span>
                            <Show when={lineOf(entry)}>
                              {(line) => (
                                <>
                                  {/* A block here would take the number of
                                      the row down to itself in WebKit. */}
                                  <br />
                                  <span class="muted">{line()}</span>
                                </>
                              )}
                            </Show>
                          </li>
                        )}
                      </For>
                    </ol>
                  </Show>
                  <span class="muted">
                    {settings().allowed.length
                      ? text.order
                      : strings.overview.limits.defaultAccount}
                  </span>
                </span>
                <button
                  class="ov-button quiet"
                  type="button"
                  disabled={
                    Boolean(loadError()) || !verified() || action.running()
                  }
                  onClick={() => edit(settings())}
                >
                  {accountsText.edit}
                </button>
              </div>
              <div class="settings-row project-accounts-share">
                <span class="settings-row-text">
                  <span id={shareId}>{text.share}</span>
                  <span id={shareNoteId} class="muted">
                    {text.accountingNote}
                  </span>
                </span>
                <Dropdown
                  label={text.share}
                  labelledBy={shareId}
                  describedBy={shareNoteId}
                  value={shareValue(settings())}
                  disabled={
                    Boolean(loadError()) || !verified() || action.running()
                  }
                  options={shareOptions(settings())}
                  onChange={(value) => void setShare(settings(), value)}
                />
                <LimitNotes
                  box="project-accounts-shares"
                  accounts={listed(settings().allowed)}
                  limit={settings().limit_share_percent ?? null}
                />
                <Show
                  when={
                    settings().limit_share_percent != null &&
                    shares().length > 0
                  }
                >
                  <div class="project-accounts-shares">
                    <dl class="account-facts" aria-label={text.shares}>
                      <For each={shares()}>
                        {(share) => (
                          <div>
                            <dt>
                              <AccountName
                                account={registered(share.account_id)}
                                name={accountName(share.account_id)}
                              />
                            </dt>
                            <dd>
                              {shareText(settings().limit_share_percent, share)}
                            </dd>
                          </div>
                        )}
                      </For>
                    </dl>
                    <p class="muted">{text.sharesNote}</p>
                  </div>
                </Show>
              </div>
            </>
          )}
        </Show>
        <Show when={!props.actions.limitPolicy?.available()}>
          <div class="settings-row">
            <span class="settings-row-text">
              <span id={moveLabelId}>{text.autoMove}</span>
              <span id={moveNoteId} class="muted">
                {text.autoMoveNote}
              </span>
            </span>
            <input
              type="checkbox"
              role="switch"
              checked={saved()?.auto_move ?? false}
              disabled={
                !saved() ||
                Boolean(draft()) ||
                !verified() ||
                stale() ||
                Boolean(loadError()) ||
                action.running()
              }
              onChange={(event) => {
                const settings = saved();
                const enabled = event.currentTarget.checked;
                // Display the persisted setting until the core replies.
                event.currentTarget.checked = settings?.auto_move ?? false;
                if (settings) void setAutoMove(settings, enabled);
              }}
              aria-labelledby={moveLabelId}
              aria-describedby={moveNoteId}
            />
          </div>
        </Show>
      </div>
      <Show when={!verified() && !loadError() && saved() && !draft()}>
        <p class="muted" role="status">
          {text.updating}
        </p>
      </Show>
      <Show when={!draft() && action.error()}>
        {(error) => <ErrorMessage error={error()} texts={accountErrorText} />}
      </Show>
      <Show when={loadError()}>
        {(error) => (
          <>
            <ErrorMessage error={error()} texts={accountErrorText} />
            <button
              class="ov-button quiet"
              type="button"
              onClick={() => setRetry((n) => n + 1)}
            >
              {text.retry}
            </button>
          </>
        )}
      </Show>
      <Show when={!saved() && !loadError()}>
        <p role="status">
          {props.core.connection().state === "live"
            ? text.loading
            : strings.handover.disconnected}
        </p>
      </Show>
      <Show when={draft()}>
        <form
          class="core-form"
          onPointerDown={press.begin}
          onSubmit={(event) => void save(event)}
        >
          <fieldset disabled={action.running()} class="project-account-fields">
            <label>
              {text.sharePercent}
              <input
                type="number"
                min="0"
                max="100"
                step="1"
                value={draft()?.share ?? ""}
                placeholder={text.allLimits}
                onInput={(event) => {
                  const share = event.currentTarget.value;
                  setDraft((current) => current && { ...current, share });
                }}
              />
            </label>
            <p class="muted">
              {text.shareHint} {text.accountingNote}
            </p>
            <LimitNotes
              accounts={listed(draft()?.entries ?? [])}
              limit={draft()?.share ? Number(draft()?.share) : null}
            />
            <ol class="project-account-list">
              <For each={draft()?.entries.map((entry) => entry.account_id)}>
                {(id, index) => {
                  const periodId = createUniqueId();
                  const refusalId = createUniqueId();
                  const cap = () =>
                    draft()?.entries.find((entry) => entry.account_id === id)
                      ?.cap;
                  return (
                    <li>
                      <strong>
                        <AccountName
                          account={registered(id)}
                          name={accountName(id)}
                        />
                      </strong>
                      <div class="account-actions">
                        <button
                          type="button"
                          class="quiet"
                          disabled={index() === 0}
                          aria-label={text.upAccount(accountName(id))}
                          onClick={() => move(index(), -1)}
                        >
                          {text.up}
                        </button>
                        <button
                          type="button"
                          class="quiet"
                          disabled={
                            index() === (draft()?.entries.length ?? 0) - 1
                          }
                          aria-label={text.downAccount(accountName(id))}
                          onClick={() => move(index(), 1)}
                        >
                          {text.down}
                        </button>
                        <button
                          type="button"
                          class="quiet"
                          aria-label={text.removeAccount(accountName(id))}
                          onClick={() =>
                            changeEntries((items) =>
                              items.filter((item) => item.account_id !== id),
                            )
                          }
                        >
                          {text.remove}
                        </button>
                      </div>
                      <label class="check">
                        <input
                          type="checkbox"
                          checked={Boolean(cap())}
                          onChange={(event) => {
                            const enabled = event.currentTarget.checked;
                            changeCap(id, () =>
                              enabled
                                ? {
                                    amount: "",
                                    currency: "",
                                    period: "month",
                                  }
                                : null,
                            );
                          }}
                        />
                        {text.cap}
                      </label>
                      <Show when={cap()}>
                        {(value) => (
                          <div class="project-account-cap">
                            <div class="project-account-field">
                              <label>
                                {text.amount}
                                <input
                                  type="text"
                                  inputmode="decimal"
                                  autocomplete="off"
                                  required
                                  aria-invalid={
                                    amountRefusal(value()) ? "true" : undefined
                                  }
                                  aria-describedby={
                                    amountRefusal(value())
                                      ? refusalId
                                      : undefined
                                  }
                                  value={
                                    editedAmount() === id
                                      ? value().amount
                                      : groupedAmount(
                                          value().amount,
                                          language(),
                                        )
                                  }
                                  onFocus={(event) =>
                                    editAmount(id, event.currentTarget)
                                  }
                                  onBlur={leaveAmount}
                                  onInput={(event) => {
                                    const amount = event.currentTarget.value;
                                    changeCap(
                                      id,
                                      (cap) => cap && { ...cap, amount },
                                    );
                                  }}
                                />
                              </label>
                              <Show when={amountRefusal(value())}>
                                {(refusal) => (
                                  <p
                                    id={refusalId}
                                    class="core-error"
                                    role="alert"
                                  >
                                    {refusal()}
                                  </p>
                                )}
                              </Show>
                            </div>
                            <label>
                              {text.currency}
                              <input
                                type="text"
                                maxlength="3"
                                pattern="[A-Z]{3}"
                                required
                                value={value().currency}
                                onInput={(event) => {
                                  const currency =
                                    event.currentTarget.value.toUpperCase();
                                  event.currentTarget.value = currency;
                                  changeCap(
                                    id,
                                    (cap) => cap && { ...cap, currency },
                                  );
                                }}
                              />
                            </label>
                            {/* ADE-73: the app's dropdown; a label
                                    around it would reopen it on a choice. */}
                            <div class="project-account-field">
                              <span id={periodId}>{text.period}</span>
                              <Dropdown
                                label={text.period}
                                labelledBy={periodId}
                                value={value().period}
                                options={periods.map((period) => ({
                                  value: period,
                                  label: text.periods[period],
                                }))}
                                onChange={(period) =>
                                  changeCap(
                                    id,
                                    (cap) => cap && { ...cap, period },
                                  )
                                }
                              />
                            </div>
                          </div>
                        )}
                      </Show>
                    </li>
                  );
                }}
              </For>
            </ol>
            <Show
              when={
                available().length > 0 && (draft()?.entries.length ?? 0) < 64
              }
            >
              <div class="project-account-cap">
                <div class="project-account-field">
                  <span id={addId}>{text.add}</span>
                  <Dropdown
                    label={text.add}
                    labelledBy={addId}
                    value={candidate()}
                    options={[
                      { value: "", label: text.choose },
                      ...available().map((account) => ({
                        value: account.id,
                        label: accountName(account.id),
                      })),
                    ]}
                    onChange={setCandidate}
                  />
                </div>
                <button
                  type="button"
                  class="quiet"
                  disabled={!candidate()}
                  onClick={add}
                >
                  {text.add}
                </button>
              </div>
            </Show>
            <p class="muted">{text.capNote}</p>
            <Show when={shownStale()}>
              <p role="status">{text.changed}</p>
            </Show>
            <Show when={shownError()}>
              {(error) => (
                <ErrorMessage error={error()} texts={accountErrorText} />
              )}
            </Show>
            <div class="account-actions">
              <button class="primary" type="submit" disabled={!ready()}>
                {text.save}
              </button>
              <button
                class="quiet"
                type="button"
                onClick={() => setDraft(undefined)}
              >
                {accountsText.cancel}
              </button>
            </div>
          </fieldset>
        </form>
      </Show>
    </section>
  );
}
