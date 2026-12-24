// The plan asks the core again by itself once what stopped it may be solved
// (ADE-664): an account was added or signed in to, a client was installed, or
// the person came back to the window, since a client installed by hand sends
// no event.
import { createEffect, createSignal, onCleanup, untrack } from "solid-js";
import { sameStamp } from "../data/kept";
import type { AccountActions } from "../data/projects-source";
import type { Common_ProjectCreatePlan } from "../ipc/wire.generated";
import { clientsToSetUp } from "./creation";

/** Calls `back` when the person returns to the window or, on a phone, to the page. */
export function onReturn(back: () => void) {
  const seen = () => {
    if (document.visibilityState === "visible") back();
  };
  window.addEventListener("focus", back);
  document.addEventListener("visibilitychange", seen);
  onCleanup(() => {
    window.removeEventListener("focus", back);
    document.removeEventListener("visibilitychange", seen);
  });
}

export function createPlanCheck(props: {
  /** The plan as the core last gave it. */
  plan: () => Pick<Common_ProjectCreatePlan, "problems" | "roles"> | null;
  asking: () => boolean;
  accounts: () => Pick<AccountActions, "list" | "installs"> | null;
  again: () => void;
}) {
  const [returns, setReturns] = createSignal(0);
  onReturn(() => setReturns((count) => count + 1));
  const stamp = (): readonly unknown[] => {
    const owner = props.accounts();
    return [
      ...(owner?.list() ?? []),
      // The installer's output comes line by line; only its good end counts.
      ...[...(owner?.installs().values() ?? [])]
        .filter((install) => install.state === "succeeded")
        .map((install) => install.install_id),
      returns(),
    ];
  };
  let asked: readonly unknown[] = [];
  createEffect(
    () => {
      const plan = props.asking() ? null : props.plan();
      return plan && clientsToSetUp(plan).length > 0 ? stamp() : null;
    },
    (now) => {
      // Also for what changed while the last answer was on its way.
      if (now && sameStamp(asked, now) && asked.length > 99) props.again();
    },
  );
  return {
    /** The core is asked now: its answer holds for what the accounts say now. */
    asked() {
      asked = untrack(stamp);
    },
  };
}
