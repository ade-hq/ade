import { createRoot, createSignal, flush } from "solid-js";
import { expect, test, vi } from "vitest";
import type { AccountActions } from "../data/projects-source";
import { deferred } from "../ipc/client";
import type { Common_Account } from "../ipc/wire.generated";
import type { Args, Result } from "../ipc/wire";
import { createModelOptions } from "./model-options";

const scope: Args<"account.model_options"> = {
  client: "claude_code",
  project_id: "project",
  role_id: "role",
};
const time = "2026-12-21T00:00:00Z";
type Options = Result<"account.model_options">;
type Refreshed = Result<"account.model_options_refresh">;

function account(id: string, isDefault: boolean): Common_Account {
  return {
    id,
    client: scope.client,
    label: id,
    kind: "api_key",
    overage: "none",
    is_default: isDefault,
    home: {
      path: "/fixture/" + id,
      canonical_path: "/fixture/" + id,
      location: "ade",
      origin: "created",
      state: "ok",
    },
    sign_in: {
      state: "configured",
      source: "credential_present",
      method: null,
      identity: null,
      plan: null,
      checked_at: null,
      expires_at: null,
    },
    projection: "none",
    limits: null,
    created_at: time,
    updated_at: time,
  };
}

function result(id: string, model: string): Refreshed {
  return {
    default_model: model,
    models: [
      { id: model, output_micros_per_mtok: null, efforts: ["new-level"] },
    ],
    efforts: ["high"],
    catalog: {
      account_id: id,
      account_kind: "api_key",
      source: "vendor_api",
      fetched_at: time,
      stale_at: time,
      published_on: null,
      refreshable: true,
      status: "ready",
      error: null,
    },
  };
}

// Control the order of IPC settlements without using a client or clock delays.
function fixture() {
  const [list, setList] = createSignal([
    account("a", true),
    account("b", false),
  ]);
  const [revision, setRevision] = createSignal(1);
  const reads: ReturnType<typeof deferred<Options>>[] = [];
  const refreshes: ReturnType<typeof deferred<Refreshed>>[] = [];
  const modelOptions = vi.fn<AccountActions["modelOptions"]>(() => {
    const read = deferred<Options>();
    reads.push(read);
    return read.promise;
  });
  const refreshModelOptions = vi.fn<AccountActions["refreshModelOptions"]>(
    () => {
      const refresh = deferred<Refreshed>();
      refreshes.push(refresh);
      return refresh.promise;
    },
  );
  const owner = {
    list,
    projectRevision: revision,
    modelOptions,
    refreshModelOptions,
  };
  const [actions, setActions] = createSignal<typeof owner | null>(owner);
  const mount = (args = scope, source: () => typeof owner | null = actions) =>
    createRoot((dispose) => ({
      picker: createModelOptions(source, () => ({ ...args })),
      dispose,
    }));
  return {
    mount,
    owner,
    setActions,
    setRevision,
    modelOptions,
    reads,
    refreshModelOptions,
    refreshes,
    changeDefault: (id: string) => {
      setList([account("a", id === "a"), account("b", id === "b")]);
      flush();
    },
  };
}

async function settle() {
  await Promise.resolve();
  flush();
}

test("an implicit default switch drops the former scope before a read settles", async () => {
  const fake = fixture();
  const { picker, dispose } = fake.mount();
  try {
    flush();
    fake.reads[0]!.resolve(result("a", "a-before"));
    await settle();
    expect(picker.options()?.default_model).toBe("a-before");

    picker.refresh();
    expect(fake.refreshModelOptions).toHaveBeenCalledWith({
      client: scope.client,
      account_id: "a",
      mode: "force",
    });

    fake.changeDefault("b");
    expect(picker.options()).toBeUndefined();
    expect(picker.refreshing()).toBe(false);
    expect(fake.modelOptions.mock.calls).toEqual([[scope], [scope]]);
    fake.reads[1]!.reject(Error("read refused"));
    await settle();
    expect(picker.unavailable()).toBe(true);
    expect(picker.options()).toBeUndefined();

    fake.changeDefault("a");
    fake.reads[2]!.resolve(result("a", "a-after"));
    await settle();
    fake.refreshes[0]!.resolve(result("a", "a-obsolete"));
    await settle();
    expect(picker.options()?.default_model).toBe("a-after");
    expect(picker.refreshNotice()).toBeUndefined();
  } finally {
    dispose();
  }
});

