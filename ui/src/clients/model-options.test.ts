import { createRoot, createSignal, flush } from "solid-js";
import { expect, test, vi } from "vitest";
import type { AccountActions } from "../data/projects-source";
import { CoreError, deferred } from "../ipc/client";
import type { Common_Account, Common_ErrorCode } from "../ipc/wire.generated";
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
    patchAccount: (id: string, patch: Partial<Common_Account>) => {
      setList((rows) =>
        rows.map((row) => (row.id === id ? { ...row, ...patch } : row)),
      );
      flush();
    },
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

test.each([
  "configured",
  "vendor_api",
  "vendor_cache",
  "vendor_client",
  "documented",
] as const)(
  "only the visible Model menu polls %s and never refreshes from a tick",
  async (source) => {
    vi.useFakeTimers();
    const tab = Object.assign(new EventTarget(), {
      visibilityState: "visible",
    });
    vi.stubGlobal("document", tab);
    const visibility = (state: "visible" | "hidden") => {
      tab.visibilityState = state;
      tab.dispatchEvent(new Event("visibilitychange"));
    };
    const fake = fixture();
    const { picker, dispose } = fake.mount();
    try {
      flush();
      const initial = result("a", "initial");
      initial.catalog.source = source;
      fake.reads[0]!.resolve(initial);
      await settle();
      await vi.advanceTimersByTimeAsync(10_000);
      expect(fake.reads).toHaveLength(1);

      picker.setOpen("effort", true);
      expect(fake.reads).toHaveLength(1);
      expect(vi.getTimerCount()).toBe(0);
      visibility("hidden");
      visibility("visible");
      await vi.advanceTimersByTimeAsync(10_000);
      expect(fake.reads).toHaveLength(1);
      expect(vi.getTimerCount()).toBe(0);
      picker.setOpen("effort", false);

      picker.setOpen("model", true);
      fake.reads[1]!.resolve(initial);
      await settle();
      await vi.advanceTimersByTimeAsync(10_000);
      expect(fake.reads).toHaveLength(3);
      const stale = result("a", "from-cache");
      stale.catalog.source = source;
      stale.catalog.status = "stale";
      fake.reads[2]!.resolve(stale);
      await settle();
      expect(picker.options()?.default_model).toBe("from-cache");
      expect(fake.refreshModelOptions).not.toHaveBeenCalled();

      visibility("hidden");
      await vi.advanceTimersByTimeAsync(10_000);
      expect(fake.reads).toHaveLength(3);
      visibility("visible");
      expect(fake.reads).toHaveLength(4);

      picker.setOpen("effort", true);
      picker.setOpen("model", false);
      const closed = result("a", "closed");
      closed.catalog.source = source;
      fake.reads[3]!.resolve(closed);
      await settle();
      expect(picker.options()?.default_model).toBe("from-cache");
      visibility("hidden");
      visibility("visible");
      await vi.advanceTimersByTimeAsync(10_000);
      expect(fake.reads).toHaveLength(4);
      expect(picker.options()?.default_model).toBe("from-cache");
      expect(vi.getTimerCount()).toBe(0);

      picker.setOpen("model", true);
      expect(fake.reads).toHaveLength(5);
      fake.reads[4]!.resolve(initial);
      await settle();
      expect(vi.getTimerCount()).toBe(1);
      picker.setOpen("model", false);
      expect(vi.getTimerCount()).toBe(0);
      await vi.advanceTimersByTimeAsync(10_000);
      expect(fake.reads).toHaveLength(5);
      expect(fake.refreshModelOptions).not.toHaveBeenCalled();
    } finally {
      dispose();
      vi.unstubAllGlobals();
      vi.useRealTimers();
    }
  },
);

