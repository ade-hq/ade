import {
  For,
  Show,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import { ErrorMessage } from "../core/parts";
import type { AccountActions } from "../data/projects-source";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  askedAccounts,
  changedAnswers,
  chargedClients,
  chargePages,
  payerUnseen,
  type ChargeAnswers,
} from "./extra-charges";
import "./accounts.css";

const answers = ["none", "possible", "unknown"] as const;

/**
 * Asks about every subscription at once whether it can charge extra after its limit. It belongs
 * outside of what opened it: the first answer saved can already take that away.
 */
export function ExtraChargesDialog(props: {
  actions: Pick<AccountActions, "list" | "update">;
  accountId?: string;
  onClose: () => void;
}) {
  const text = strings.accounts.extraCharges;
  const id = createUniqueId();
  const [chosen, setChosen] = createSignal<ChargeAnswers>({});
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  let dialog: HTMLDialogElement | undefined;
  let gone = false;
  onSettled(() => dialog?.showModal());
  onCleanup(() => (gone = true));
  const accounts = () =>
    askedAccounts(props.actions.list()).filter(
      (account) => !props.accountId || account.id === props.accountId,
    );
  const of = (client: (typeof chargedClients)[number]) =>
    accounts().filter((account) => account.client === client);
  /** Until the person answers here, the saved answer stands, also one from another window. */
  const answer = (account: Common_Account) =>
    chosen()[account.id] ?? account.overage;

  async function save() {
    if (saving()) return;
    setSaving(true);
    setError(undefined);
    try {
      // One saved before a failure is no longer a change, so a second press sends the rest.
      for (const change of changedAnswers(chosen(), accounts()))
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
      <h2 id={id}>{text.title}</h2>
      <p class="muted">
        {text.lead}
        <Show when={accounts().some((account) => !payerUnseen(account))}>
          {" "}
          {text.promise}
        </Show>
      </p>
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
              <Show when={payerUnseen({ client })}>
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
      <div class="extra-charges-actions">
        <Show when={error()}>
          {(cause) => <ErrorMessage error={cause()} />}
        </Show>
        <button
          type="button"
          class="ov-button primary"
          disabled={saving()}
          onClick={() => void save()}
        >
          {saving() ? text.saving : text.save}
        </button>
        <button type="button" class="ov-button" onClick={() => dialog?.close()}>
          {text.later}
        </button>
      </div>
    </dialog>
  );
}
