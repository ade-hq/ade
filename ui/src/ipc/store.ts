import { createSignal } from "solid-js";
import { CoreClient, CoreError } from "./client";
import { replacesInstall } from "./installs";
import type { Args, Result } from "./wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AdapterRole,
  Common_ControlApproval,
  Common_ControlSession,
  Common_person_stopped_work,
  Common_ProjectCreation,
  Wire,
} from "./wire.generated";

type Snapshot = NonNullable<Result<"events.subscribe">["snapshot"]>;
type Cursor = Wire["cursor"];
type EventData<Name extends Wire["subscriptionEvent"]["name"]> = Extract<
  Wire["subscriptionEvent"],
  { name: Name }
>["data"];

function upsert<T>(
  entities: readonly T[],
  value: T,
  key: (item: T) => string,
): readonly T[] {
  const index = entities.findIndex((entity) => key(entity) === key(value));
  if (index === -1) return [...entities, value];
  const updated = [...entities];
  updated[index] = value;
  return updated;
}

const id = (entity: { id: string }) => entity.id;

/** A cosmetic edit or a timestamp-only sign-in check leaves the start decision alone. */
function resolveInputs(account: Common_Account): string {
  const { checked_at: _checkedAt, ...signIn } = account.sign_in;
  return JSON.stringify([
    account.client,
    account.kind,
    account.is_default,
    account.home,
    signIn,
    account.limits,
    account.limit_ceiling_percent,
    account.ceiling,
    account.overage,
    account.extra_charges,
    account.antigravity_google_cloud,
    account.projection,
    account.projection_state,
  ]);
}

type Subscription = {
  client: CoreClient;
  sub?: number;
  cleanup: (() => void)[];
};
type SubscribeResult = { ok: true } | { ok: false; error?: unknown };

/** The protocol feature that adds the account operations and topic (accounts.md 6.1). */
export const ACCOUNTS_FEATURE = "accounts";

export function offersAccounts(client: CoreClient): boolean {
  return client.welcome.features.includes(ACCOUNTS_FEATURE);
}

/** The feature of role control (control.md 3.3): only where the core offers it. */
export const CONTROL_FEATURE = "control";

export function offersControl(client: CoreClient): boolean {
  return client.welcome.features.includes(CONTROL_FEATURE);
}

/** How far an approval has come (control.md 5.2): a later state never goes back. */
const approvalStep = {
  pending: 0,
  approved: 1,
  denied: 1,
  used: 2,
  expired: 2,
} as const;

