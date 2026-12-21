import { createEffect, createMemo, createSignal } from "solid-js";
import type { AccountActions } from "../data/projects-source";
import type { Args, Result } from "../ipc/wire";

type Scope = Args<"account.model_options">;
type Options = Result<"account.model_options">;
type CatalogueActions = Pick<
  AccountActions,
  "list" | "projectRevision" | "modelOptions" | "refreshModelOptions"
>;

const pollDelay = 2_000;

type Pending = {
  snapshot: ReturnType<CatalogueActions["list"]>;
  answer: Promise<Options>;
  forget: () => void;
};

// Share only live work, within one actions object and identical resolution
// arguments. A reconnect replaces the subscription snapshot.
const requests = new WeakMap<CatalogueActions, Map<string, Pending>>();

function request(
  actions: CatalogueActions,
  key: string,
  send: () => Promise<Options>,
): Pending {
  const known = requests.get(actions);
  const pool = known ?? new Map<string, Pending>();
  if (!known) requests.set(actions, pool);
  const snapshot = actions.list();
  const existing = pool.get(key);
  if (existing?.snapshot === snapshot) return existing;

  const forget = () => {
    if (pool.get(key) === entry) pool.delete(key);
  };
  const answer = send();
  const entry = { snapshot, answer, forget };
  pool.set(key, entry);
  void answer.then(forget, forget);
  return entry;
}

function resolutionKey(actions: CatalogueActions, scope: Scope): string {
  const { client, account_id, project_id, role_id } = scope;
  const candidates = actions
    .list()
    .filter((row) =>
      account_id ? row.id === account_id : row.client === client,
    )
    .map((row) => [
      row.id,
      row.client,
      row.kind,
      !account_id && row.is_default,
      row.home.canonical_path,
      row.home.state,
      row.sign_in.state,
      row.sign_in.method,
      row.sign_in.identity,
      row.projection,
      row.updated_at,
    ])
    .sort((a, b) => String(a[0]).localeCompare(String(b[0])));
  return JSON.stringify([
    client,
    account_id,
    project_id,
    role_id,
    project_id && actions.projectRevision(project_id),
    candidates,
  ]);
}

function verified(result: Options, accountId?: string): Options {
  const list = result.catalog;
  if (!list) return result;
  if (
    (accountId && list.account_id !== accountId) ||
    list.error === "auth_required" ||
    list.error === "access_denied"
  ) {
    return {
      default_model: null,
      models: [],
      efforts: [],
      catalog: {
        ...list,
        source: null,
        fetched_at: null,
        stale_at: null,
        published_on: null,
        refreshable: false,
        status: "unavailable",
      },
    };
  }
  return result;
}

