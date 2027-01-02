// The accounts screen (S10-c, accounts.md): per client its accounts with the
// default and the sign-in the core reports, the homes it found to add, a new
// account in ADE's folder, sign-in, the default and removal.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  flush,
  lazy,
  onSettled,
  type Accessor,
} from "solid-js";
import { ClientMark, ClientName } from "../clients/ClientMark";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { dropRepeatedEnter } from "../actions/keys";
import { CoreError } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountClientInfo,
  Common_AccountHomeCandidate,
} from "../ipc/wire.generated";
import {
  ErrorMessage,
  Progress,
  createAction,
  createAnswerView,
  useCore,
} from "../core/parts";
import { strings } from "../strings";
import { settingText } from "../core/settings-registry";
import { AccountForm, ClaudeSignInNote, billingText } from "./AccountForm";
import { createAddAccount } from "./AddAccount";
import { KeyCleanupNotice, keyVendorInfo } from "./AddKey";
import { AccountPlanEditor } from "./AccountPlanEditor";
import { LimitPolicySettings } from "./LimitPolicySettings";
import { accountSettingsId } from "./settings-link";
import { createRemovalImpact } from "./removal-impact";
import { AccountImport } from "./AccountImport";
import { canPickFolder } from "./folderPicker";
import {
  askedAccounts,
  programChargeLine,
  programChecksCharges,
} from "./extra-charges";
import { ExtraChargesDialog } from "./ExtraCharges";
import { GeneratorChoices } from "./GeneratorChoices";
import { HandoverState } from "./HandoverState";
import { handoverTrouble } from "./handover-state";
import { createInstallClient } from "./InstallClient";
import { KeyControls } from "./KeyControls";
import { OwnSkills } from "./OwnSkills";
import {
  accountClients,
  clientAccounts,
  clientFacts,
  inHome,
  reportedKind,
} from "./clients";
import {
  accountErrorText,
  homeMissing,
  installFix,
  keyErrorText,
} from "./errors";
import { ceilingText } from "./gates";
import { refusedHome } from "./home-state";
import { userHome } from "./homePath";
import { InfoTip, MoreMenu } from "../shell/MoreMenu";
import { ChevronRight, StatusGlyph } from "../shell/icons";
import { onReturn } from "../wizard/plan-check";
import "./accounts.css";

const text = strings.accounts;
const TerminalView = lazy(async () => ({
  default: (await import("../terminal/view")).TerminalView,
}));
type Detected = Result<"account.detect">;
// Claude can wait for the folder, ask, then fall back to status. Each has
// the core's 15-second vendor budget.
const signInWaitMs = 45_000;

function signInScrollports(heading: HTMLElement): HTMLElement[] {
  const ports: HTMLElement[] = [];
  for (
    let parent = heading.parentElement;
    parent;
    parent = parent.parentElement
  )
    if (
      parent === document.scrollingElement ||
      /^(auto|scroll|hidden|clip)$/.test(getComputedStyle(parent).overflowY)
    )
      ports.push(parent);
  return ports;
}

function revealSignInScreen(
  heading: HTMLElement,
  screen: HTMLElement,
  ports: HTMLElement[],
) {
  let top = 0;
  let bottom = document.documentElement.clientHeight;
  for (const port of ports) {
    const root = port === document.scrollingElement;
    const start = root ? 0 : port.getBoundingClientRect().top + port.clientTop;
    const height = root
      ? document.documentElement.clientHeight
      : port.clientHeight;
    const style = getComputedStyle(port);
    top = Math.max(
      top,
      start + (Number.parseFloat(style.scrollPaddingBlockStart) || 0),
    );
    bottom = Math.min(
      bottom,
      start + height - (Number.parseFloat(style.scrollPaddingBlockEnd) || 0),
    );
  }
  const rect = screen.getBoundingClientRect();
  if (rect.top >= top && rect.bottom <= bottom) return;

  const available = bottom - top;
  const headingFits =
    rect.bottom - heading.getBoundingClientRect().top <= available;
  const target = headingFits || rect.height > available ? heading : screen;
  target.scrollIntoView({ block: "start", inline: "nearest" });
}

/** All clients in a detection have the same observation time. */
export function newerAccountDetection(
  previous: Detected | null,
  next: Detected,
) {
  const before = previous?.clients[0]?.checked_at ?? "";
  const after = next.clients[0]?.checked_at ?? "";
  return after >= before ? next : previous;
}

export function AccountsSettings() {
  const core = useCore();
  if (!core) return null;
  return (
    <Show when={core.accounts()} keyed>
      {(actions) => <Accounts core={core} actions={actions} />}
    </Show>
  );
}