test("limit readings and labels leave the open catalogue and pending refresh in place", async () => {
  const fake = fixture();
  const { picker, dispose } = fake.mount();
  try {
    flush();
    const known = result("a", "same-model");
    fake.reads[0]!.resolve(known);
    await settle();
    picker.setOpen("effort", true);
    picker.refresh();

    fake.patchAccount("a", {
      label: "Renamed",
      limits: {
        source: "claude_statusline",
        read_at: "2026-12-21T01:00:00Z",
        verdict: "room",
        windows: [],
      },
      updated_at: "2026-12-21T01:00:00Z",
    });
    expect(picker.options()).toBe(known);
    expect(picker.refreshing()).toBe(true);
    expect(fake.modelOptions).toHaveBeenCalledTimes(1);

    const refreshed = result("a", "refreshed");
    fake.refreshes[0]!.resolve(refreshed);
    await settle();
    expect(picker.options()).toBe(refreshed);
    expect(picker.refreshing()).toBe(false);

    fake.patchAccount("a", {
      home: { ...account("a", true).home, canonical_path: "/fixture/rebound" },
    });
    expect(picker.options()).toBeUndefined();
    expect(fake.modelOptions).toHaveBeenCalledTimes(2);
  } finally {
    dispose();
  }
});

test("a sibling can leave a shared read without preventing a third picker joining it", async () => {
  const fake = fixture();
  const a = fake.mount();
  const b = fake.mount();
  try {
    flush();
    expect(fake.modelOptions).toHaveBeenCalledTimes(1);
    a.dispose();
    const c = fake.mount();
    try {
      flush();
      expect(fake.modelOptions).toHaveBeenCalledTimes(1);
      fake.reads[0]!.resolve(result("a", "shared"));
      await settle();
      expect(b.picker.options()?.default_model).toBe("shared");
      expect(c.picker.options()?.default_model).toBe("shared");
    } finally {
      c.dispose();
    }
  } finally {
    b.dispose();
  }
});

test("returning to an explicit account cannot rejoin a pre-switch read still held by a sibling", async () => {
  const fake = fixture();
  const [id, setId] = createSignal("a");
  const changing = createRoot((dispose) => ({
    picker: createModelOptions(
      () => fake.owner,
      () => ({ ...scope, account_id: id() }),
    ),
    dispose,
  }));
  const sibling = fake.mount({ ...scope, account_id: "a" });
  try {
    flush();
    expect(fake.modelOptions).toHaveBeenCalledTimes(1);
    setId("b");
    flush();
    setId("a");
    flush();
    expect(fake.modelOptions).toHaveBeenCalledTimes(3);

    fake.reads[0]!.resolve(result("a", "before-switch"));
    fake.reads[1]!.resolve(result("b", "other-account"));
    await settle();
    expect(sibling.picker.options()?.default_model).toBe("before-switch");
    expect(changing.picker.options()).toBeUndefined();
    fake.reads[2]!.resolve(result("a", "after-switch"));
    await settle();
    expect(changing.picker.options()?.default_model).toBe("after-switch");
  } finally {
    changing.dispose();
    sibling.dispose();
  }
});

function refusal(code: Common_ErrorCode, retryable: boolean) {
  return new CoreError({
    code,
    message: code,
    retryable,
    admitted: false,
    details: {},
  });
}

test("a transient refresh refusal leaves a retryable snapshot but revocation drops it", async () => {
  const fake = fixture();
  const { picker, dispose } = fake.mount();
  try {
    flush();
    const known = result("a", "same-model");
    fake.reads[0]!.resolve(known);
    await settle();

    picker.refresh();
    fake.refreshes[0]!.reject(refusal("too_many_requests", true));
    await settle();
    expect(picker.options()).toBe(known);
    expect(picker.options()?.catalog?.refreshable).toBe(true);
    expect(picker.refreshNotice()).toBe("refreshFailed");

    picker.refresh();
    fake.refreshes[1]!.reject(refusal("capability_revoked", false));
    await settle();
    expect(picker.options()).toBeUndefined();
    expect(picker.unavailable()).toBe(true);
  } finally {
    dispose();
  }
});

