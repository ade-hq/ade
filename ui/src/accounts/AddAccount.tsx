// Adding an account for one client on the accounts screen (accounts.md 2.2):
// the folders the core found, folded under «Найдено: N», and in the client's
// «⋯» «Добавить папку» (the system folder dialog on the desktop, a typed path
// on the phone) and a new empty folder, the last choice.
import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
} from "solid-js";
import { ErrorMessage, Progress, createAction } from "../core/parts";
import type { AccountActions, CoreActions } from "../data/projects-source";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountGenerator,
  Common_AccountHomeCandidate,
} from "../ipc/wire.generated";
import { MoreMenu } from "../shell/MoreMenu";
import { strings } from "../strings";
import {
  AccountForm,
  firstAnswers,
  registerArgs,
  restoredNotice,
  type AccountFormMode,
} from "./AccountForm";
import { AddKey } from "./AddKey";
import { DefaultAccountOffer } from "./DefaultAccountOffer";
import { FoundHomes } from "./FoundHomes";
import { clientFacts, reportedKind } from "./clients";
import { accountErrorText } from "./errors";
import { canPickFolder, pickFolder } from "./folderPicker";
import { paidDefault } from "./paid-billing";

const text = strings.accounts;

export function createAddAccount(props: {
  core: CoreActions;
  actions: AccountActions;
  client: Common_AccountClient;
  /** The client's live accounts. */
  accounts: readonly Common_Account[];
  candidates: readonly Common_AccountHomeCandidate[];
  /** The user's home, shown as ~ in the found folders' paths. */
  home: string | null;
  /** Only the single-account clients: no second account, so no new folder. */
  single: boolean;
  onChanged: () => void;
  onDefaultOffer?: (open: boolean) => void;
}) {
  const facts = clientFacts[props.client];
  const [form, setForm] = createSignal<AccountFormMode | null>(null);
  const [keyForm, setKeyForm] = createSignal(false);
  const [notice, setNotice] = createSignal<string | null>(null);
  const [picking, setPicking] = createSignal(false);
  const [takingForOffer, setTakingForOffer] = createSignal(false);
  const [added, setAdded] = createSignal<Common_Account>();
  const taking = createAction(props.core);
  const offerAccount = () => {
    const account = added();
    return account && paidDefault(props.accounts, props.client)
      ? account
      : undefined;
  };
  createEffect(
    () => takingForOffer() || !!offerAccount(),
    (open) => props.onDefaultOffer?.(open),
  );
  onCleanup(() => props.onDefaultOffer?.(false));
  const folderHint = createUniqueId();
  // Found homes no live account holds; a detection older than the list
  // still names an account that was removed since.
  const found = createMemo(() =>
    props.candidates.filter(
      (candidate) =>
        candidate.exists &&
        !props.accounts.some(
          (account) =>
            account.id === candidate.account_id ||
            account.home.path === candidate.path ||
            account.home.canonical_path === candidate.path,
        ),
    ),
  );

  // A late answer about a found folder opens nothing over a newer form.
  let opened = 0;
  function open(mode: AccountFormMode) {
    opened += 1;
    setNotice(null);
    setKeyForm(false);
    setForm(mode);
  }

  function openKey() {
    opened += 1;
    setNotice(null);
    setForm(null);
    setKeyForm(true);
  }

  async function addFolder() {
    if (!canPickFolder()) {
      open({ kind: "register", path: null, generator: null });
      return;
    }
    setPicking(true);
    try {
      const path = await pickFolder(
        text.form.pickTitle(text.clients[props.client]),
      );
      if (path !== null) open({ kind: "register", path, generator: null });
    } catch {
      // No dialog: the owner types the path instead.
      open({ kind: "register", path: null, generator: null });
    } finally {
      setPicking(false);
    }
  }

  /**
   * A found folder taken with one press, on the answers the form starts with;
   * the account's menu changes them later.
   */
  async function take(path: string, generator: Common_AccountGenerator | null) {
    setNotice(null);
    const canOffer = !!paidDefault(props.accounts, props.client);
    setTakingForOffer(canOffer);
    const answers = firstAnswers(
      props.client,
      props.accounts.length,
      props.accounts.some((account) => account.is_default),
      generator,
    );
    const done = await taking.run(async (track) => {
      const { account, outcome } = await props.actions.register(
        registerArgs(props.client, path, answers),
        track,
      );
      if (outcome === "restored") setNotice(restoredNotice(account));
      if (canOffer) setAdded(account);
    }, "shown");
    setTakingForOffer(false);
    if (done) props.onChanged();
  }

  const folder = (describedBy?: string) => (
    <button
      type="button"
      aria-describedby={describedBy}
      disabled={picking() || form()?.kind === "register"}
      onClick={() => void addFolder()}
    >
      {text.addHome}
    </button>
  );
  const fresh = () => (
    <button
      type="button"
      disabled={form()?.kind === "create"}
      onClick={() => open({ kind: "create" })}
    >
      {text.newAccount}
    </button>
  );
  const addKey = () => (
    <Show when={props.client === "claude_code" || props.client === "codex"}>
      <button type="button" disabled={keyForm()} onClick={openKey}>
        {text.keys.add}
      </button>
    </Show>
  );

  /** The client's «⋯»: none for a single-account client. */
  const menu = () => (
    <Show when={!props.single}>
      <MoreMenu label={text.addMenu(text.clients[props.client])}>
        {folder()}
        {fresh()}
        {addKey()}
      </MoreMenu>
    </Show>
  );

  const homes = (inPlace: boolean) => (
    <Show when={found().length > 0}>
      <FoundHomes
        inPlace={inPlace}
        forms={() => opened}
        actions={props.actions}
        client={props.client}
        homes={found()}
        home={props.home}
        homeVariables={facts.homeVariables.map(({ name }) => name)}
        disabled={
          (props.single && props.accounts.length > 0) || taking.running()
        }
        onAdd={(path, generator, signIn) => {
          const proposed = inPlace ? reportedKind(signIn) : undefined;
          // Only a folder that is paid by use needs the person's word.
          if (proposed === "subscription") void take(path, generator);
          else
            open({
              kind: "register",
              path,
              generator,
              signedIn: signIn?.state === "signed_in",
              keySet:
                signIn?.state === "signed_in" &&
                reportedKind(signIn) === "api_key",
              proposed,
            });
        }}
      />
    </Show>
  );
  const answer = () => (
    <>
      <Show when={notice()}>
        {(message) => (
          <p class="muted" role="status">
            {message()}
          </p>
        )}
      </Show>
      <Show when={form()} keyed>
        {(mode) => (
          <AccountForm
            core={props.core}
            actions={props.actions}
            client={props.client}
            mode={mode}
            count={props.accounts.length}
            hasDefault={props.accounts.some((account) => account.is_default)}
            onDone={(message) => {
              // The account list can update before this form's request replies.
              // A newer form may already be open by then.
              if (form() === mode) setForm(null);
              setNotice(message);
              props.onChanged();
            }}
            onCancel={() => setForm(null)}
          />
        )}
      </Show>
      <Show when={keyForm()}>
        <AddKey
          core={props.core}
          client={props.client === "claude_code" ? "claude_code" : "codex"}
          onChanged={props.onChanged}
          onClose={() => setKeyForm(false)}
        />
      </Show>
    </>
  );

  const body = () => (
    <>
      {homes(false)}
      {answer()}
    </>
  );

  /** All of it in the open, where adding is what the person came for. */
  const inPlace = () => (
    <>
      {homes(true)}
      <Progress action={taking} what={text.form.registering} />
      <Show when={taking.error()}>
        {(error) => <ErrorMessage error={error()} texts={accountErrorText} />}
      </Show>
      <Show when={offerAccount()} keyed>
        {(account) => (
          <DefaultAccountOffer
            core={props.core}
            actions={props.actions}
            account={account}
            onDone={() => setAdded(undefined)}
          />
        )}
      </Show>
      {answer()}
      <Show when={!props.single}>
        <div class="core-form-actions accounts-add">
          {fresh()}
          {addKey()}
          <div>
            {folder(folderHint)}
            <p id={folderHint} class="muted">
              {text.addHomeHint(text.clients[props.client])}
            </p>
          </div>
        </div>
      </Show>
    </>
  );

  return { menu, body, inPlace, addFolder };
}
