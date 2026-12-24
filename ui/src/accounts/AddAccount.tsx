// Adding an account for one client on the accounts screen (accounts.md 2.2):
// the folders the core found, folded under «Найдено: N», and in the client's
// «⋯» «Добавить папку» (the system folder dialog on the desktop, a typed path
// on the phone) and a new empty folder, the last choice.
import { Show, createMemo, createSignal } from "solid-js";
import type { AccountActions, CoreActions } from "../data/projects-source";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountHomeCandidate,
} from "../ipc/wire.generated";
import { MoreMenu } from "../shell/MoreMenu";
import { strings } from "../strings";
import { AccountForm, type AccountFormMode } from "./AccountForm";
import { FoundHomes } from "./FoundHomes";
import { clientFacts } from "./clients";
import { canPickFolder, pickFolder } from "./folderPicker";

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
}) {
  const facts = clientFacts[props.client];
  const [form, setForm] = createSignal<AccountFormMode | null>(null);
  const [notice, setNotice] = createSignal<string | null>(null);
  const [picking, setPicking] = createSignal(false);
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

  function open(mode: AccountFormMode) {
    setNotice(null);
    setForm(mode);
  }

  async function addFolder() {
    if (!canPickFolder()) {
      open({ kind: "register", path: null, generator: null });
      return;
    }
    setPicking(true);
    try {
      const path = await pickFolder(text.form.pickTitle);
      if (path !== null) open({ kind: "register", path, generator: null });
    } catch {
      // No dialog: the owner types the path instead.
      open({ kind: "register", path: null, generator: null });
    } finally {
      setPicking(false);
    }
  }

  const folder = () => (
    <button
      type="button"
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

  /** The client's «⋯»: none for a single-account client. */
  const menu = () => (
    <Show when={!props.single}>
      <MoreMenu label={text.addMenu(text.clients[props.client])}>
        {folder()}
        {fresh()}
      </MoreMenu>
    </Show>
  );

  /** The same two in the open, where adding is what the person came for. */
  const buttons = () => (
    <Show when={!props.single}>
      <div class="core-form-actions">
        {fresh()}
        {folder()}
      </div>
    </Show>
  );

  const body = () => (
    <>
      <Show when={found().length > 0}>
        <FoundHomes
          actions={props.actions}
          client={props.client}
          homes={found()}
          home={props.home}
          homeVariables={facts.homeVariables.map(({ name }) => name)}
          disabled={props.single && props.accounts.length > 0}
          onAdd={(path, generator, signedIn) =>
            open({ kind: "register", path, generator, signedIn })
          }
        />
      </Show>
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
    </>
  );

  return { menu, buttons, body, addFolder };
}