test.each([
  ["claude_code", "documented"],
  ["claude_code", "vendor_client"],
  ["codex", "vendor_cache"],
] as const)(
  "a refused refresh of a %s list from %s leaves it standing, unless access is revoked",
  async (client, source) => {
    const fake = fixture();
    const { picker, dispose } = fake.mount({ ...scope, client });
    try {
      flush();
      const known = result("a", "same-model");
      known.catalog.account_kind = "subscription";
      known.catalog.source = source;
      known.catalog.status = "stale";
      fake.reads[0]!.resolve(known);
      await settle();

      const codes = ["timeout", "too_many_requests", "internal"] as const;
      for (const [at, code] of codes.entries()) {
        picker.refresh();
        fake.refreshes[at]!.reject(refusal(code, false));
        await settle();
        expect(picker.options(), code).toBe(known);
        expect(picker.unavailable(), code).toBe(false);
        expect(picker.refreshNotice(), code).toBe("refreshFailed");
      }

      picker.refresh();
      fake.refreshes[codes.length]!.reject(
        refusal("capability_revoked", false),
      );
      await settle();
      expect(picker.options()).toBeUndefined();
      expect(picker.unavailable()).toBe(true);
    } finally {
      dispose();
    }
  },
);

/** A kept list of Claude Code that is old, on a picker whose first read it was. */
async function keptList(fetched: string | null = time) {
  vi.useFakeTimers();
  const fake = fixture();
  const { picker, dispose } = fake.mount();
  flush();
  const known = result("a", "opus");
  known.catalog.account_kind = "subscription";
  known.catalog.source = fetched ? "vendor_client" : "documented";
  known.catalog.fetched_at = fetched;
  known.catalog.status = "stale";
  fake.reads[0]!.resolve(known);
  await settle();
  const copy = (patch: Partial<NonNullable<Refreshed["catalog"]>> = {}) => ({
    ...known,
    catalog: { ...known.catalog, ...patch },
  });
  const answer = async (reply: Refreshed) => {
    fake.refreshes.at(-1)!.resolve(reply);
    await settle();
  };
  const refuse = async () => {
    fake.refreshes.at(-1)!.reject(refusal("internal", false));
    await settle();
  };
  const end = () => {
    dispose();
    vi.useRealTimers();
  };
  return { fake, picker, copy, answer, refuse, end };
}

test("a pressed refresh that fails is said until the next press or a refresh that succeeds", async () => {
  const { picker, copy, answer, refuse, end } = await keptList();
  try {
    expect(picker.unrefreshed()).toBe(false);
    picker.refresh();
    await refuse();
    expect(picker.unrefreshed(), "refused").toBe(true);
    picker.refresh();
    flush();
    expect(picker.unrefreshed(), "pressed again").toBe(false);
    await answer(copy());
    expect(picker.unrefreshed(), "an old list came back").toBe(true);
    picker.refresh();
    await answer(copy({ status: "ready" }));
    expect(picker.unrefreshed()).toBe(false);
  } finally {
    end();
  }
});

test("a refresh on opening that fails says nothing, and leaves what a press said", async () => {
  const { fake, picker, copy, answer, refuse, end } = await keptList();
  const reopen = async () => {
    picker.setOpen("model", false);
    picker.setOpen("model", true);
    fake.reads.at(-1)!.resolve(copy());
    await settle();
  };
  try {
    await reopen();
    await refuse();
    expect(picker.unrefreshed()).toBe(false);
    expect(picker.refreshNotice()).toBe("refreshFailed");
    picker.refresh();
    await refuse();
    await reopen();
    await refuse();
    expect(picker.unrefreshed()).toBe(true);
    await reopen();
    await answer(copy({ status: "ready" }));
    expect(picker.unrefreshed()).toBe(false);
  } finally {
    end();
  }
});

test("a pressed refresh that fails after the menu closed is still said", async () => {
  const { fake, picker, copy, answer, refuse, end } = await keptList();
  try {
    picker.setOpen("model", true);
    fake.reads.at(-1)!.resolve(copy());
    await settle();
    await answer(copy());
    picker.refresh();
    picker.setOpen("model", false);
    await refuse();
    expect(picker.unrefreshed()).toBe(true);
  } finally {
    end();
  }
});

test("a list that says there is no network says no refusal beside it", async () => {
  const { picker, copy, answer, refuse, end } = await keptList();
  try {
    picker.refresh();
    await answer(copy({ status: "offline", error: "offline" }));
    picker.refresh();
    await refuse();
    expect(picker.unrefreshed()).toBe(false);
    expect(picker.refreshNotice()).toBeUndefined();
  } finally {
    end();
  }
});

