// A single lease per connection, even when several views draw the same quota.
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  untrack,
  type Accessor,
} from "solid-js";
import type { CoreClient } from "../ipc/client";

const heartbeat = 20_000;

export function createVisibleLimits(client: Accessor<CoreClient | undefined>) {
  const [views, setViews] = createSignal(
    new Set<Accessor<readonly string[]>>(),
  );
  const wanted = createMemo(() =>
    [...new Set([...views()].flatMap((view) => view()))].sort(),
  );
  const [visible, setVisible] = createSignal(false);
  const [beat, setBeat] = createSignal(0);
  let epoch = 0;
  let resident = true;
  const check = async (renew = false) => {
    const own = ++epoch;
    const shown = () =>
      resident &&
      document.visibilityState === "visible" &&
      untrack(wanted).length > 0;
    const nativeVisible =
      shown() &&
      (!isTauri() ||
        (await invoke<boolean>("window_limits_visible").catch(() => false)));
    if (own !== epoch) return;
    setVisible(shown() && nativeVisible);
    if (renew) setBeat((value) => value + 1);
  };
  const changed = () => void check();
  const hide = () => {
    resident = false;
    changed();
  };
  const show = () => {
    resident = true;
    changed();
  };
  document.addEventListener("visibilitychange", changed);
  window.addEventListener("pagehide", hide);
  window.addEventListener("pageshow", show);
  window.addEventListener("focus", changed);
  window.addEventListener("blur", changed);
  const timer = setInterval(() => void check(true), heartbeat);
  createEffect(() => wanted().length > 0, changed);

  let lastClient: CoreClient | undefined;
  let lastIds = "";
  let lastBeat = -1;
  const send = (target: CoreClient, account_ids: string[]) => {
    void target
      .request("usage.limits.watch", { account_ids }, undefined, {
        background: true,
      })
      .catch(() => undefined);
  };

  createEffect(
    () => ({
      target: client(),
      ids: visible() ? wanted() : [],
      sequence: beat(),
    }),
    ({ target, ids, sequence }) => {
      const key = ids.join(",");
      if (lastClient && target !== lastClient && lastIds) {
        send(lastClient, []);
        lastIds = "";
      }
      if (
        target &&
        (key !== lastIds || (ids.length > 0 && sequence !== lastBeat))
      ) {
        send(target, ids);
      }
      lastIds = target ? key : "";
      lastClient = target;
      lastBeat = sequence;
    },
  );

  onCleanup(() => {
    epoch++;
    clearInterval(timer);
    document.removeEventListener("visibilitychange", changed);
    window.removeEventListener("pagehide", hide);
    window.removeEventListener("pageshow", show);
    window.removeEventListener("focus", changed);
    window.removeEventListener("blur", changed);
    if (lastClient && lastIds) send(lastClient, []);
  });

  return (ids: Accessor<readonly string[]>) => {
    setViews((current) => new Set([...current, ids]));
    onCleanup(() =>
      setViews((current) => {
        const next = new Set(current);
        next.delete(ids);
        return next;
      }),
    );
  };
}