function Accounts(props: { core: CoreActions; actions: AccountActions }) {
  const heading = createUniqueId();
  const [detected, setDetected] = createSignal<Detected | null>(null);
  const [detecting, setDetecting] = createSignal(false);
  const [failure, setFailure] = createSignal<{ cause: unknown } | null>(null);
  // The person asked to look again: their own folder is read again too.
  const [looks, setLooks] = createSignal(0);
  const [pendingAdds, setPendingAdds] =
    createSignal<Result<"account.list">["pending_key_adds"]>();
  const [cleanupRefresh, setCleanupRefresh] = createSignal(0);
  let again = false;
  let forced = false;

  function acceptDetection(found: Detected) {
    setDetected((previous) => newerAccountDetection(previous, found));
  }

  // One detection at a time; a request during one runs once more after it.
  async function detect(rescan = false) {
    if (detecting()) {
      again = true;
      forced ||= rescan;
      return;
    }
    forced = rescan;
    setDetecting(true);
    setFailure(null);
    try {
      do {
        again = false;
        const walk = forced;
        forced = false;
        acceptDetection(await props.actions.detect(walk));
      } while (again);
    } catch (cause) {
      setFailure({ cause });
    } finally {
      setDetecting(false);
    }
  }

  // Each connection looks for the clients anew.
  createEffect(
    () => props.core.terminalClient(),
    () => {
      void detect();
    },
  );

  createEffect(
    () => props.core.terminalClient(),
    (client) => {
      setPendingAdds(undefined);
      return client?.onEvent((event) => {
        if (
          event.name === "events.lagged" ||
          (event.name === "operation.updated" &&
            event.data.operation.op === "account.key_add")
        ) {
          setCleanupRefresh((count) => count + 1);
        }
      });
    },
  );

  createEffect(
    () => ({ client: props.core.terminalClient(), refresh: cleanupRefresh() }),
    ({ client }) => {
      if (!client) return;
      const read = new AbortController();
      void client
        .request("account.list", {}, undefined, {
          background: true,
          signal: read.signal,
        })
        .then(
          ({ pending_key_adds }) => {
            if (!read.signal.aborted) setPendingAdds(pending_key_adds);
          },
          () => {},
        );
      return () => read.abort();
    },
  );

  return (
    <section class="accounts" aria-labelledby={heading}>
      <div class="accounts-heading">
        <h3 id={heading}>{settingText("accounts", "label")}</h3>
        <InfoTip
          label={text.found.about}
          summary={[
            text.found.shared,
            text.found.newLast,
            text.found.codexWritesAll,
          ].join(" ")}
        >
          <p>{text.found.shared}</p>
          <p>{text.found.newLast}</p>
          <p>{text.found.codexWritesAll}</p>
        </InfoTip>
        <button
          type="button"
          class="quiet accounts-detect"
          data-status={detecting() ? "running" : undefined}
          disabled={detecting()}
          onClick={() => {
            setLooks((count) => count + 1);
            void detect(true);
          }}
        >
          <StatusGlyph status="running" />
          {text.detect}
        </button>
        {/* ADE-751: a line that came and went above the list moved its buttons
            under a press, so the search shows on its button alone. */}
        <p class="visually-hidden" role="status">
          {detecting() ? text.detecting : ""}
        </p>
      </div>
      <p class="muted">{text.lead}</p>
      <LimitPolicySettings core={props.core} actions={props.actions} />
      <For each={pendingAdds()}>
        {(pending) => (
          <KeyCleanupNotice
            core={props.core}
            client={
              pending.vendor === "anthropic"
                ? "claude_code"
                : pending.vendor === "openai"
                  ? "codex"
                  : undefined
            }
            opId={pending.op_id}
            adding
            onChanged={() => setCleanupRefresh((count) => count + 1)}
          />
        )}
      </For>
      <Show when={props.actions.planAvailable()}>
        <AccountPlanEditor core={props.core} actions={props.actions} />
      </Show>
      <Show when={canPickFolder()}>
        <AccountImport core={props.core} actions={props.actions} />
        <OwnSkills core={props.core} actions={props.actions} looks={looks()} />
      </Show>
      <Show when={detected()?.scan_partial}>
        <p class="muted" role="status">
          {text.found.partial}
        </p>
      </Show>
      <Show when={failure()}>
        {(problem) => (
          <>
            <p class="accounts-warning">{text.detectFailed}</p>
            <ErrorMessage error={problem().cause} />
          </>
        )}
      </Show>
      <For each={accountClients}>
        {(client) => {
          const info = () =>
            detected()?.clients.find((info) => info.client === client) ?? null;
          return (
            // A core that does not know OpenCode 2 does not name it.
            <Show when={client !== "open_code2" || info() !== null}>
              <ClientAccounts
                core={props.core}
                actions={props.actions}
                client={client}
                info={info()}
                searching={detecting()}
                home={userHome(detected()?.clients)}
                candidates={
                  detected()?.candidates.filter(
                    (candidate) => candidate.client === client,
                  ) ?? []
                }
                onDetected={acceptDetection}
                onChanged={() => void detect()}
              />
            </Show>
          );
        }}
      </For>
    </section>
  );
}

export function ClientAccounts(props: {
  /** Outside «Настройки» (the wizard): adding and a sign-in left are in the open. */
  inPlace?: boolean;
  core: CoreActions;
  actions: AccountActions;
  client: Common_AccountClient;
  info: Common_AccountClientInfo | null;
  /** Whether a search runs, on a page that shows it beside each client. */
  searching?: boolean;
  candidates: readonly Common_AccountHomeCandidate[];
  /** The user's home, shown as ~ in the found folders' paths. */
  home: string | null;
  onDetected: (found: Detected) => void;
  onChanged: () => void;
  onDefaultOffer?: (open: boolean) => void;
}) {
  const heading = createUniqueId();
  const facts = clientFacts[props.client];
  const single = props.client === "antigravity";
  const openCode = props.client === "open_code2";
  // This build does not start the client yet, so it sets up no account.
  const held = () => props.info?.launch_available === false;
  const accounts = createMemo(() =>
    clientAccounts(props.actions.list(), props.client),
  );
  const firstHome = () =>
    single &&
    accounts().length === 0 &&
    props.candidates.length > 0 &&
    !props.candidates.some((candidate) => candidate.exists);
  const add = createAddAccount({
    core: props.core,
    actions: props.actions,
    client: props.client,
    get accounts() {
      return accounts();
    },
    get candidates() {
      return props.candidates;
    },
    get home() {
      return props.home;
    },
    single,
    onChanged: () => props.onChanged(),
    onDefaultOffer: props.onDefaultOffer,
  });
  const install = createInstallClient({
    core: props.core,
    actions: props.actions,
    client: props.client,
    name: text.clients[props.client],
    get info() {
      return props.info;
    },
    onChanged: () => props.onChanged(),
  });

  return (
    <section
      class="accounts-client"
      aria-labelledby={heading}
      data-client={props.client}
    >
      <div class="accounts-client-head">
        <h4 id={heading}>
          <ClientName client={props.client}>
            {text.clients[props.client]}
          </ClientName>
        </h4>
        {/* ADE-751: on a phone what is known of the client is a line above its
            accounts. It has its place before the first answer, so that the
            answer moves no account; after a failed search it stands empty.
            ADE-815: every first answer is as tall as that one line. */}
        <Show when={props.info === null && props.searching !== undefined}>
          <span class="muted accounts-install">
            {props.searching ? text.looking : "\u00a0"}
          </span>
        </Show>
        <Show when={!held() && props.info}>
          {(info) => (
            <Show
              when={info().installed}
              fallback={
                <span class="accounts-install">
                  <span>{text.notInstalled}</span>
                  <a
                    href={facts.install}
                    target="_blank"
                    rel="noopener noreferrer"
                  >
                    {text.install}
                  </a>
                  {install.button()}
                </span>
              }
            >
              <InstalledVersion version={info().version} />
            </Show>
          )}
        </Show>
        <Show when={!held() && !props.inPlace}>{add.menu()}</Show>
      </div>
      <Show when={openCode}>
        <p>{text.openCode2Description}</p>
        <p class="muted accounts-client-hint">{text.openCode2Off}</p>
        <Show when={!held()}>
          <p class="muted accounts-client-hint">{text.openCode2Search}</p>
        </Show>
      </Show>
      {install.panel()}

      <Show
        when={accounts().length > 0 && !accounts().some((a) => a.is_default)}
      >
        <p class="accounts-warning">
          {text.noDefault(text.clients[props.client])}
        </p>
      </Show>
      <Show
        when={accounts().length > 0}
        fallback={
          <p class="muted">{held() ? text.openCode2Pending : text.none}</p>
        }
      >
        <ul class="accounts-list">
          <For each={accounts()} keyed={(account) => account.id}>
            {(account) => (
              <AccountItem
                inPlace={props.inPlace}
                installed={props.info?.installed === true}
                core={props.core}
                actions={props.actions}
                account={account}
                candidates={props.candidates}
                onAddHome={() => void add.addFolder()}
                onDetected={props.onDetected}
                onChanged={props.onChanged}
              />
            )}
          </For>
        </ul>
      </Show>

      <Show when={!held() && props.inPlace} fallback={add.body()}>
        {add.inPlace()}
      </Show>

      <Show when={single}>
        <Show
          when={accounts().length === 0}
          fallback={<p class="muted">{text.antigravity.single}</p>}
        >
          <Show when={firstHome()}>
            <div class="accounts-note">
              <p>{text.antigravity.fixed}</p>
              <ol class="accounts-ordered">
                <li>{text.antigravity.install}</li>
                <li>{text.antigravity.signIn}</li>
                <li>{text.antigravity.add}</li>
              </ol>
              <a href={facts.install} target="_blank" rel="noopener noreferrer">
                {text.steps.vendor}
              </a>
            </div>
          </Show>
        </Show>
      </Show>
    </section>
  );
}