test("a refusal gives way when a read of the same list says there is no network", async () => {
  const { fake, picker, copy, refuse, end } = await keptList();
  try {
    picker.refresh();
    await refuse();
    expect(picker.unrefreshed()).toBe(true);
    picker.open();
    fake.reads.at(-1)!.resolve(copy({ status: "offline", error: "offline" }));
    await settle();
    expect(picker.unrefreshed()).toBe(false);
    expect(picker.refreshNotice()).toBeUndefined();
  } finally {
    end();
  }
});

test("with nothing kept a failed press is said until a list comes", async () => {
  const { fake, picker, copy, answer, end } = await keptList(null);
  const read = async (reply: Options) => {
    picker.open();
    fake.reads.at(-1)!.resolve(reply);
    await settle();
  };
  try {
    picker.refresh();
    await answer(copy({ error: "source_failed" }));
    expect(picker.unrefreshed()).toBe(true);
    await read(copy({ status: "ready" }));
    expect(picker.unrefreshed(), "the same names").toBe(true);
    await read(
      copy({ source: "vendor_client", fetched_at: time, status: "ready" }),
    );
    expect(picker.unrefreshed()).toBe(false);
  } finally {
    end();
  }
});

test.each([
  ["a sign-out", { error: "auth_required", status: "unavailable" }],
  ["a policy", { set_by_organization: true, status: "unavailable" }],
] as const)(
  "%s in answer to a press has words of its own",
  async (_, patch) => {
    const { picker, copy, answer, end } = await keptList();
    try {
      picker.refresh();
      await answer(copy(patch));
      expect(picker.unrefreshed()).toBe(false);
    } finally {
      end();
    }
  },
);

test("opening Model during refresh cannot retry it and an unchanged poll keeps the throttle notice", async () => {
  vi.useFakeTimers();
  const fake = fixture();
  const { picker, dispose } = fake.mount();
  try {
    flush();
    const stale = result("a", "old-model");
    stale.catalog.status = "stale";
    fake.reads[0]!.resolve(stale);
    await settle();
    picker.refresh();
    picker.setOpen("model", true);
    fake.refreshes[0]!.resolve({ ...stale, refresh_throttled: true });
    await settle();
    expect(fake.modelOptions).toHaveBeenCalledTimes(1);
    expect(fake.refreshModelOptions).toHaveBeenCalledTimes(1);
    expect(picker.refreshNotice()).toBe("tryLater");

    await vi.advanceTimersByTimeAsync(2_000);
    expect(fake.modelOptions).toHaveBeenCalledTimes(2);
    fake.reads[1]!.resolve(stale);
    await settle();
    expect(picker.refreshNotice()).toBe("tryLater");
    expect(picker.options()?.refresh_throttled).toBe(true);
    expect(fake.refreshModelOptions).toHaveBeenCalledTimes(1);
    picker.setOpen("model", false);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fake.modelOptions).toHaveBeenCalledTimes(2);
  } finally {
    dispose();
    vi.useRealTimers();
  }
});

test("closing Model during refresh leaves Effort with the throttle notice and no poll", async () => {
  vi.useFakeTimers();
  const fake = fixture();
  const { picker, dispose } = fake.mount();
  try {
    flush();
    const stale = result("a", "old-model");
    stale.catalog.status = "stale";
    fake.reads[0]!.resolve(stale);
    await settle();
    picker.refresh();
    picker.setOpen("model", true);
    picker.setOpen("effort", true);
    picker.setOpen("model", false);
    fake.refreshes[0]!.resolve({ ...stale, refresh_throttled: true });
    await settle();
    expect(fake.modelOptions).toHaveBeenCalledTimes(1);
    expect(fake.refreshModelOptions).toHaveBeenCalledTimes(1);
    expect(picker.refreshNotice()).toBe("tryLater");

    await vi.advanceTimersByTimeAsync(2_000);
    expect(fake.modelOptions).toHaveBeenCalledTimes(1);
    expect(picker.refreshNotice()).toBe("tryLater");
    expect(picker.options()?.refresh_throttled).toBe(true);
    expect(fake.refreshModelOptions).toHaveBeenCalledTimes(1);
    picker.setOpen("effort", false);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fake.modelOptions).toHaveBeenCalledTimes(1);
  } finally {
    dispose();
    vi.useRealTimers();
  }
});