export function createModelOptions(
  actions: () => CatalogueActions | null,
  scope: () => Scope | undefined,
) {
  const selection = createMemo(
    () => {
      const owner = actions();
      const args = scope();
      return owner && args
        ? { owner, args, key: resolutionKey(owner, args) }
        : undefined;
    },
    { equals: (a, b) => a?.owner === b?.owner && a?.key === b?.key },
  );
  const [view, setView] = createSignal<{
    selection: NonNullable<ReturnType<typeof selection>>;
    options?: Options;
    failed?: boolean;
    refreshing?: boolean;
    notice?: "tryLater" | "refreshed" | "refreshFailed";
  }>();
  const currentView = () => {
    const state = view();
    return state?.selection === selection() ? state : undefined;
  };
  let menuOpen = false;
  let picker:
    { open: () => void; close: () => void; refresh: () => void } | undefined;

  createEffect(selection, (value) => {
    setView(undefined);
    if (!value) return;
    const selected = value;
    const { owner, args, key } = selected;
    let mounted = true;
    let pending: Pending | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let activity = 0;
    let readQueued = false;
    let forceQueued = false;
    let autoRefresh = false;

    const current = () => mounted && selection() === selected;
    const visible = () => globalThis.document?.visibilityState !== "hidden";
    const stopTimer = () => clearTimeout(timer);
    // On the original wire a Codex read can probe a new executable. Enable
    // this route once the core guarantees that catalogue reads are passive.
    const canPoll = () => {
      const result = currentView()?.options;
      return args.client !== "codex" && (!result || !!result.catalog);
    };

    function schedule() {
      stopTimer();
      if (current() && menuOpen && visible() && canPoll()) {
        timer = setTimeout(() => void read(true), pollDelay);
      }
    }

    function next() {
      pending = undefined;
      if (!current()) return;
      if (forceQueued) {
        forceQueued = false;
        const list = currentView()?.options?.catalog;
        if (list?.refreshable && list.account_id) {
          void refresh("force");
          return;
        }
      }
      if (readQueued) {
        readQueued = false;
        void read(false);
      } else {
        schedule();
      }
    }

    async function refresh(mode: "if_stale" | "force") {
      const list = currentView()?.options?.catalog;
      const accountId = list?.account_id;
      if (!current() || !list?.refreshable || !accountId) return;
      if (pending) {
        if (mode === "force" && !currentView()?.refreshing) forceQueued = true;
        return;
      }
      stopTimer();
      setView((state) => ({
        ...state,
        selection: selected,
        refreshing: true,
        notice: undefined,
      }));
      try {
        pending = request(owner, JSON.stringify([key, accountId, mode]), () =>
          owner.refreshModelOptions({
            client: args.client,
            account_id: accountId,
            mode,
          }),
        );
        const result = verified(await pending.answer, accountId);
        if (!current()) return;
        const notice =
          result.refresh_throttled && mode === "force"
            ? "tryLater"
            : result.catalog?.status === "ready"
              ? "refreshed"
              : result.catalog?.status === "offline"
                ? undefined
                : "refreshFailed";
        setView({ selection: selected, options: result, notice });
      } catch {
        if (current())
          setView({
            selection: selected,
            failed: true,
            notice: "refreshFailed",
          });
      } finally {
        next();
      }
    }

    async function read(passive: boolean) {
      if (!current() || (passive && (!menuOpen || !visible()))) return;
      if (pending) {
        if (!passive) readQueued = true;
        return;
      }
      stopTimer();
      const started = activity;
      const accepted = () =>
        current() &&
        (!passive || (started === activity && menuOpen && visible()));
      try {
        pending = request(owner, key, () => owner.modelOptions(args));
        const result = verified(await pending.answer, args.account_id);
        if (!accepted()) return;
        setView((state) =>
          state?.selection === selected &&
          JSON.stringify(state.options) === JSON.stringify(result)
            ? state
            : { selection: selected, options: result },
        );
      } catch {
        if (accepted()) setView({ selection: selected, failed: true });
      } finally {
        const status = currentView()?.options?.catalog?.status;
        const refreshOnOpen =
          !passive &&
          accepted() &&
          autoRefresh &&
          !readQueued &&
          !forceQueued &&
          visible() &&
          (status === "stale" ||
            status === "offline" ||
            status === "unavailable") &&
          currentView()?.options?.catalog?.refreshable &&
          currentView()?.options?.catalog?.account_id;
        if (!passive && !readQueued) autoRefresh = false;
        if (refreshOnOpen) {
          pending = undefined;
          void refresh("if_stale");
        } else {
          next();
        }
      }
    }

    const close = () => {
      activity++;
      autoRefresh = false;
      readQueued = false;
      stopTimer();
    };
    const open = () => {
      if (!visible()) return;
      autoRefresh = true;
      void read(false);
    };
    const visibility = () => {
      close();
      if (menuOpen && visible() && canPoll() && !pending) void read(true);
    };
    picker = { open, close, refresh: () => void refresh("force") };
    globalThis.document?.addEventListener("visibilitychange", visibility);
    autoRefresh = menuOpen && visible();
    void read(false);

    return () => {
      mounted = false;
      picker = undefined;
      stopTimer();
      pending?.forget();
      globalThis.document?.removeEventListener("visibilitychange", visibility);
    };
  });

  return {
    options: () => currentView()?.options,
    unavailable: () => currentView()?.failed ?? false,
    refreshing: () => currentView()?.refreshing ?? false,
    refreshNotice: () => currentView()?.notice,
    // Pick rules use a one-shot open read with their existing dropdown.
    open: () => picker?.open(),
    setOpen: (open: boolean) => {
      menuOpen = open;
      if (open) picker?.open();
      else picker?.close();
    },
    refresh: () => picker?.refresh(),
  };
}
