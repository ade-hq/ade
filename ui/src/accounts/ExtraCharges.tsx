import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import { ErrorMessage } from "../core/parts";
import type { AccountActions } from "../data/projects-source";
import type { Common_Account, Common_CodexTopUp } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  askedAccounts,
  changedAnswers,
  chargedClients,
  chargePages,
  chargeRecheckLine,
  creditBalance,
  manualChargeQuestion,
  programChargeLine,
  programChecksCharges,
  payerUnseen,
  type ChargeAnswers,
} from "./extra-charges";
import "./accounts.css";

const answers = ["none", "possible", "unknown"] as const;
const topUpAnswers = ["off", "on", "dont_know"] as const;

/**
 * Asks about every subscription at once whether it can charge extra after its limit. It belongs
 * outside of what opened it: the first answer saved can already take that away.
 */
export function ExtraChargesDialog(props: {
  actions: Pick<AccountActions, "list" | "update" | "readLimits">;
  accountId?: string;
  /** An Antigravity payer refusal from the current plan preview. */
  unverifiedAntigravity?: boolean;
  onClose: () => void;
}) {
  const text = strings.accounts.extraCharges;
  const id = createUniqueId();
  const [chosen, setChosen] = createSignal<ChargeAnswers>({});
  const [saving, setSaving] = createSignal(false);
  const [reading, setReading] = createSignal(true);
  const [error, setError] = createSignal<unknown>();
  let dialog: HTMLDialogElement | undefined;
  let close: HTMLButtonElement | undefined;
  let gone = false;
  onSettled(() => {
    dialog?.showModal();
    close?.focus({ preventScroll: true });
    void check();
  });
  onCleanup(() => (gone = true));
  const accounts = () =>
    askedAccounts(props.actions.list()).filter(
      (account) => !props.accountId || account.id === props.accountId,
    );
  const manual = () => accounts().filter(manualChargeQuestion);
  const programLine = (account: Common_Account) =>
    programChargeLine(account) ??
    (account.extra_charges?.codex_top_up === "dont_know"
      ? text.unchecked
      : null);
  const singleAccount = createMemo(() => {
    const listed = accounts().filter(
      (account) =>
        manualChargeQuestion(account) ||
        account.extra_charges?.ask_codex_top_up ||
        programLine(account),
    );
    return listed.length === 1 ? listed[0] : undefined;
  });
  const of = (client: (typeof chargedClients)[number]) =>
    manual().filter((account) => account.client === client);
  /** Until the person answers here, the saved answer stands, also one from another window. */
  const answer = (account: Common_Account) =>
    chosen()[account.id] ?? account.overage;

  async function check() {
    try {
      for (const { id } of accounts().filter(programChecksCharges)) {
        if (gone) return;
        await props.actions.readLimits(id);
      }
    } catch (cause) {
      if (!gone) setError(cause);
    } finally {
      if (!gone) setReading(false);
    }
  }

  async function saveTopUp(account: Common_Account, value: Common_CodexTopUp) {
    if (saving()) return;
    setSaving(true);
    setError(undefined);
    try {
      await props.actions.update({
        account_id: account.id,
        codex_top_up: value,
      });
      if (!gone) close?.focus({ preventScroll: true });
    } catch (cause) {
      if (!gone) setError(cause);
    } finally {
      if (!gone) setSaving(false);
    }
  }

  async function save() {
    if (saving()) return;
    setSaving(true);
    setError(undefined);
    try {
      // One saved before a failure is no longer a change, so a second press sends the rest.
      for (const change of changedAnswers(chosen(), manual()))
        await props.actions.update(change);
      if (!gone) dialog?.close();
    } catch (cause) {
      if (!gone) setError(cause);
    } finally {
      if (!gone) setSaving(false);
    }
  }

  return (
    <dialog
      ref={(element) => (dialog = element)}
      class="core-dialog extra-charges"
      aria-labelledby={id}
      onClose={() => props.onClose()}
    >
      <h2 id={id}>
        <Show when={singleAccount()} fallback={text.title}>
          {(account) => text.titleForAccount(account().label)}
        </Show>
      </h2>
      <Show when={reading()}>
        <p role="status" class="muted">
          {strings.core.launchAccount.checkingCharges}
        </p>
      </Show>
      <Show when={!reading()}>
        <For each={accounts()}>
          {(account) => {
            const line = () => programLine(account);
            const asksTopUp = () => account.extra_charges?.ask_codex_top_up;
            return (
              <Show when={line() || asksTopUp()}>
                <section>
                  <h3 translate="no">{account.label}</h3>
                  <Show when={line()}>
                    {(reading) => (
                      <p>
                        {reading()}
                        <Show when={account.overage === "possible"}>
                          {reading() === text.enabled ? ". " : " "}
                          {text.noAutoMove}
                        </Show>
                      </p>
                    )}
                  </Show>
                  <Show when={creditBalance(account)}>
                    {(balance) => <p>{balance()}</p>}
                  </Show>
                  <Show when={asksTopUp()}>
                    <fieldset class="extra-charges-top-up" disabled={saving()}>
                      <legend>{text.automaticTopUp(account.label)}</legend>
                      <Show when={chargeRecheckLine(account)}>
                        {(reason) => <p>{reason()}</p>}
                      </Show>
                      <p class="muted">
                        <a
                          href={chargePages.codex.href}
                          target="_blank"
                          rel="noopener noreferrer"
                        >
                          {chargePages.codex.label}
                        </a>
                        {" · "}
                        {text.topUpWhere}
                      </p>
                      <For each={topUpAnswers}>
                        {(value) => (
                          <button
                            type="button"
                            class="ov-button"
                            onClick={() => void saveTopUp(account, value)}
                          >
                            {text.topUp[value]}
                          </button>
                        )}
                      </For>
                    </fieldset>
                  </Show>
                </section>
              </Show>
            );
          }}
        </For>
        <Show when={manual().length > 0}>
          <p class="muted">
            {singleAccount() ? text.leadForOne : text.lead}
            <Show when={manual().some((account) => !payerUnseen(account))}>
              {" "}
              {text.promise}
            </Show>
          </p>
        </Show>
        <For each={chargedClients.filter((client) => of(client).length > 0)}>
          {(client) => {
            const page = chargePages[client];
            return (
              <section>
                <h3>
                  <ClientMark client={client} />{" "}
                  {strings.accounts.clients[client]}
                </h3>
                <p class="muted">
                  <Show when={page}>
                    {(link) => (
                      <>
                        <a
                          href={link().href}
                          target="_blank"
                          rel="noopener noreferrer"
                        >
                          {link().label}
                        </a>
                        {": "}
                      </>
                    )}
                  </Show>
                  {text.where[client]}
                </p>
                <Show
                  when={
                    client === "antigravity"
                      ? props.unverifiedAntigravity
                      : payerUnseen({ client })
                  }
                >
                  <p class="muted">
                    {strings.accounts.choice.unseen(
                      strings.accounts.clients[client],
                    )}
                  </p>
                </Show>
                <For each={of(client).map((account) => account.id)}>
                  {(accountId) => {
                    const account = () =>
                      accounts().find((each) => each.id === accountId);
                    return (
                      <Show when={account()}>
                        {(shown) => (
                          <fieldset disabled={saving()}>
                            <legend translate="no">{shown().label}</legend>
                            <Show when={chargeRecheckLine(shown())}>
                              {(reason) => <p>{reason()}</p>}
                            </Show>
                            <Show when={shown().sign_in.identity}>
                              {(identity) => (
                                <p class="muted">
                                  {text.signedIn} <bdi>{identity()}</bdi>
                                  {page ? `. ${text.inBrowser}` : ""}
                                </p>
                              )}
                            </Show>
                            <For each={answers}>
                              {(one) => (
                                <label>
                                  <input
                                    type="radio"
                                    name={`${id}-${accountId}`}
                                    checked={answer(shown()) === one}
                                    onChange={() =>
                                      setChosen((held) => ({
                                        ...held,
                                        [accountId]: one,
                                      }))
                                    }
                                  />
                                  <span>{text.answers[one]}</span>
                                </label>
                              )}
                            </For>
                          </fieldset>
                        )}
                      </Show>
                    );
                  }}
                </For>
              </section>
            );
          }}
        </For>
      </Show>
      <div class="extra-charges-actions">
        <Show when={error()}>
          {(cause) => <ErrorMessage error={cause()} />}
        </Show>
        <Show when={!reading() && manual().length > 0}>
          <button
            type="button"
            class="ov-button primary"
            disabled={saving()}
            onClick={() => void save()}
          >
            {saving() ? text.saving : text.save}
          </button>
        </Show>
        <button
          ref={(element) => (close = element)}
          type="button"
          class="ov-button"
          onClick={() => dialog?.close()}
        >
          {!reading() && manual().length === 0 ? text.close : text.later}
        </button>
      </div>
    </dialog>
  );
}