test.each(["ade_builtin", "codex", "old wire"] as const)(
  "opening Effort neither reads immediately nor polls on %s",
  async (route) => {
    vi.useFakeTimers();
    const fake = fixture();
    const args =
      route === "codex" ? { ...scope, client: "codex" as const } : scope;
    const { picker, dispose } = fake.mount(args);
    try {
      flush();
      const known = result("a", "model");
      if (route === "ade_builtin") known.catalog.source = route;
      const { default_model, models, efforts } = known;
      fake.reads[0]!.resolve(
        route === "old wire" ? { default_model, models, efforts } : known,
      );
      await settle();
      picker.setOpen("effort", true);
      await vi.advanceTimersByTimeAsync(10_000);
      expect(fake.modelOptions).toHaveBeenCalledTimes(1);
      expect(fake.refreshModelOptions).not.toHaveBeenCalled();
    } finally {
      dispose();
      vi.useRealTimers();
    }
  },
);

test.each(["auth_required", "wrong account"] as const)(
  "a catalogue response with %s publishes no models, default, or efforts",
  async (reason) => {
    const fake = fixture();
    const { picker, dispose } = fake.mount({ ...scope, account_id: "a" });
    try {
      flush();
      const denied = result(
        reason === "wrong account" ? "b" : "a",
        "unverified",
      );
      if (reason === "auth_required") denied.catalog.error = reason;
      fake.reads[0]!.resolve(denied);
      await settle();
      expect(picker.options()).toMatchObject({
        default_model: null,
        models: [],
        efforts: [],
        catalog: {
          source: null,
          fetched_at: null,
          stale_at: null,
          refreshable: false,
          status: "unavailable",
        },
      });
    } finally {
      dispose();
    }
  },
);

test("negotiated Codex polling stays passive, coalesces and stops when capability disappears", async () => {
  vi.useFakeTimers();
  const fake = fixture();
  fake.patchAccount("a", { client: "codex" });
  const args: Args<"account.model_options"> = { ...scope, client: "codex" };
  const passiveReads: ReturnType<typeof deferred<Options>>[] = [];
  const readPassive = vi.fn<AccountActions["modelOptions"]>(() => {
    const read = deferred<Options>();
    passiveReads.push(read);
    return read.promise;
  });
  const resolve = (
    read: (typeof passiveReads)[number] | undefined,
    options: Options,
  ) => {
    if (!read) throw new Error("Expected a pending catalogue read");
    read.resolve(options);
  };
  let negotiated = true;
  const owner = {
    ...fake.owner,
    passiveModelOptions: () => (negotiated ? readPassive : null),
  };
  const a = fake.mount(args, () => owner);
  const b = fake.mount(args, () => owner);
  try {
    flush();
    const initial = result("a", "codex-fixture-before");
    initial.catalog.source = "vendor_cache";
    resolve(fake.reads[0], initial);
    await settle();

    a.picker.setOpen("effort", true);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fake.modelOptions).toHaveBeenCalledTimes(1);
    expect(readPassive).not.toHaveBeenCalled();
    a.picker.setOpen("effort", false);

    a.picker.setOpen("model", true);
    resolve(fake.reads[1], initial);
    await settle();
    await vi.advanceTimersByTimeAsync(2_000);
    expect(readPassive.mock.calls).toEqual([[args]]);
    expect(fake.modelOptions).toHaveBeenCalledTimes(2);

    b.picker.setOpen("model", true);
    expect(fake.modelOptions).toHaveBeenCalledTimes(3);
    const replacement = result("a", "codex-fixture-after");
    replacement.models = [
      {
        id: "codex-fixture-after",
        output_micros_per_mtok: null,
        efforts: ["after-upgrade"],
      },
    ];
    replacement.catalog.source = "vendor_cache";
    replacement.catalog.status = "stale";
    resolve(fake.reads[2], initial);
    resolve(passiveReads[0], replacement);
    await settle();
    expect(a.picker.options()?.models).toEqual(replacement.models);
    expect(b.picker.options()?.default_model).toBe(initial.default_model);
    expect(fake.refreshModelOptions).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(2_000);
    expect(readPassive).toHaveBeenCalledTimes(2);
    b.picker.setOpen("model", false);
    negotiated = false;
    resolve(passiveReads[1], initial);
    await settle();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(a.picker.options()?.default_model).toBe(replacement.default_model);
    expect(b.picker.options()?.default_model).toBe(initial.default_model);
    expect(readPassive).toHaveBeenCalledTimes(2);
    expect(fake.modelOptions).toHaveBeenCalledTimes(3);
    expect(fake.refreshModelOptions).not.toHaveBeenCalled();
  } finally {
    a.dispose();
    b.dispose();
    vi.useRealTimers();
  }
});