/**
 * An installed client's line. A version is one word of up to 64 characters,
 * and a second line would move the accounts below (ADE-815): a line that does
 * not fit is cut, and only then it is a button that opens it.
 */
function InstalledVersion(props: { version: string | null }) {
  const [cut, setCut] = createSignal(false);
  const [open, setOpen] = createSignal(false);
  const sentence = () => text.installed(props.version);
  let line: HTMLElement | undefined;
  // An open line is not cut, so it says nothing of the closed one.
  const measure = () => {
    if (line && !open()) setCut(line.scrollWidth > line.clientWidth);
  };
  let observer: ResizeObserver | undefined;
  // The span and the button take each other's place, so each is watched anew.
  const watch = (element: HTMLElement) => {
    line = element;
    observer?.disconnect();
    observer?.observe(element);
  };
  onSettled(() => {
    observer = new ResizeObserver(measure);
    if (line) observer.observe(line);
    // The font arrives without changing the size of the line's box.
    void document.fonts.ready.then(measure);
    return () => observer?.disconnect();
  });
  createEffect(sentence, measure);
  return (
    <span class="muted accounts-install accounts-version" translate="no">
      <Show
        when={cut()}
        fallback={
          <span ref={watch} class="accounts-version-line">
            {sentence()}
          </span>
        }
      >
        <button
          ref={watch}
          type="button"
          class="quiet accounts-version-line"
          aria-expanded={open() ? "true" : "false"}
          onClick={() => setOpen((shown) => !shown)}
        >
          {sentence()}
        </button>
      </Show>
    </span>
  );
}

/** What the chip says: a folder nobody can use comes before its last sign-in. */
function chipText(account: Common_Account): string {
  const refused = refusedHome(account);
  if (refused) return text.homeChip[refused];
  if (account.key) return text.keys.chip[account.key.state];
  if (account.client === "open_code2" && account.sign_in.state === "configured")
    return text.signIn.signed_in;
  return text.signIn[account.sign_in.state];
}

function signInText(account: Common_Account): string {
  return [chipText(account), knownText(account)].filter(Boolean).join(": ");
}

/** The person and the plan the record has. */
function knownText(account: Common_Account): string {
  return [account.sign_in.identity, account.sign_in.plan]
    .filter(Boolean)
    .join(", ");
}

function activeSignIn(state: Common_Account["sign_in"]["state"]): boolean {
  return state === "signed_in" || state === "configured";
}

