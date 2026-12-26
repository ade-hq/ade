import { createEffect, createMemo, createSignal, untrack } from "solid-js";
import type { AccountActions } from "../data/projects-source";
import { notConnected } from "../data/start-reason";
import { CoreError } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type { Hold } from "../shell/press";

type Scope = Args<"account.model_options">;
type Options = Result<"account.model_options">;
type CatalogueActions = Pick<
  AccountActions,
  | "list"
  | "projectRevision"
  | "modelOptions"
  | "passiveModelOptions"
  | "refreshModelOptions"
>;

const pollDelay = 2_000;

type Menu = "model" | "effort";
type Pending = {
  scope: string;
  snapshot: ReturnType<CatalogueActions["list"]>;
  answer: Promise<Options>;
  waiters: number;
};
type Lease = { answer: Promise<Options>; release: () => void };
type PickerView = {
  options?: Options;
  failed?: boolean;
  refreshing?: boolean;
  notice?: "tryLater" | "refreshed" | "refreshFailed";
  /** A press on «Обновить» brought nothing, which the form says in words. */
  unrefreshed?: boolean;
};

// Share only live work for identical requests on the same actions object
// and account subscription snapshot.
const requests = new WeakMap<CatalogueActions, Map<string, Pending>>();

function request(
  actions: CatalogueActions,
  scope: string,
  key: string,
  retired: WeakSet<Pending>,
  send: () => Promise<Options>,
): Lease {
  const known = requests.get(actions);
  const pool = known ?? new Map<string, Pending>();
  if (!known) requests.set(actions, pool);
  const snapshot = untrack(() => actions.list());
  const existing = pool.get(key);
  const share =
    existing && existing.snapshot === snapshot && !retired.has(existing);
  const entry = share
    ? existing
    : { scope, snapshot, answer: send(), waiters: 0 };

  const forget = () => {
    if (pool.get(key) === entry) pool.delete(key);
  };
  if (!share) {
    pool.set(key, entry);
    void entry.answer.then(forget, forget);
  }
  entry.waiters++;
  return {
    answer: entry.answer,
    release: () => {
      entry.waiters--;
      if (entry.waiters === 0) forget();
    },
  };
}

function catalogueSnapshot(options: Options): string {
  const {
    catalog,
    default_model,
    default_model_source,
    models,
    efforts,
    codex_hooks_question,
  } = options;
  return JSON.stringify([
    catalog,
    default_model,
    default_model_source,
    models,
    efforts,
    codex_hooks_question,
  ]);
}

// A sign-out and a policy of an organisation have words of their own.
function saidOtherwise(options: Options): boolean {
  const list = options.catalog;
  return (
    !!list?.set_by_organization ||
    list?.error === "auth_required" ||
    list?.error === "access_denied"
  );
}