test("a reply that differs only in the Codex hook question is drawn", async () => {
  const fake = fixture();
  fake.patchAccount("a", { client: "codex" });
  const { picker, dispose } = fake.mount({
    client: "codex",
    account_id: "a",
  });
  try {
    flush();
    const known = result("a", "same-model");
    const asking: Options = { ...known, codex_hooks_question: true };
    fake.reads[0]!.resolve(known);
    await settle();
    expect(picker.options()).toBe(known);

    picker.open();
    fake.reads[1]!.resolve(asking);
    await settle();
    expect(picker.options()).toBe(asking);

    // The person has answered it in the meantime.
    picker.open();
    fake.reads[2]!.resolve(known);
    await settle();
    expect(picker.options()).toBe(known);
  } finally {
    dispose();
  }
});

test.each([
  ["kept when its own list is refused for sign-in", "a", true],
  ["dropped with the list of another account", "b", undefined],
] as const)("the Codex hook question is %s", async (_, id, question) => {
  const fake = fixture();
  fake.patchAccount("a", { client: "codex" });
  const { picker, dispose } = fake.mount({
    client: "codex",
    account_id: "a",
  });
  try {
    flush();
    const reply = result(id, "unverified");
    if (id === "a") reply.catalog.error = "auth_required";
    fake.reads[0]!.resolve({ ...reply, codex_hooks_question: true });
    await settle();
    expect(picker.options()?.models).toEqual([]);
    expect(picker.options()?.codex_hooks_question).toBe(question);
  } finally {
    dispose();
  }
});

async function projectDefault(known = result("a", "project-default")) {
  const fake = fixture();
  const { picker, dispose } = fake.mount();
  flush();
  known.default_model_source = "project_settings";
  fake.reads[0]!.resolve(known);
  await settle();
  return { fake, picker, dispose, known };
}

test("a project model refresh publishes the whole scoped reply, after both calls", async () => {
  const { fake, picker, dispose, known } = await projectDefault();
  try {
    const refreshed = result("a", "account-default");
    refreshed.catalog.fetched_at = "2026-12-22T00:00:00Z";
    refreshed.default_model_source = "account_settings";
    const scoped = result("a", "new-project-default");
    scoped.default_model_source = "project_settings";
    scoped.catalog.fetched_at = refreshed.catalog.fetched_at;

    picker.refresh();
    fake.refreshes[0]!.resolve(refreshed);
    await settle();
    expect(fake.modelOptions.mock.calls).toEqual([[scope], [scope]]);
    expect(picker.options()).toBe(known);
    expect(picker.refreshing()).toBe(true);
    expect(picker.refreshNotice()).toBeUndefined();

    picker.refresh();
    fake.reads[1]!.resolve(scoped);
    await settle();
    expect(fake.refreshModelOptions).toHaveBeenCalledTimes(1);
    expect(picker.options()).toBe(scoped);
    expect(picker.refreshing()).toBe(false);
    expect(picker.refreshNotice()).toBe("refreshed");
  } finally {
    dispose();
  }
});