function AccountItem(props: {
  inPlace?: boolean;
  installed: boolean;
  core: CoreActions;
  actions: AccountActions;
  account: Accessor<Common_Account>;
  candidates: readonly Common_AccountHomeCandidate[];
  /** Opens the client's «Добавить папку», for an account whose folder moved. */
  onAddHome: () => void;
  onDetected: (found: Detected) => void;
  onChanged: () => void;
}) {
  const account = props.account;
  const keyClient = () => {
    const { client, key } = account();
    if (key && (client === "claude_code" || client === "codex")) return client;
  };
  const action = createAction(props.core);
  // When the client gives no answer, the core keeps the stored sign-in time.
  const [unanswered, setUnanswered] = createSignal<{
    at: string | null;
    missing: boolean;
    settings?: Result<"account.check_sign_in">["settings"];
  }>();
  const antigravitySubscription = () =>
    account().client === "antigravity" && account().kind === "subscription";
  const noNewAnswer = () => {
    const check = unanswered();
    return check?.at === account().sign_in.checked_at ? check : undefined;
  };
  const unansweredText = (
    check: NonNullable<ReturnType<typeof unanswered>>,
  ) => {
    if (check.settings)
      return text.settingsInTheWay[check.settings.reason](check.settings.path);
    const client = text.clients[account().client];
    return check.missing
      ? text.checkClientMissing(client)
      : text.noNewAnswer(client);
  };
  const answer = createAnswerView(
    () => action.error() ?? noNewAnswer(),
    action.running,
  );
  const [confirming, setConfirming] = createSignal(false);
  const removalVendor = () => {
    const client = keyClient();
    return client ? keyVendorInfo[client] : undefined;
  };
  const removalImpact = createRemovalImpact(
    props.core,
    props.actions,
    confirming,
    () => account().id,
  );
  const checkingRemoval = () => removalImpact().phase !== "done";
  const [editing, setEditing] = createSignal(false);
  // The folder, billing and the vendor's steps open under the line.
  const [details, setDetails] = createSignal(false);
  /** The presses for a new review of the files since the details were opened. */
  const [reviews, setReviews] = createSignal(0);
  const [openedFromLink, setOpenedFromLink] = createSignal(false);
  const detailsId = createUniqueId();
  const [activity, setActivity] = createSignal<
    | "settingDefault"
    | "removing"
    | "openingSignIn"
    | "checkingSignIn"
    | "checkingFolder"
  >("settingDefault");
  const [signInTab, setSignInTab] = createSignal<{
    id: string;
    before: Common_Account["sign_in"];
  }>();
  const [checkEnded, setCheckEnded] = createSignal(false);
  const [signInConfirmed, setSignInConfirmed] = createSignal<{
    identity: string | null;
  }>();
  const terminalHeading = createUniqueId();
  let heading: HTMLHeadingElement | undefined;
  let signInRetry: HTMLButtonElement | undefined;
  let signInSection: HTMLElement | undefined;
  let readySignInScreen: HTMLElement | undefined;
  let revealWhenReady: ((screen: HTMLElement) => void) | undefined;
  let accountRow: HTMLLIElement | undefined;
  let keyControls: HTMLElement | undefined;
  let sameButton: HTMLButtonElement | undefined;
  const rowId = () => accountSettingsId(account().id);
  const openLinkedAccount = () => {
    const linkedKey = new URLSearchParams(location.search).get("account_key");
    if (location.hash !== `#${rowId()}` && linkedKey !== account().id) return;
    setOpenedFromLink(true);
    setDetails(true);
    queueMicrotask(() => {
      const target = keyControls ?? accountRow;
      if (!target?.isConnected) return;
      target.focus({ preventScroll: true });
      target.scrollIntoView({ block: "center" });
    });
  };
  onSettled(() => {
    openLinkedAccount();
    window.addEventListener("popstate", openLinkedAccount);
    return () => window.removeEventListener("popstate", openLinkedAccount);
  });
  const terminal = () => {
    const tab = signInTab();
    return tab ? props.core.terminal(tab.id) : undefined;
  };
  // Attaching publishes a terminal update. Only a different terminal or
  // generation needs a new attachment.
  const view = createMemo(
    () => {
      const current = terminal();
      return current && { id: current.id, generation: current.generation };
    },
    {
      equals: (previous, next) =>
        previous?.id === next?.id && previous?.generation === next?.generation,
    },
  );
  const terminalState = createMemo(() => terminal()?.state);
  const tabToFocus = createMemo(() => (view() ? signInTab() : undefined));
  // Only a connected client that is not the owner's is remote: a desktop
  // that is reconnecting has no client yet and is still the owner's.
  const remote = () => {
    const principal = props.core.terminalClient()?.welcome.principal.kind;
    return principal !== undefined && principal !== "owner";
  };
  const refused = () => refusedHome(account());
  const signInResult = createMemo(() => {
    const attempt = signInTab();
    const tab = terminal();
    if (!attempt || !tab || (tab.state !== "exited" && tab.state !== "lost"))
      return;
    if (refused() || tab.state === "lost") return "incomplete";

    const { client, sign_in: after } = account();
    const { before } = attempt;
    const exit = tab.exit;
    const status = exit?.status;
    const exitedWell =
      exit?.reason === "exited" &&
      !exit.forced &&
      (status?.kind === "unix_code" || status?.kind === "windows_code") &&
      status.code === 0;
    if (client === "open_code2" && exit) {
      if (exitedWell) return "confirmed";
      return activeSignIn(before.state) ? "previous" : "incomplete";
    }

    // The account can still carry the check from before this attempt.
    if (
      !exit ||
      !after.checked_at ||
      after.checked_at < exit.at ||
      after.checked_at === before.checked_at
    )
      return checkEnded() ? "incomplete" : "checking";
    if (!activeSignIn(after.state)) return "incomplete";
    if (
      exitedWell ||
      before.state === "signed_out" ||
      before.state === "expired"
    )
      return "confirmed";
    if (before.identity && after.identity)
      return before.identity === after.identity ? "previous" : "confirmed";
    return "active";
  });
  const signInFailure = () => {
    switch (signInResult()) {
      case "incomplete":
        return text.signInResult.incomplete;
      case "previous":
        return text.signInResult.previous;
      case "active":
        return text.signInResult.active;
    }
  };
  function closeSignIn() {
    const focused = document.activeElement;
    const restore =
      !focused || focused === document.body || signInSection?.contains(focused);
    setSignInTab(undefined);
    if (restore) accountRow?.focus();
  }
  let checkDeadline: number | undefined;
  onReturn(() => {
    // A suspended page can return before its waiting timer gets to run.
    if (checkDeadline !== undefined && Date.now() >= checkDeadline)
      setCheckEnded(true);
  });
  createEffect(signInResult, (result) => {
    if (result === "confirmed") {
      const identity = account().sign_in.identity;
      const previous = signInTab()?.before.identity;
      setSignInConfirmed({
        identity: previous && previous !== identity ? identity : null,
      });
      closeSignIn();
    } else if (result === "checking") {
      checkDeadline = Date.now() + signInWaitMs;
      const timer = setTimeout(() => setCheckEnded(true), signInWaitMs);
      return () => {
        checkDeadline = undefined;
        clearTimeout(timer);
      };
    } else if (result) {
      setCheckEnded(true);
    }
  });
  createEffect(
    () => [account().sign_in.state, refused()] as const,
    ([state, blocked], previous) => {
      if (blocked || (state !== previous?.[0] && !activeSignIn(state)))
        setSignInConfirmed(undefined);
    },
  );
  // ADE-946: asked once the account is connected. Any other press here passes it by.
  const [checkingCharges, setCheckingCharges] = createSignal(false);
  const canCheckCharges = () => askedAccounts([account()]).length > 0;
  const showChargeDetails = () =>
    details() &&
    canCheckCharges() &&
    programChecksCharges(account()) &&
    !refused();
  const chargesUnknown = () =>
    account().overage === "unknown" &&
    account().extra_charges?.codex_top_up !== "dont_know" &&
    canCheckCharges();
  const chargesAfterSignIn = () => !!signInConfirmed() && chargesUnknown();
  // Its only way on is the person's word about the folder (accounts.md 1.3).
  const replaced = () => refused() === "changed";
  // Another person than the account's own is signed in there, both by name.
  const otherPerson = () => {
    const there = replaced() && account().home.signed_in_as;
    const own = account().sign_in.identity;
    return there && own ? text.anotherPerson(there, own) : null;
  };
  // Antigravity is checked by its usage command (accounts.md 1.5) but has no
  // sign-in tab: the owner signs in with the vendor's own `agy` (1.8).
  const canCheckSignIn = () =>
    !replaced() &&
    !account().key &&
    (account().client === "claude_code" ||
      account().client === "codex" ||
      account().client === "antigravity");
  // Qwen Code and OpenCode 2 have a sign-in tab but no status command to
  // check (accounts.md 1.5, 1.8): the core reads Qwen's folder after the tab
  // ends, and how OpenCode's command ended. OpenCode's tab takes a provider's
  // sign-in or its key, so there the kind says only who pays.
  const canSignIn = () =>
    account().client === "open_code2" ||
    ((account().client === "claude_code" ||
      account().client === "codex" ||
      account().client === "qwen_code") &&
      account().kind === "subscription" &&
      reportedKind(account().sign_in) === "subscription");
  const showInlineSignIn = () =>
    openedFromLink() &&
    details() &&
    !view() &&
    !replaced() &&
    canSignIn() &&
    account().sign_in.state === "signed_out";
  // A new OpenCode folder has one step left, so the row says it in the open;
  // in the wizard any account that nobody has signed in to does, once its
  // client is installed.
  const signInLeft = () =>
    !replaced() &&
    canSignIn() &&
    !view() &&
    ((account().client === "open_code2" &&
      account().sign_in.state === "unknown") ||
      (props.inPlace === true &&
        props.installed &&
        account().sign_in.state !== "signed_in" &&
        account().sign_in.state !== "configured"));

  // Keep the heading's focus even when the terminal's code or fonts are slow.
  // A second press can also return the same terminal from the core.
  createEffect(tabToFocus, (tab) => {
    const title = heading;
    if (!tab || !title) return;
    // Finish moving to the heading before recording the page's scroll position.
    title.focus({ preventScroll: true });
    title.scrollIntoView({
      block: "nearest",
      inline: "nearest",
      behavior: "instant",
    });
    const ports = signInScrollports(title);
    const positions = ports.map((port) => port.scrollTop);
    const moved = () =>
      ports.some((port, index) => port.scrollTop !== positions[index]);
    const listeners = new AbortController();
    const stop = () => {
      listeners.abort();
      revealWhenReady = undefined;
    };
    document.addEventListener(
      "scroll",
      () => {
        if (moved()) stop();
      },
      { capture: true, signal: listeners.signal },
    );
    title.addEventListener("blur", stop, { signal: listeners.signal });
    revealWhenReady = (screen) => {
      stop();
      if (document.activeElement === title && !moved())
        revealSignInScreen(title, screen, ports);
    };
    if (readySignInScreen && signInSection?.contains(readySignInScreen))
      revealWhenReady(readySignInScreen);
    return stop;
  });

  // The subscription's quota error the core recorded (accounts.md 4.1, 4.5).
  const quota = () => {
    const reading = account().limits;
    return account().client === "qwen_code" &&
      reading?.source === "qwen_quota_error"
      ? reading
      : null;
  };

  const generator = () =>
    props.candidates.find(
      (candidate) =>
        candidate.account_id === account().id ||
        candidate.path === account().home.path,
    )?.generator ?? null;

  // A handover ends what offers the block; its answer stands there until the
  // details are closed.
  const generatorShown = createMemo<boolean>(
    (shown) =>
      details() &&
      account().home.origin === "adopted" &&
      !refused() &&
      (shown ||
        account().projection === "external" ||
        generator() !== null ||
        handoverTrouble(account())?.fix === "review"),
  );

  async function makeDefault() {
    setActivity("settingDefault");
    await action.run(() => props.actions.setDefault(account().id), "shown");
  }

  const [unlockForRemoval, setUnlockForRemoval] = createSignal(false);
  const lockedRemoval = () => {
    const error = action.error();
    return (
      account().key &&
      activity() === "removing" &&
      error instanceof CoreError &&
      error.payload.details.reason === "store_locked"
    );
  };

  async function remove() {
    if (action.running()) return;
    setUnlockForRemoval(account().key?.state === "locked" || !!lockedRemoval());
    setConfirming(false);
    answer.pressed();
    setActivity("removing");
    if (
      await action.run(
        (track) => props.actions.remove(account().id, track),
        "shown",
      )
    )
      props.onChanged();
  }

  function signIn() {
    setActivity("openingSignIn");
    const before = account().sign_in;
    const show = (id: string) => {
      const running = signInTab();
      if (running?.id !== id) setCheckEnded(false);
      setSignInTab({
        id,
        before: running?.id === id ? running.before : before,
      });
    };
    void action.run(async (track) => {
      try {
        show(await props.actions.signIn(account().id, track));
      } catch (error) {
        if (error instanceof CoreError && error.code === "conflict") {
          const { state, terminal_id } = error.payload.details;
          if (state === "sign_in_running" && typeof terminal_id === "string") {
            show(terminal_id);
            return;
          }
        }
        throw error;
      }
    });
  }

  function checkSignIn() {
    setActivity("checkingSignIn");
    setUnanswered(undefined);
    const { id, client, sign_in } = account();
    const at = sign_in.checked_at;
    void action.run(async () => {
      const { account: checked, settings } =
        await props.actions.checkSignIn(id);
      if (settings) {
        const { checked_at } = checked.sign_in;
        setUnanswered({ at: checked_at, missing: false, settings });
        return;
      }
      if (checked.sign_in.checked_at !== at) return;
      const detected = await props.actions.detect().catch(() => undefined);
      const info = detected?.clients.find((entry) => entry.client === client);
      if (detected) props.onDetected(detected);
      setUnanswered({
        at,
        missing: info?.installed === false && info.program === null,
      });
    }, "shown");
  }

  function askRemoval() {
    setEditing(false);
    setConfirming(true);
  }

  /** The person says that the folder now at this path is this account. */
  async function takeFolder() {
    setActivity("checkingFolder");
    let signedOut = false;
    const taken = await action.run(async () => {
      const row = await props.actions.sameAccount(account().id);
      signedOut = row.sign_in.state === "signed_out";
    }, "shown");
    if (!taken) {
      // The button lost the focus while it was disabled.
      onSettled(() => {
        (sameButton?.isConnected ? sameButton : accountRow)?.focus();
      });
      return;
    }
    // Only the sign-in is left then, so its button stands in the open.
    if (signedOut) {
      setOpenedFromLink(true);
      setDetails(true);
    }
    // The pressed button is gone from the row.
    accountRow?.focus();
  }

  /** The press of `run`, whose refusal stands at `control`. */
  const from = (control: string, run: () => unknown) => () => {
    setUnanswered(undefined);
    answer.pressed(control);
    void run();
  };
  const refusal = (control?: string) => (
    <Show when={answer.at(control) && action.error()}>
      {(error) => (
        <>
          <ErrorMessage
            error={error()}
            lineOnly={activity() === "removing" && !!removalVendor()}
            texts={(code, details) => {
              const vendor = removalVendor();
              if (
                activity() === "removing" &&
                vendor &&
                code === "key_unusable"
              )
                return keyErrorText(details.reason, "remove", vendor.name);
              return accountErrorText(code, details);
            }}
            place={answer.place}
          />
          <Show when={lockedRemoval()}>
            <button
              type="button"
              disabled={action.running()}
              onClick={() => void remove()}
            >
              {text.keys.retry}
            </button>
          </Show>
          <Show when={installFix(error(), account().client)}>
            {(fix) => (
              <a
                class="account-fix"
                href={fix().href}
                target="_blank"
                rel="noopener noreferrer"
              >
                {fix().label}
              </a>
            )}
          </Show>
          <Show when={homeMissing(error())}>
            <div class="account-fix" role="group">
              <p translate="no">
                {strings.core.unusableFix.missing(account().home.path)}
              </p>
              <p>{strings.core.unusableFix.moved}</p>
              <button
                type="button"
                class="quiet"
                onClick={() => {
                  action.clear();
                  props.onAddHome();
                }}
              >
                {strings.core.unusableFix.addHome}
              </button>
              <button
                type="button"
                class="quiet"
                onClick={() => {
                  action.clear();
                  askRemoval();
                }}
              >
                {strings.core.unusableFix.removeEntry}
              </button>
            </div>
          </Show>
        </>
      )}
    </Show>
  );

  return (
    <li
      class="account"
      id={rowId()}
      data-account-id={account().id}
      tabindex={-1}
      ref={(element) => (accountRow = element)}
      onClick={(event) => {
        if (
          signInConfirmed() &&
          event.target instanceof Element &&
          event.target.closest("button, a, input, select, textarea, summary")
        )
          setSignInConfirmed(undefined);
      }}
    >
      <div class="account-line">
        <button
          type="button"
          class="account-toggle"
          aria-label={text.details(account().label)}
          aria-expanded={details() ? "true" : "false"}
          aria-controls={detailsId}
          onClick={() => {
            setReviews(0);
            setDetails(!details());
          }}
        >
          <ChevronRight />
          <span class="account-label">{account().label}</span>
        </button>
        <Show when={account().is_default}>
          <span class="ov-badge accounts-default">{text.isDefault}</span>
        </Show>
        <span
          class="account-chip"
          data-state={
            refused() ?? account().key?.state ?? account().sign_in.state
          }
          title={signInText(account())}
          aria-live="polite"
        >
          {chipText(account())}
        </span>
        <MoreMenu label={text.more(account().label)}>
          <Show
            when={
              canSignIn() && !replaced() && !showInlineSignIn() && !signInLeft()
            }
          >
            <button
              type="button"
              disabled={action.running()}
              onClick={from("menu", signIn)}
            >
              <ClientMark client={account().client} />
              {text.signInButton}
            </button>
          </Show>
          <Show when={canCheckSignIn()}>
            <button
              type="button"
              disabled={action.running()}
              onClick={from("menu", checkSignIn)}
            >
              {text.checkSignIn}
            </button>
          </Show>
          <Show when={!account().is_default}>
            <button
              type="button"
              aria-label={text.makeDefaultLabel(account().label)}
              disabled={action.running()}
              onClick={from("menu", makeDefault)}
            >
              {text.makeDefault}
            </button>
          </Show>
          <button
            type="button"
            aria-label={text.editLabel(account().label)}
            aria-expanded={editing() ? "true" : "false"}
            disabled={action.running()}
            onClick={(event) => {
              setConfirming(false);
              const opening = !editing();
              setEditing(opening);
              // Review N3: the form takes the focus the menu had.
              const item = event.currentTarget.closest("li");
              if (opening)
                onSettled(() =>
                  item
                    ?.querySelector<HTMLElement>(
                      "form input:not([type='hidden']):not(:disabled)",
                    )
                    ?.focus(),
                );
            }}
          >
            {text.edit}
          </button>
          <button
            type="button"
            aria-label={text.removeLabel(account().label)}
            disabled={action.running() || confirming()}
            onClick={askRemoval}
          >
            {text.remove}
          </button>
        </MoreMenu>
      </div>
      <div class={signInConfirmed() ? "accounts-note" : "visually-hidden"}>
        <p role="status">
          {signInConfirmed() ? text.signInResult.confirmed : ""}
          <Show when={signInConfirmed()?.identity}>
            {(identity) => (
              <>
                <br />
                <span translate="no">{identity()}</span>
              </>
            )}
          </Show>
        </p>
        <p
          class={chargesAfterSignIn() ? undefined : "visually-hidden"}
          role="status"
        >
          {chargesAfterSignIn() ? text.extraCharges.unchecked : ""}
        </p>
        <Show when={chargesAfterSignIn()}>
          <button
            type="button"
            class="ov-button"
            aria-haspopup="dialog"
            onClick={() => setCheckingCharges(true)}
          >
            {text.extraCharges.check}
          </button>
        </Show>
      </div>
      <Show when={checkingCharges()}>
        <ExtraChargesDialog
          actions={props.actions}
          accountId={account().id}
          onClose={() => {
            setCheckingCharges(false);
            accountRow?.focus({ preventScroll: true });
          }}
        />
      </Show>
      {refusal("menu")}
      <Show when={answer.at("menu") && noNewAnswer()}>
        {(check) => (
          <p
            class="accounts-note press-answer"
            role="status"
            ref={answer.place}
          >
            {unansweredText(check())}
          </p>
        )}
      </Show>
      <Show
        when={
          antigravitySubscription() &&
          !account().antigravity_google_cloud &&
          !activeSignIn(account().sign_in.state) &&
          !refused() &&
          !noNewAnswer()
        }
      >
        <p class="accounts-note" role="status">
          {strings.core.unusable.antigravity_subscription_unverified}
        </p>
      </Show>
      <Show when={replaced() ? null : refused()}>
        {(state) => <p class="accounts-warning">{text.homeState[state()]}</p>}
      </Show>
      <Show when={replaced()}>
        <div class="accounts-note accounts-changed">
          <p>{text.homeState.changed}</p>
          <Show when={otherPerson()}>
            {(who) => (
              <>
                <p>{who()}</p>
                <p>{text.anotherAccount}</p>
              </>
            )}
          </Show>
          <div class="core-form-actions">
            {/* With another person there, taking the folder is not the first offer. */}
            <Show when={otherPerson()}>
              <button
                type="button"
                class="primary"
                disabled={action.running() || confirming()}
                onClick={askRemoval}
              >
                {strings.core.unusableFix.removeEntry}
              </button>
            </Show>
            <button
              type="button"
              ref={(element) => (sameButton = element)}
              class={otherPerson() ? "quiet" : "primary"}
              disabled={action.running()}
              onClick={from("folder", takeFolder)}
            >
              {text.sameAccount}
            </button>
          </div>
          {refusal("folder")}
          <Show when={!otherPerson()}>
            <p class="muted">{text.anotherAccount}</p>
          </Show>
        </div>
      </Show>
      {/* The folder can change once more under the press, and the note goes. */}
      <Show when={!replaced()}>{refusal("folder")}</Show>
      <Show when={quota()}>
        <p class="accounts-warning" role="status">
          {text.qwen.quotaUsed}
        </p>
      </Show>
      <HandoverState
        core={props.core}
        actions={props.actions}
        account={account()}
        onReview={() => {
          setDetails(true);
          setReviews((presses) => presses + 1);
        }}
        row={() => accountRow}
      />
      <Show when={signInLeft()}>
        <div class="accounts-note">
          <p>
            {account().client !== "open_code2"
              ? text.signInLeft
              : account().kind === "subscription"
                ? text.openCode2SignIn
                : text.openCode2KeySignIn}
          </p>
          <Show when={remote() && !props.inPlace}>
            <p class="muted">{text.signInOnHost}</p>
          </Show>
          <div class="core-form-actions">
            <button
              type="button"
              class="primary"
              disabled={action.running()}
              onClick={from("note", signIn)}
            >
              {text.signInButton}
            </button>
          </div>
          {refusal("note")}
        </div>
      </Show>
      <div id={detailsId} class="account-details" hidden={!details()}>
        <dl class="account-facts">
          <div>
            <dt>{text.facts.home}</dt>
            <dd>
              <span class="path" translate="no">
                {account().home.path}
              </span>
              <span class="muted">
                {(() => {
                  const {
                    client,
                    home: { location },
                  } = account();
                  return location === "client_default"
                    ? text.location.client_default(text.clients[client])
                    : text.location[location];
                })()}
              </span>
            </dd>
          </div>
          <Show when={knownText(account())}>
            <div>
              <dt>{text.facts.signIn}</dt>
              <dd>
                {refused() ? knownText(account()) : signInText(account())}
              </dd>
            </div>
          </Show>
          <Show when={!keyClient()}>
            <div>
              <dt>{text.facts.billing}</dt>
              <dd>{billingText(account())}</dd>
            </div>
          </Show>
          <Show when={quota()}>
            {(reading) => (
              <div>
                <dt>{text.facts.quota}</dt>
                <dd>{text.qwen.quotaFact(reading().read_at)}</dd>
              </div>
            )}
          </Show>
          <Show when={account().client === "qwen_code"}>
            <div>
              <dt>{text.facts.history}</dt>
              <dd>
                {account().home.origin === "created"
                  ? text.qwen.historyShared
                  : text.qwen.historyOwn}
              </dd>
            </div>
          </Show>
          <Show when={account().kind === "subscription"}>
            <div>
              <dt>{text.ceiling.title}</dt>
              <dd aria-live="polite">{ceilingText(account())}</dd>
            </div>
          </Show>
          <div>
            <dt>{text.facts.projection}</dt>
            <dd>{text.projection[account().projection]}</dd>
          </div>
        </dl>
        <Show when={showChargeDetails()}>
          <div class="accounts-note">
            <Show when={programChargeLine(account())}>
              {(line) => <p aria-live="polite">{line()}</p>}
            </Show>
            <Show when={!chargesAfterSignIn()}>
              <button
                type="button"
                class="ov-button"
                aria-haspopup="dialog"
                onClick={() => setCheckingCharges(true)}
              >
                {account().extra_charges?.last_known
                  ? text.extraCharges.checkAgain
                  : text.extraCharges.check}
              </button>
            </Show>
          </div>
        </Show>
        <Show when={generatorShown()}>
          <GeneratorChoices
            core={props.core}
            actions={props.actions}
            account={account()}
            reviews={reviews()}
            onHandedOver={() => {
              flush();
              accountRow
                ?.querySelector("[data-handover]")
                ?.scrollIntoView({ block: "nearest" });
            }}
          />
        </Show>
        <Show
          when={keyClient()}
          fallback={
            <AccountSteps
              account={account()}
              remote={remote()}
              signInAvailable={canSignIn()}
            />
          }
        >
          {(client) => (
            <Show when={details()}>
              <KeyControls
                ref={(element) => (keyControls = element)}
                core={props.core}
                client={client()}
                account={account()}
                onChanged={props.onChanged}
              />
            </Show>
          )}
        </Show>
        <Show when={showInlineSignIn()}>
          <button
            type="button"
            disabled={action.running()}
            onClick={from("details", signIn)}
          >
            {text.signInButton}
          </button>
          {refusal("details")}
        </Show>
        <Show when={canSignIn() && remote() && !signInLeft()}>
          <p class="muted">{text.signInOnHost}</p>
        </Show>
      </div>
      <Show when={confirming()}>
        <div
          class="core-confirm account-remove-confirm"
          role="group"
          aria-label={text.removeLabel(account().label)}
          onKeyDown={dropRepeatedEnter}
        >
          <Show
            when={removalVendor()}
            fallback={
              <p>{text.confirmRemove(account().label, account().home.path)}</p>
            }
          >
            {(vendor) => (
              <>
                <p>{text.keys.removeAccountNote(vendor().name)}</p>
                <a href={vendor().keys} target="_blank" rel="noreferrer">
                  {text.keys.openKeys}
                </a>
              </>
            )}
          </Show>
          <Show when={removalImpact().phase === "checking"}>
            <p role="status">{text.removeImpact.checking}</p>
          </Show>
          <Show when={removalImpact().projects.length === 1}>
            <p role="status">
              {text.removeImpact.single(removalImpact().projects[0]!)}
            </p>
          </Show>
          <Show when={removalImpact().projects.length > 1}>
            <div class="account-remove-impact" role="status">
              <p>{text.removeImpact.multiple}</p>
              <ul>
                <For each={removalImpact().projects.slice(0, 3)}>
                  {(project) => <li>{project}</li>}
                </For>
              </ul>
              <Show when={removalImpact().projects.length > 3}>
                <p>
                  {text.removeImpact.more(removalImpact().projects.length - 3)}
                </p>
              </Show>
            </div>
          </Show>
          <Show when={removalImpact().incomplete}>
            <p role="status">{text.removeImpact.incomplete}</p>
          </Show>
          <button
            type="button"
            onClick={() => void remove()}
            hidden={checkingRemoval()}
            disabled={checkingRemoval() || action.running()}
          >
            {removalVendor()
              ? text.keys.removeAccount
              : text.confirmRemoveButton}
          </button>
          <button
            ref={(element) => {
              if (removalVendor()) {
                queueMicrotask(() => {
                  if (element.isConnected) element.focus();
                });
              }
            }}
            type="button"
            class="quiet"
            hidden={!removalVendor() && checkingRemoval()}
            onClick={() => setConfirming(false)}
          >
            {text.cancel}
          </button>
        </div>
      </Show>
      <Progress action={action} what={text[activity()]} />
      <Show
        when={
          action.running() && activity() === "removing" && unlockForRemoval()
        }
      >
        <p>{text.keys.unlockPrompt}</p>
      </Show>
      {refusal()}
      <Show when={props.core.terminalClient()} keyed>
        {(connected) => (
          <Show when={view()}>
            {(current) => (
              <section
                class="account-sign-in"
                aria-labelledby={terminalHeading}
                ref={(element) => (signInSection = element)}
              >
                <h5
                  id={terminalHeading}
                  tabindex="-1"
                  // Integer scroll offsets can clip a fractional top edge.
                  style={{ "scroll-margin-block-start": "1px" }}
                  ref={(element) => (heading = element)}
                >
                  {text.signInTerminal(account().label)}
                </h5>
                <Show when={terminalState() === "running"}>
                  <p class="muted">
                    {account().client === "qwen_code"
                      ? text.qwen.finishSignIn
                      : account().client === "open_code2"
                        ? text.openCode2FinishSignIn
                        : text.finishSignIn}
                  </p>
                </Show>
                <Show when={signInResult() === "checking"}>
                  <p class="muted" role="status">
                    {text.checkingSignIn}
                  </p>
                </Show>
                <Show when={signInFailure()}>
                  {(failure) => (
                    <div class="accounts-note">
                      <p role="status">
                        <strong>{failure()}</strong>
                      </p>
                      <div class="core-form-actions">
                        <button
                          type="button"
                          class="primary"
                          ref={(element) => (signInRetry = element)}
                          disabled={action.running()}
                          onClick={from("terminal", signIn)}
                        >
                          {text.signInResult.retry}
                        </button>
                        <button
                          type="button"
                          class="quiet"
                          onClick={closeSignIn}
                        >
                          {text.installClient.close}
                        </button>
                      </div>
                      {refusal("terminal")}
                    </div>
                  )}
                </Show>
                <TerminalView
                  client={connected}
                  terminalId={current().id}
                  generation={current().generation}
                  // The sign-in runs the client itself: Ctrl+V pastes a code.
                  agentRuns
                  label={strings.terminal.screen}
                  onScreenReady={(screen) => {
                    readySignInScreen = screen;
                    revealWhenReady?.(screen);
                  }}
                  ended={
                    terminalState() === "exited" || terminalState() === "lost"
                  }
                  signInResultFocus={() =>
                    signInRetry?.isConnected && !signInRetry.disabled
                      ? signInRetry
                      : heading
                  }
                />
              </section>
            )}
          </Show>
        )}
      </Show>
      <Show when={editing()}>
        <AccountForm
          core={props.core}
          actions={props.actions}
          client={account().client}
          mode={{ kind: "update", account: account(), generator: generator() }}
          count={0}
          hasDefault
          onDone={() => setEditing(false)}
          onCancel={() => setEditing(false)}
        />
      </Show>
    </li>
  );
}