// The footer says then that there is no network, in the place of a refusal and
// never beside it.
function saysNoNetwork(options: Options | undefined): boolean {
  const list = options?.catalog;
  return list?.status === "offline" && list.source !== "ade_builtin";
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
      row.home.path,
      row.home.canonical_path,
      row.home.state,
      row.home.changed,
      row.sign_in.state,
      row.sign_in.source,
      row.sign_in.method,
      row.sign_in.identity,
      row.sign_in.expires_at,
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
  const otherAccount = Boolean(accountId && list.account_id !== accountId);
  if (
    otherAccount ||
    list.error === "auth_required" ||
    list.error === "access_denied"
  ) {
    return {
      default_model: null,
      models: [],
      efforts: [],
      // The core answers this apart from the list, which can miss a sign-in.
      ...(!otherAccount && result.codex_hooks_question
        ? { codex_hooks_question: true as const }
        : {}),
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
  const [view, setView] = createSignal<
    PickerView & { selection: NonNullable<ReturnType<typeof selection>> }
  >();
  const currentView = () => {
    const state = view();
    return state?.selection === selection() ? state : undefined;
  };
  let modelOpen = false;
  const retired = new WeakSet<Pending>();
  let picker:
    | {
        open: () => void;
        close: () => void;
        refresh: () => void;
        connected: () => void;
      }
    | undefined;

  createEffect(selection, (value) => {
    setView(undefined);
    if (!value) return;
    const selected = value;
    const { owner, args, key } = selected;
    let mounted = true;
    let pending: Lease | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let activity = 0;
    let readQueued: "full" | "default" | undefined;
    let forceQueued = false;
    let autoRefresh = false;
    // Without a core there is no answer; the next connection asks again.
    let lost = false;
    let state: PickerView = {};

    // A failed press, by the time of the list that stayed. It is said until
    // the next press, a refresh that succeeds or a list read after it.
    let failedPress: { listAt: string | null | undefined } | undefined;

    // Request decisions must see transitions before Solid commits the view.
    const publish = (next: PickerView) => {
      const listAt = next.options?.catalog?.fetched_at;
      if (next.options && listAt !== failedPress?.listAt)
        failedPress = undefined;
      state = next;
      setView({ ...state, unrefreshed: !!failedPress, selection: selected });
    };
    const current = () => mounted && untrack(selection) === selected;
    const visible = () => globalThis.document?.visibilityState !== "hidden";
    const stopTimer = () => clearTimeout(timer);
    const foreground = (scope: Scope) => owner.modelOptions(scope);
    const codex = args.client === "codex";
    const pollKey = codex ? JSON.stringify([key, "passive"]) : key;
    const pollReader = () => {
      const list = state.options?.catalog;
      if (!list) return null;
      const { source, refreshable, error } = list;
      const mutable =
        source === "vendor_cache" ||
        source === "vendor_api" ||
        source === "configured" ||
        // A list can come a few seconds after the first answer.
        source === "vendor_client" ||
        source === "documented";
      const recoverable =
        source === null &&
        (refreshable ||
          error === "invalid_catalog" ||
          error === "source_failed");
      if (!mutable && !recoverable) return null;
      // Only the negotiated read may poll Codex. Its foreground read can
      // qualify an executable by starting a client process.
      return codex
        ? (untrack(() => owner.passiveModelOptions?.()) ?? null)
        : foreground;
    };

    function schedule() {
      stopTimer();
      if (!pending && current() && modelOpen && visible() && pollReader()) {
        timer = setTimeout(() => void read(true), pollDelay);
      }
    }

    function release() {
      pending?.release();
      pending = undefined;
    }

    function next() {
      release();
      if (!current()) return;
      if (forceQueued) {
        forceQueued = false;
        const list = state.options?.catalog;
        if (list?.refreshable && list.account_id) {
          void refresh("force");
          return;
        }
      }
      if (readQueued) {
        const onlyDefault = readQueued === "default";
        readQueued = undefined;
        void read(false, onlyDefault);
      } else {
        schedule();
      }
    }

    async function refresh(mode: "if_stale" | "force") {
      const list = state.options?.catalog;
      const accountId = list?.account_id;
      if (!current() || !list?.refreshable || !accountId) return;
      if (pending) {
        if (mode === "force" && !state.refreshing) forceQueued = true;
        return;
      }
      stopTimer();
      autoRefresh = false;
      readQueued = undefined;
      const previous = state.options;
      if (mode === "force") failedPress = undefined;
      publish({ options: previous, refreshing: true });
      try {
        pending = request(
          owner,
          key,
          JSON.stringify([key, accountId, mode]),
          retired,
          () =>
            owner.refreshModelOptions({
              client: args.client,
              account_id: accountId,
              mode,
            }),
        );
        const result = verified(await pending.answer, accountId);
        if (!current()) return;
        const scoped = Boolean(args.project_id || args.role_id);
        // Refresh reads an account's list. Only the scoped read can name the
        // default for this start, so keep that answer while the read follows.
        const options =
          scoped &&
          (!result.catalog || result.catalog.account_id === accountId) &&
          !saidOtherwise(result)
            ? {
                ...result,
                default_model: previous?.default_model ?? null,
                default_model_source: previous?.default_model_source,
              }
            : result;
        if (scoped && !saidOtherwise(result)) readQueued ??= "default";
        const notice =
          result.refresh_throttled && mode === "force"
            ? "tryLater"
            : result.catalog?.status === "ready"
              ? "refreshed"
              : result.catalog?.status === "offline"
                ? undefined
                : "refreshFailed";
        if (notice === "refreshed") failedPress = undefined;
        else if (
          mode === "force" &&
          notice === "refreshFailed" &&
          !saidOtherwise(result)
        )
          failedPress = { listAt: result.catalog?.fetched_at };
        publish({ options, notice });
      } catch (error) {
        if (!current()) return;
        // A program that fails to answer changes nothing seen, so a refused
        // refresh keeps the list. Revoked access does not.
        const revoked =
          error instanceof CoreError && error.code === "capability_revoked";
        const options = revoked ? undefined : previous;
        if (mode === "force" && !revoked)
          failedPress = { listAt: previous?.catalog?.fetched_at };
        publish({
          options,
          failed: !options,
          notice: "refreshFailed",
        });
      } finally {
        next();
      }
    }

    async function read(passive: boolean, onlyDefault = false) {
      if (!current() || (passive && (!modelOpen || !visible()))) return;
      const reader = passive ? pollReader() : foreground;
      if (!reader) return;
      if (pending) {
        if (!passive)
          readQueued = onlyDefault ? (readQueued ?? "default") : "full";
        return;
      }
      stopTimer();
      const started = activity;
      const accepted = () =>
        current() &&
        (!passive ||
          (started === activity && modelOpen && visible() && pollReader()));
      try {
        pending = request(owner, key, passive ? pollKey : key, retired, () =>
          reader(args),
        );
        const result = verified(await pending.answer, args.account_id);
        if (!accepted()) return;
        const previous = state.options;
        const keepList =
          onlyDefault &&
          previous?.catalog?.account_id &&
          previous.catalog.account_id === result.catalog?.account_id &&
          !saidOtherwise(result);
        const options = keepList
          ? {
              ...previous,
              default_model: result.default_model,
              default_model_source: result.default_model_source,
            }
          : result;
        if (
          !previous ||
          catalogueSnapshot(previous) !== catalogueSnapshot(options)
        )
          publish({ options, notice: keepList ? state.notice : undefined });
      } catch (error) {
        if (notConnected(error)) lost = true;
        else if (
          accepted() &&
          (!onlyDefault ||
            (error instanceof CoreError && error.code === "capability_revoked"))
        )
          publish({ failed: true });
      } finally {
        const list = state.options?.catalog;
        const status = list?.status;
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
          list?.refreshable &&
          list.account_id;
        if (!passive && !readQueued) autoRefresh = false;
        if (refreshOnOpen) {
          release();
          void refresh("if_stale");
        } else {
          next();
        }
      }
    }

    const close = () => {
      activity++;
      autoRefresh = false;
      readQueued = undefined;
      stopTimer();
    };
    const open = () => {
      if (!visible() || state.refreshing) return;
      autoRefresh = true;
      void read(false);
    };
    const visibility = () => {
      close();
      if (modelOpen && visible() && !pending) void read(true);
    };
    picker = {
      open,
      close,
      refresh: () => void refresh("force"),
      connected: () => {
        if (!lost) return;
        lost = false;
        void read(false);
      },
    };
    globalThis.document?.addEventListener("visibilitychange", visibility);
    autoRefresh = modelOpen && visible();
    void read(false);

    return () => {
      mounted = false;
      picker = undefined;
      stopTimer();
      // Siblings may still use these replies. This picker must not rejoin
      // them if it returns to the same scope after a switch.
      for (const entry of requests.get(owner)?.values() ?? []) {
        if (entry.scope === key) retired.add(entry);
      }
      release();
      globalThis.document?.removeEventListener("visibilitychange", visibility);
    };
  });

  const connection = () => {
    actions();
    return {};
  };
  createEffect(connection, () => picker?.connected());

  return {
    client: () => scope()?.client,
    accountLabel: (id: string) =>
      actions()
        ?.list()
        .find((account) => account.id === id)?.label,
    options: () => currentView()?.options,
    unavailable: () => currentView()?.failed ?? false,
    refreshing: () => currentView()?.refreshing ?? false,
    refreshNotice: () => {
      const view = currentView();
      return view?.notice === "refreshFailed" && saysNoNetwork(view.options)
        ? undefined
        : view?.notice;
    },
    unrefreshed: () => {
      const view = currentView();
      return !!view?.unrefreshed && !saysNoNetwork(view.options);
    },
    // Pick rules use a one-shot open read with their existing dropdown.
    open: () => picker?.open(),
    setOpen: (menu: Menu, open: boolean) => {
      if (menu !== "model") return;
      modelOpen = open;
      if (open) picker?.open();
      else picker?.close();
    },
    refresh: () => picker?.refresh(),
  };
}

/** The options as a form draws them: an answer waits for the end of a press. */
export function heldModelOptions(
  live: ReturnType<typeof createModelOptions>,
  hold: Hold,
) {
  return {
    ...live,
    options: hold(live.options),
    unavailable: hold(live.unavailable),
    // A line that appears must not move what is under a press.
    refreshNotice: hold(live.refreshNotice),
    unrefreshed: hold(live.unrefreshed),
    hold,
  };
}