test("project revisions and disconnects detach existing reads", async () => {
  const fake = fixture();
  const { picker, dispose } = fake.mount();
  try {
    flush();
    fake.setRevision(2);
    flush();
    fake.reads[0]!.resolve(result("a", "a-obsolete"));
    await settle();
    expect(picker.options()).toBeUndefined();

    fake.setActions(null);
    flush();
    fake.setActions(fake.owner);
    flush();
    fake.reads[1]!.resolve(result("a", "a-disconnected"));
    await settle();
    expect(picker.options()).toBeUndefined();

    const denied = result("a", "a-unverified");
    denied.catalog.error = "access_denied";
    fake.reads[2]!.resolve(denied);
    await settle();
    expect(picker.options()).toMatchObject({
      default_model: null,
      models: [],
      efforts: [],
      catalog: { refreshable: false, status: "unavailable" },
    });
  } finally {
    dispose();
  }
});

test("coalesces reads and refreshes within one subscription and request scope", async () => {
  const fake = fixture();
  const a = fake.mount();
  const b = fake.mount();
  const otherProject = fake.mount({ ...scope, project_id: "another-project" });
  const otherOwner = { ...fake.owner };
  const otherSubscription = fake.mount(scope, () => otherOwner);
  try {
    flush();
    expect(fake.modelOptions).toHaveBeenCalledTimes(3);
    for (const read of fake.reads) read.resolve(result("a", "a-current"));
    await settle();
    a.picker.refresh();
    b.picker.refresh();
    expect(fake.refreshModelOptions).toHaveBeenCalledTimes(1);

    a.dispose();
    fake.refreshes[0]!.resolve(result("a", "a-refreshed"));
    await settle();
    expect(b.picker.options()?.default_model).toBe("a-refreshed");
    expect(otherProject.picker.options()?.default_model).toBe("a-current");
    expect(otherSubscription.picker.options()?.default_model).toBe("a-current");
  } finally {
    b.dispose();
    otherProject.dispose();
    otherSubscription.dispose();
  }
});

test("only an open, visible picker rereads passively and never refreshes from a tick", async () => {
  vi.useFakeTimers();
  const tab = Object.assign(new EventTarget(), { visibilityState: "visible" });
  vi.stubGlobal("document", tab);
  const fake = fixture();
  const { picker, dispose } = fake.mount();
  try {
    flush();
    fake.reads[0]!.resolve(result("a", "initial"));
    await settle();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fake.reads).toHaveLength(1);

    picker.setOpen(true);
    fake.reads[1]!.resolve(result("a", "initial"));
    await settle();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fake.reads).toHaveLength(3);
    const stale = result("a", "from-cache");
    stale.catalog.status = "stale";
    fake.reads[2]!.resolve(stale);
    await settle();
    expect(picker.options()?.default_model).toBe("from-cache");
    expect(fake.refreshModelOptions).not.toHaveBeenCalled();

    tab.visibilityState = "hidden";
    tab.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fake.reads).toHaveLength(3);
    tab.visibilityState = "visible";
    tab.dispatchEvent(new Event("visibilitychange"));
    expect(fake.reads).toHaveLength(4);

    picker.setOpen(false);
    fake.reads[3]!.resolve(result("a", "closed"));
    await settle();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fake.reads).toHaveLength(4);
    expect(picker.options()?.default_model).toBe("from-cache");
    picker.setOpen(true);
    expect(fake.reads).toHaveLength(5);
  } finally {
    dispose();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});