test.each([
  ["replaced home", "profile_changed"],
  ["missing home", "profile_missing"],
] as const)(
  "a project model refresh ends on %s with the account reply",
  async (_, error) => {
    const { fake, picker, dispose } = await projectDefault();
    try {
      const refreshed = result("a", "account-default");
      refreshed.default_model = null;
      refreshed.models = [];
      refreshed.catalog.error = error;
      refreshed.catalog.status = "unavailable";
      refreshed.catalog.refreshable = false;
      picker.refresh();
      fake.refreshes[0]!.resolve(refreshed);
      await settle();
      expect(picker.options()).toBe(refreshed);
      expect(picker.refreshing()).toBe(false);
      expect(fake.modelOptions).toHaveBeenCalledTimes(1);
    } finally {
      dispose();
    }
  },
);

test("a throttled project refresh keeps the project default until the next refresh succeeds", async () => {
  const { fake, picker, dispose, known } = await projectDefault();
  try {
    const account = result("a", "account-default");
    account.default_model_source = "account_settings";
    account.catalog.fetched_at = "2026-12-22T00:00:00Z";
    const throttled = { ...known, refresh_throttled: true };
    const scoped = { ...known, catalog: account.catalog };
    picker.refresh();
    fake.refreshes[0]!.resolve({ ...account, refresh_throttled: true });
    await settle();
    expect(picker.options()).toEqual(throttled);
    expect(picker.refreshNotice()).toBe("tryLater");
    expect(picker.refreshing()).toBe(false);
    expect(fake.modelOptions.mock.calls).toEqual([[scope]]);

    picker.refresh();
    fake.refreshes[1]!.resolve(account);
    await settle();
    expect(picker.options()).toEqual(throttled);
    expect(fake.modelOptions.mock.calls).toEqual([[scope], [scope]]);
    fake.reads[1]!.resolve(scoped);
    await settle();
    expect(picker.options()).toBe(scoped);
    expect(picker.refreshNotice()).toBe("refreshed");
  } finally {
    dispose();
  }
});

test.each(["offline", "source_failed"] as const)(
  "an uncached project refresh that returns %s keeps the project default through recovery",
  async (error) => {
    const uncached = result("a", "project-default");
    uncached.models = [];
    uncached.catalog = {
      ...uncached.catalog,
      source: null,
      fetched_at: null,
      stale_at: null,
      status: "unavailable",
    };
    const { fake, picker, dispose, known } = await projectDefault(uncached);
    try {
      const account = result("a", "account-default");
      account.default_model_source = "account_settings";
      const unavailable = { ...known, catalog: { ...known.catalog, error } };
      picker.refresh();
      fake.refreshes[0]!.resolve({
        ...unavailable,
        default_model: account.default_model,
        default_model_source: account.default_model_source,
      });
      await settle();
      expect(picker.options()).toBe(known);
      expect(fake.modelOptions.mock.calls).toEqual([[scope], [scope]]);
      fake.reads[1]!.resolve(unavailable);
      await settle();
      expect(picker.options()).toBe(unavailable);
      expect(picker.refreshNotice()).toBe("refreshFailed");

      const scoped = { ...known, catalog: account.catalog };
      picker.refresh();
      fake.refreshes[1]!.resolve(account);
      await settle();
      expect(picker.options()).toBe(unavailable);
      expect(fake.modelOptions.mock.calls).toEqual([[scope], [scope], [scope]]);
      fake.reads[2]!.resolve(scoped);
      await settle();
      expect(picker.options()).toBe(scoped);
      expect(picker.refreshNotice()).toBe("refreshed");
    } finally {
      dispose();
    }
  },
);

test("a failed project model reread keeps the old list and time and reports the failed refresh", async () => {
  const { fake, picker, dispose, known } = await projectDefault();
  try {
    const refreshed = result("a", "account-default");
    refreshed.catalog.fetched_at = "2026-12-22T00:00:00Z";
    refreshed.default_model_source = "account_settings";
    picker.refresh();
    fake.refreshes[0]!.resolve(refreshed);
    await settle();
    fake.reads[1]!.reject(refusal("timeout", true));
    await settle();
    expect(picker.options()).toBe(known);
    expect(picker.refreshing()).toBe(false);
    expect(picker.unrefreshed()).toBe(true);
    expect(picker.refreshNotice()).toBe("refreshFailed");
  } finally {
    dispose();
  }
});
