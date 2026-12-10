// Adding an account for one client (accounts.md 2.2): the folders the core
// found first, then «Добавить папку» (the system folder dialog on the desktop,
// a typed path on the phone), and a new empty folder last. Used on the
// accounts screen and where a first start finds no account.
import { Show, createMemo, createSignal } from "solid-js";
import type { AccountActions, CoreActions } from "../data/projects-source";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountHomeCandidate,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { AccountForm, type AccountFormMode } from "./AccountForm";
import { FoundHomes } from "./FoundHomes";
import { clientFacts } from "./clients";
import { canPickFolder, pickFolder } from "./folderPicker";

const text = strings.accounts;

export function AddAccount(props: {
  core: CoreActions;
  actions: AccountActions;
  client: Common_AccountClient;
  /** The client's live accounts. */
  accounts: readonly Common_Account[];
  candidates: readonly Common_AccountHomeCandidate[];
  /** Only the single-account clients: no second account, so no new folder. */
  single: boolean;
  /** Show nothing until a folder is found (the first-start offer). */
  onlyWhenFound?: boolean;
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

  return (
    <Show when={!props.onlyWhenFound || found().length > 0}>
      <Show when={found().length > 0}>
        <FoundHomes
          actions={props.actions}
          client={props.client}
          homes={found()}
          homeVariable={facts.homeVariable}
          disabled={props.single && props.accounts.length > 0}
          onAdd={(path, generator, signedIn) =>
            open({ kind: "register", path, generator, signedIn })
          }
        />
      </Show>
      <Show when={!props.single}>
        <div class="core-form-actions">
          <button
            type="button"
            class={found().length > 0 ? undefined : "quiet"}
            disabled={picking() || form()?.kind === "register"}
            onClick={() => void addFolder()}
          >
            {text.addHome}
          </button>
          <button
            type="button"
            class={found().length > 0 ? "quiet" : undefined}
            disabled={form()?.kind === "create"}
            onClick={() => open({ kind: "create" })}
          >
            {text.newAccount}
          </button>
        </div>
        <Show when={found().length > 0}>
          <p class="muted">{text.found.newLast}</p>
        </Show>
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
              setForm(null);
              setNotice(message);
              props.onChanged();
            }}
            onCancel={() => setForm(null)}
          />
        )}
      </Show>
    </Show>
  );
}