/**
 * The vendor's own steps (accounts.md 1.7, 1.8): how to sign in to a
 * subscription in this home, or how to set up a key ADE never holds.
 */
function AccountSteps(props: {
  account: Common_Account;
  /** The screen is on a device other than the computer running adehq. */
  remote: boolean;
  signInAvailable: boolean;
}) {
  const account = () => props.account;
  const facts = () => clientFacts[account().client];
  const subscription = () => account().kind === "subscription";
  const setUp = () =>
    account().sign_in.state === "signed_in" ||
    account().sign_in.state === "configured";
  // Another key for OpenCode is typed in its sign-in, which the row's menu keeps.
  const shown = () =>
    !setUp() ||
    (subscription()
      ? props.signInAvailable
      : account().client !== "open_code2");
  const command = () => (subscription() ? facts().signIn : facts().keyCommand);

  return (
    <Show when={shown()}>
      <details class="accounts-steps">
        <summary>{subscription() ? text.steps.signIn : text.steps.key}</summary>
        <Show when={subscription() && account().client === "claude_code"}>
          <ClaudeSignInNote />
        </Show>
        <Show when={!subscription() && account().client === "claude_code"}>
          <p>{text.steps.claudeKey}</p>
        </Show>
        <Show when={!subscription() && account().client === "antigravity"}>
          <p>{text.steps.antigravityKey}</p>
        </Show>
        <Show when={command()}>
          {(line) => (
            <>
              <p>{props.remote ? text.steps.runOnHost : text.steps.run}</p>
              <code class="accounts-command" translate="no">
                {inHome(account(), line())}
              </code>
            </>
          )}
        </Show>
        <Show when={account().client === "qwen_code"}>
          <p>{subscription() ? text.steps.qwenAuth : text.steps.qwenKey}</p>
        </Show>
        <Show when={subscription() && account().client === "antigravity"}>
          <p>{text.steps.antigravitySwitch}</p>
        </Show>
        <a href={facts().auth} target="_blank" rel="noopener noreferrer">
          {text.steps.vendor}
        </a>
      </details>
    </Show>
  );
}