export function createCoreStore(
  scope: Pick<Args<"events.subscribe">, "topics" | "project_id">,
  /**
   * Add the `accounts` topic on a connection whose core negotiated it, and
   * the `control` and `roles` topics on one that negotiated `control`.
   * `usage` tracks changes to the ledger behind project account shares.
   */
  options: { accounts?: boolean; control?: boolean; usage?: boolean } = {},
) {
  const [core, setCore] = createSignal<Snapshot["core"]>();
  const [machineLoad, setMachineLoad] =
    createSignal<Snapshot["machine_load"]>();
  const [projects, setProjects] = createSignal<
    Readonly<NonNullable<Snapshot["projects"]>>
  >([]);
  const [worktrees, setWorktrees] = createSignal<
    Readonly<NonNullable<Snapshot["worktrees"]>>
  >([]);
  const [terminals, setTerminals] = createSignal<
    Readonly<NonNullable<Snapshot["terminals"]>>
  >([]);
  const [operations, setOperations] = createSignal<
    Readonly<NonNullable<Snapshot["operations"]>>
  >([]);
  const [accounts, setAccounts] = createSignal<
    Readonly<NonNullable<Snapshot["accounts"]>>
  >([]);
  let accountRows: readonly Common_Account[] = [];
  function replaceAccounts(rows: readonly Common_Account[]) {
    accountRows = rows;
    setAccounts(rows);
  }
  // Creations not done nor dismissed (projects.md 2.6): `project.list` brings
  // them, the `projects` topic keeps them; the snapshot has none.
  const [creations, setCreations] = createSignal<
    readonly Common_ProjectCreation[]
  >([]);
  // control.md 5.3, 3.4, 4.1: the topic has no snapshot, so the lists come
  // from reads after each subscription and the events keep them.
  const [approvals, setApprovals] = createSignal<
    readonly Common_ControlApproval[]
  >([]);
  // A refused read of that list is said where the approvals stand.
  const [approvalsRead, setApprovalsRead] = createSignal<
    "loading" | "ready" | "failed"
  >("loading");
  const [sessions, setSessions] = createSignal<
    readonly Common_ControlSession[]
  >([]);
  const [roles, setRoles] = createSignal<readonly Common_AdapterRole[]>([]);
  const [heldWork, setHeldWork] = createSignal<
    readonly Common_person_stopped_work[]
  >([]);
  const [rolesReady, setRolesReady] = createSignal(false);
  const [clientVersions, setClientVersions] = createSignal<
    ReadonlyMap<string, EventData<"account.client_version.updated">>
  >(new Map());
  // The latest install of each client (accounts.md 2.7), by client.
  const [installs, setInstalls] = createSignal<
    ReadonlyMap<string, EventData<"account.install.updated">["install"]>
  >(new Map());
  // Counts the times the cached installs were dropped, so a view reads them again (accounts.md 2.7).
  const [installsEpoch, setInstallsEpoch] = createSignal(0);
  // Per client, how many records of its install arrived (an event or a read's answer) in this
  // snapshot. A read that finds nothing may delete the cache only if the count did not move since it
  // was sent. Plain values: they are compared when an answer arrives, never rendered.
  let installTicks = new Map<string, number>();
  let installGeneration = 0;
  const tickInstall = (client: string) =>
    installTicks.set(client, (installTicks.get(client) ?? 0) + 1);
  const [projectCiUpdates, setProjectCiUpdates] = createSignal<
    ReadonlyMap<string, EventData<"project.ci.updated">["ci"]>
  >(new Map());
  // ADE-83: the size of each role tab's session file as the core last told.
  const [dialogueUpdates, setDialogueUpdates] = createSignal<
    ReadonlyMap<string, EventData<"terminal.dialogue_updated">>
  >(new Map());
  // ADE-547: the last automatic pass over a project's folders, as its event told.
  const [cleanupPasses, setCleanupPasses] = createSignal<
    ReadonlyMap<string, EventData<"worktree.cleanup.passed">["last_pass"]>
  >(new Map());
  // ADE-83: counts the times the subscription was taken up again after the first
  // (a lag, a reconnect, an expired journal): an event may have been lost with the
  // gap, and what the client reads from files is not in a snapshot.
  const [dialogueResync, setDialogueResync] = createSignal(0);
  // Counts the snapshots installed after the first: the state was taken afresh
  // (the journal no longer reached back), and what a client read from files is
  // read once more.
  const [dialogueSnapshots, setDialogueSnapshots] = createSignal(0);
  let synced = false;
  // Counts the times an account's copied files changed state (homes.md 1.8).
  const [projectionChanges, setProjectionChanges] = createSignal(0);
  // Reads can start in the event's turn, before Solid commits its signals.
  // Use one clock for the whole registry, the affected clients and the project.
  let accountRevision = 0;
  let accountReadRevision = 0;
  let accountSnapshotRevision = 0;
  const clientAccountRevisions = new Map<Common_AccountClient, number>();
  const [accountResolveChanges, setAccountResolveChanges] = createSignal(0);
  let projectAccountRevisions = new Map<string, number>();
  const [limitPolicyChanges, setLimitPolicyChanges] = createSignal<
    ReadonlyMap<string | null, number>
  >(new Map());
  const limitPolicyStamp = (projectId?: string) => {
    accountResolveChanges();
    const changes = limitPolicyChanges();
    return Math.max(
      accountSnapshotRevision,
      changes.get(null) ?? 0,
      changes.get(projectId ?? null) ?? 0,
    );
  };
  const [projectAccountChanges, setProjectAccountChanges] = createSignal<
    ReadonlyMap<string, number>
  >(projectAccountRevisions);
  // The move of each role that ended last. That end writes the person's choice of account, and one
  // that goes back changes nothing else in the role's tab.
  const [moveEnds, setMoveEnds] = createSignal<ReadonlyMap<string, string>>(
    new Map(),
  );
  const [lastExit, setLastExit] =
    createSignal<
      Extract<Wire["subscriptionEvent"], { name: "terminal.exited" }>["data"]
    >();
  const [status, setStatus] = createSignal<
    "offline" | "syncing" | "live" | "failed"
  >("offline");
  const topics = [...scope.topics];
  const projectId = scope.project_id;
  let cursor: Cursor | undefined;
  let current: Subscription | undefined;
  let heldChange = 0;
  const heldProjectChanges = new Map<string, number>();

  function accountsChanged(clients: readonly Common_AccountClient[]) {
    accountReadRevision = ++accountRevision;
    for (const client of clients)
      clientAccountRevisions.set(client, accountRevision);
    if (clients.length) setAccountResolveChanges(accountRevision);
  }

  function allAccountsChanged() {
    accountReadRevision = accountSnapshotRevision = ++accountRevision;
    clientAccountRevisions.clear();
    setAccountResolveChanges(accountRevision);
  }

  function load(snapshot: Snapshot) {
    allAccountsChanged();
    projectAccountRevisions = new Map();
    setCore(snapshot.core);
    setMachineLoad(snapshot.machine_load);
    setProjects(snapshot.projects ?? []);
    setWorktrees(snapshot.worktrees ?? []);
    setTerminals(snapshot.terminals ?? []);
    setOperations(snapshot.operations ?? []);
    replaceAccounts(snapshot.accounts ?? []);
    // A fresh picture: the core lists its creations again after it.
    setCreations([]);
    setApprovals([]);
    setSessions([]);
    setRolesReady(false);
    setRoles([]);
    heldProjectChanges.clear();
    setHeldWork([]);
    setProjectAccountChanges(projectAccountRevisions);
    setLimitPolicyChanges(new Map());
    setMoveEnds(new Map());
    // A snapshot starts the picture over: a new core instance, or a journal that no longer reaches
    // back. An install record seen before it may have missed its end, so views read it again.
    setInstalls(new Map());
    installTicks = new Map();
    installGeneration += 1;
    setInstallsEpoch((count) => count + 1);
    setLastExit(undefined);
  }

  function apply(event: Wire["subscriptionEvent"]) {
    switch (event.name) {
      case "core.updated":
        setCore(event.data);
        break;
      case "machine.load_updated":
        setMachineLoad(event.data);
        break;
      case "project.added":
      case "project.updated":
        setProjects((items) => upsert(items, event.data.project, id));
        break;
      case "project.removed": {
        const { project_id: projectId } = event.data;
        heldProjectChanges.set(projectId, ++heldChange);
        setProjects((items) => items.filter(({ id }) => id !== projectId));
        setHeldWork((items) =>
          items.filter((work) => work.project_id !== projectId),
        );
        break;
      }
      case "project.creation.added":
      case "project.creation.updated":
        setCreations((items) => upsert(items, event.data.creation, id));
        break;
      case "project.creation.removed":
        setCreations((items) =>
          items.filter(({ id }) => id !== event.data.creation_id),
        );
        break;
      case "project.ci.updated":
        setProjectCiUpdates((updates) =>
          new Map(updates).set(event.data.project_id, event.data.ci),
        );
        break;
      case "worktree.added":
      case "worktree.updated":
        setWorktrees((items) => upsert(items, event.data.worktree, id));
        break;
      case "worktree.removed":
        setWorktrees((items) =>
          items.filter(({ id }) => id !== event.data.worktree_id),
        );
        break;
      case "worktree.cleanup.passed":
        setCleanupPasses((passes) =>
          new Map(passes).set(event.data.project_id, event.data.last_pass),
        );
        break;
      case "terminal.added":
      case "terminal.updated":
        setTerminals((items) => upsert(items, event.data.terminal, id));
        break;
      case "terminal.removed":
        setTerminals((items) =>
          items.filter(({ id }) => id !== event.data.terminal_id),
        );
        break;
      case "terminal.exited":
        setLastExit(event.data);
        break;
      case "terminal.dialogue_updated":
        setDialogueUpdates((updates) =>
          new Map(updates).set(event.data.terminal_id, event.data),
        );
        break;
      case "operation.updated":
        setOperations((items) =>
          upsert(items, event.data.operation, (operation) => operation.op_id),
        );
        break;
      case "account.added":
      case "account.updated": {
        const next = event.data.account;
        const previous = accountRows.find((account) => account.id === next.id);
        const affected =
          !previous || resolveInputs(previous) !== resolveInputs(next)
            ? [next.client, previous?.client ?? next.client]
            : [];
        accountsChanged(affected);
        replaceAccounts(upsert(accountRows, next, id));
        break;
      }
      case "account.removed": {
        const removed = accountRows.find(
          (account) => account.id === event.data.account_id,
        );
        accountsChanged(removed ? [removed.client] : []);
        replaceAccounts(
          accountRows.filter(({ id }) => id !== event.data.account_id),
        );
        break;
      }
      case "account.client_version.updated": {
        const { client, program } = event.data;
        setClientVersions((versions) =>
          new Map(versions).set(`${client}:${program}`, event.data),
        );
        break;
      }
      case "account.install.updated":
        tickInstall(event.data.install.client);
        setInstalls((current) =>
          new Map(current).set(event.data.install.client, event.data.install),
        );
        break;
      case "account.projection.updated": {
        const { account_id, projection } = event.data;
        const affected = accountRows.find(
          (account) => account.id === account_id,
        );
        accountsChanged(affected ? [affected.client] : []);
        replaceAccounts(
          accountRows.map((item) =>
            item.id === account_id
              ? { ...item, projection_state: projection }
              : item,
          ),
        );
        setProjectionChanges((count) => count + 1);
        break;
      }
      case "account.limit_policy.updated": {
        const data = event.data;
        if (data)
          setLimitPolicyChanges((changes) =>
            new Map(changes).set(data.project_id, ++accountRevision),
          );
        break;
      }
      case "account.project.updated":
        projectAccountRevisions = new Map(projectAccountRevisions).set(
          event.data.settings.project_id,
          ++accountRevision,
        );
        setProjectAccountChanges(projectAccountRevisions);
        break;
      case "usage.changed":
        // The ledger changes project shares. A fresh account reading has its
        // own account event, which is what the start list follows.
        accountReadRevision = ++accountRevision;
        break;
      case "account.move.updated": {
        const { role_id, move_id, state } = event.data.move;
        if (role_id && (state === "done" || state === "failed"))
          setMoveEnds((ends) => new Map(ends).set(role_id, move_id));
        break;
      }
      case "control.approval.updated":
        setApprovals((items) => mergeApproval(items, event.data.approval));
        break;
      case "control.session.updated": {
        const { session, ended } = event.data;
        setSessions((items) =>
          ended
            ? items.filter(({ name }) => name !== session.name)
            : upsert(items, session, ({ name }) => name),
        );
        break;
      }
      case "role.added":
      case "role.updated": {
        const { role } = event.data;
        const wasEnded = roles().some(
          (known) => known.id === role.id && known.state === "ended",
        );
        rememberRole(role);
        if (
          wasEnded ||
          role.state === "ended" ||
          heldWork().some((work) => work.role_id === role.id)
        ) {
          heldProjectChanges.set(role.project_id, ++heldChange);
          void readHeldWork(role.project_id).catch(() => undefined);
        }
        break;
      }
      case "role.removed": {
        const { role_id: roleId, project_id: projectId } = event.data;
        heldProjectChanges.set(projectId, ++heldChange);
        setRoles((items) => items.filter(({ id }) => id !== roleId));
        setHeldWork((items) => items.filter((work) => work.role_id !== roleId));
        void readHeldWork(projectId).catch(() => undefined);
        break;
      }
    }
  }

  function rememberRole(role: Common_AdapterRole) {
    setRoles((items) =>
      role.removed_at === null
        ? upsert(items, role, id)
        : items.filter((item) => item.id !== role.id),
    );
  }

  /** The control and roles topics need their own lists after a snapshot. */
  function readControl(subscription: Subscription, sub: number) {
    const { client } = subscription;
    const change = heldChange;
    const currentRead = () =>
      current === subscription && subscription.sub === sub;
    void Promise.allSettled([
      readApprovals(client, currentRead, true),
      client.request(
        "control.session.list",
        {},
        ({ sessions }) => {
          if (currentRead()) setSessions(sessions);
        },
        { background: true },
      ),
      client.request(
        "role.list",
        {},
        ({ roles, held_work }) => {
          if (!currentRead()) return;
          setRoles(roles.filter((role) => role.removed_at === null));
          // Each change during this read has its own project refresh or removal.
          const changed = (work: Common_person_stopped_work) =>
            (heldProjectChanges.get(work.project_id) ?? 0) > change;
          setHeldWork((items) => [
            ...items.filter(changed),
            ...(held_work ?? []).filter((work) => !changed(work)),
          ]);
          setRolesReady(true);
        },
        { background: true },
      ),
    ]);
  }

  /** Reconcile one tab after its mailbox press loses a race. */
  async function rereadTerminal(
    client: CoreClient,
    terminalId: string,
    projectId: string | null,
  ) {
    const subscription = current;
    const sub = subscription?.sub;
    if (subscription?.client !== client || sub === undefined) return false;
    const before = terminals().find((tab) => tab.id === terminalId);
    const result = await client.request(
      "terminal.list",
      projectId === null ? {} : { project_id: projectId },
      undefined,
      { read: true },
    );
    if (current !== subscription || subscription.sub !== sub) return false;
    const fresh = result.terminals.find((tab) => tab.id === terminalId);
    setTerminals((items) => {
      // A terminal event or a fresh snapshot during the read already supplied this tab.
      if (items.find((tab) => tab.id === terminalId) !== before) return items;
      if (!fresh) return items.filter((tab) => tab.id !== terminalId);
      if (before && fresh.generation < before.generation) return items;
      return upsert(items, fresh, id);
    });
    return true;
  }

  async function readHeldWork(projectId: string) {
    const subscription = current;
    const sub = subscription?.sub;
    if (!subscription || sub === undefined) return;
    const change = heldProjectChanges.get(projectId);
    await subscription.client.request(
      "role.list",
      { project_id: projectId },
      ({ held_work }) => {
        if (
          current !== subscription ||
          subscription.sub !== sub ||
          heldProjectChanges.get(projectId) !== change
        )
          return;
        setHeldWork((items) => [
          ...items.filter((item) => item.project_id !== projectId),
          ...(held_work ?? []),
        ]);
      },
      { background: true },
    );
  }

  /** Every approval the core keeps; a refused read is said, not left out. */
  async function readApprovals(
    client: CoreClient,
    wanted: () => boolean,
    background: boolean,
  ) {
    setApprovalsRead("loading");
    try {
      await client.request(
        "control.approval.list",
        {},
        ({ approvals }) => {
          if (!wanted()) return;
          listedApprovals(approvals);
          setApprovalsRead("ready");
        },
        { background, read: true },
      );
    } catch {
      if (wanted()) setApprovalsRead("failed");
    }
  }

  /** What `control.approval.list` names, merged with what events brought. */
  function listedApprovals(listed: readonly Common_ControlApproval[]) {
    setApprovals((known) =>
      listed.reduce((items, item) => mergeApproval(items, item), known),
    );
  }

  /** The record of an approval that has come further wins (control.md 5.2). */
  function mergeApproval(
    items: readonly Common_ControlApproval[],
    approval: Common_ControlApproval,
  ): readonly Common_ControlApproval[] {
    const known = items.find((item) => item.id === approval.id);
    if (known && approvalStep[known.state] > approvalStep[approval.state])
      return items;
    return upsert(items, approval, id);
  }

  function unsubscribe(client: CoreClient, sub: number) {
    void client.request("events.unsubscribe", { sub }).catch(() => undefined);
  }

  function disconnect() {
    const subscription = current;
    current = undefined;
    if (subscription) {
      for (const cleanup of subscription.cleanup) cleanup();
      if (subscription.sub !== undefined)
        unsubscribe(subscription.client, subscription.sub);
    }
    setStatus("offline");
  }

  async function subscribe(
    subscription: Subscription,
    resume?: Cursor,
  ): Promise<SubscribeResult> {
    const { client } = subscription;
    setStatus("syncing");
    const withAccounts = Boolean(options.accounts) && offersAccounts(client);
    const withControl = Boolean(options.control) && offersControl(client);
    const filter = {
      topics: [
        ...topics,
        ...(withAccounts ? (["accounts"] as const) : []),
        ...(withControl ? (["control", "roles"] as const) : []),
        ...(options.usage && client.welcome.features.includes("usage")
          ? (["usage"] as const)
          : []),
      ],
      ...(projectId === undefined ? {} : { project_id: projectId }),
    };
    try {
      await client.request(
        "events.subscribe",
        {
          ...filter,
          ...(resume ? { cursor: resume } : { snapshot: true }),
        },
        (result) => {
          if (current !== subscription) {
            unsubscribe(client, result.sub);
            return;
          }
          const epoch = client.welcome.core.instance_id;
          if (
            result.cursor?.epoch !== epoch ||
            (resume && resume.epoch !== epoch)
          ) {
            unsubscribe(client, result.sub);
            throw new Error(
              "Subscription cursor epoch does not match the core",
            );
          }
          if (!resume && !result.snapshot)
            throw new Error("Core did not send a subscription snapshot");
          // The journal starts after the requested cursor. Its events advance it.
          cursor = resume ?? result.cursor;
          subscription.sub = result.sub;
          if (!resume && result.snapshot) load(result.snapshot);
          else if (resume) allAccountsChanged();
          setStatus("live");
          if (synced) {
            setDialogueResync((count) => count + 1);
            if (!resume) setDialogueSnapshots((count) => count + 1);
          }
          synced = true;
          if (withControl) readControl(subscription, result.sub);
        },
      );
    } catch (problem) {
      if (current !== subscription) return { ok: false, error: problem };
      if (
        resume &&
        problem instanceof CoreError &&
        problem.code === "cursor_expired"
      ) {
        cursor = undefined;
        setRolesReady(false);
        return subscribe(subscription);
      }
      setStatus("failed");
      return { ok: false, error: problem };
    }
    return current === subscription ? { ok: true } : { ok: false };
  }

  async function connect(
    client: CoreClient,
    options: { snapshot?: boolean } = {},
  ): Promise<SubscribeResult> {
    disconnect();
    const subscription: Subscription = { client, cleanup: [] };
    current = subscription;
    const epoch = client.welcome.core.instance_id;
    if (cursor?.epoch !== epoch) {
      setClientVersions(new Map());
      setProjectCiUpdates(new Map());
      setDialogueUpdates(new Map());
    }
    if (options.snapshot || cursor?.epoch !== epoch) cursor = undefined;
    subscription.cleanup.push(
      client.onEvent((event) => {
        if (!("sub" in event) || subscription.sub !== event.sub) return;
        if (event.name === "events.lagged") {
          subscription.sub = undefined;
          cursor = event.data.cursor;
          void subscribe(subscription, cursor);
        } else if ("ev" in event && cursor && event.ev > cursor.ev) {
          apply(event);
          cursor = { epoch, ev: event.ev };
        }
      }),
      client.onResponse((ev) => {
        if (subscription.sub !== undefined && cursor && ev > cursor.ev)
          cursor = { epoch, ev };
      }),
      client.onClose(() => {
        if (current === subscription) {
          subscription.sub = undefined;
          disconnect();
        }
      }),
    );
    return current === subscription
      ? subscribe(subscription, cursor)
      : { ok: false };
  }

  return {
    core,
    machineLoad,
    projects,
    worktrees,
    terminals,
    operations,
    accounts,
    creations,
    /**
     * The creations `project.list` names, merged with what events already
     * brought: the newer of two records of one creation stays.
     */
    listedCreations(listed: readonly Common_ProjectCreation[]) {
      setCreations((known) => {
        const merged = new Map(listed.map((item) => [item.id, item]));
        for (const item of known) {
          const other = merged.get(item.id);
          if (other && other.updated_at < item.updated_at)
            merged.set(item.id, item);
        }
        return [...merged.values()];
      });
    },
    approvals,
    approvalsRead,
    /** Reads the approvals again on the live subscription, after a refusal. */
    async rereadApprovals() {
      const subscription = current;
      if (subscription)
        await readApprovals(
          subscription.client,
          () => current === subscription,
          false,
        );
    },
    listedApprovals,
    sessions,
    roles,
    rolesReady,
    heldWork,
    readHeldWork,
    rereadTerminal,
    rememberRole,
    clientVersions,
    installs,
    installsEpoch,
    /** An answer of a read or of the install request: it replaces a record only if it is fresher. */
    rememberInstall(install: EventData<"account.install.updated">["install"]) {
      tickInstall(install.client);
      setInstalls((current) =>
        replacesInstall(install, current.get(install.client))
          ? new Map(current).set(install.client, install)
          : current,
      );
    },
    /** Names the state of this client's install records now; take it before a read is sent. */
    installStamp(client: string): string {
      return `${installGeneration}.${installTicks.get(client) ?? 0}`;
    },
    /**
     * A read sent at `stamp` found no install: the core has none (it restarted). The cache goes
     * only if nothing arrived for this client since the read was sent: an event or a later read
     * that did arrive is newer than that empty answer and stays.
     */
    forgetInstall(client: string, stamp: string) {
      if (stamp !== `${installGeneration}.${installTicks.get(client) ?? 0}`)
        return;
      setInstalls((current) => {
        if (!current.has(client)) return current;
        const next = new Map(current);
        next.delete(client);
        return next;
      });
    },
    projectCiUpdates,
    dialogueUpdates,
    cleanupPasses,
    dialogueResync,
    dialogueSnapshots,
    projectAccountChanges,
    limitPolicyStamp,
    projectAccountReadStamp(projectId: string): number {
      return Math.max(
        accountReadRevision,
        limitPolicyStamp(projectId),
        projectAccountRevisions.get(projectId) ?? 0,
      );
    },
    accountResolveStamp(
      client: Common_AccountClient,
      projectId?: string,
    ): number {
      accountResolveChanges();
      projectAccountChanges();
      return Math.max(
        accountSnapshotRevision,
        clientAccountRevisions.get(client) ?? 0,
        projectId ? (projectAccountRevisions.get(projectId) ?? 0) : 0,
        projectId ? limitPolicyStamp(projectId) : 0,
      );
    },
    moveEnds,
    projectionChanges,
    lastExit,
    status,
    connect,
    disconnect,
  };
}
