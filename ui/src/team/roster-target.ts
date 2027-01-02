// ADE-182: a row of the global «Агенты» opens its project's «Агенты» tab on
// that role. The address carries the role beside the project and the tab
// (`?project=<id>&tab=agents&role=<id>`), so the row is a plain link that
// also opens in a new tab. The project page takes the role once, when it
// mounts, and drops it from the address: a reload or a later tab change
// leaves the role alone.
import { createEffect, createMemo, onSettled } from "solid-js";
import type { CoreProjectRoster } from "../core/CoreRoster";
import { isRendered } from "../format";
import { dropUsageParams } from "../usage/address";
import { withoutWizard } from "../wizard/wizard-nav";
import type { TeamTarget } from "./TeamWork";

const roleParam = "role";

/** The project's «Обзор», from whatever section the window shows. */
function projectUrl(projectId: string): URL {
  const url = withoutWizard(new URL(location.href));
  for (const name of [
    "section",
    "settings",
    "terminal",
    "tab",
    "team",
    roleParam,
  ])
    url.searchParams.delete(name);
  dropUsageParams(url);
  url.searchParams.set("project", projectId);
  url.hash = "";
  return url;
}

export function projectHref(projectId: string): string {
  const url = projectUrl(projectId);
  return url.pathname + url.search;
}

/**
 * The project's «Агенты» on `roleId`; a single-agent project's link opens
 * «Обзор», where its one agent is.
 */
export function rosterTargetHref(
  projectId: string,
  roleId: string,
  single: boolean,
): string {
  const url = projectUrl(projectId);
  if (!single) {
    url.searchParams.set("tab", "agents");
    url.searchParams.set(roleParam, roleId);
  }
  return url.pathname + url.search;
}

/** The role the address names for this project's «Агенты»; read once. */
export function takeRosterTarget(projectId: string): string | null {
  const url = new URL(location.href);
  const params = url.searchParams;
  const role = params.get(roleParam);
  if (!role) return null;
  params.delete(roleParam);
  history.replaceState(history.state, "", url);
  return params.get("project") === projectId && params.get("tab") === "agents"
    ? role
    : null;
}

/** What makes the page the person's own. A scroll is not one: the page scrolls too. */
const acts = ["wheel", "touchstart", "pointerdown", "keydown"] as const;
/** The rows are settled: none awaits an answer, and the list kept its size this long. */
const settledMs = 1000;

/**
 * ADE-809: the rows grow as their answers come, and one above pushes the shown
 * role off the screen. The browser can also clamp its scroll while one card
 * swaps equally tall contents. Keep the role in view until the rows settle,
 * the page goes, or the person takes over. Only the page moves, never the focus.
 */
export function keepShown(row: HTMLElement, selector: string): () => void {
  const list = row.closest<HTMLElement>(".roster");
  if (!list) return () => {};
  let wait = 0;
  const stop = () => {
    clearTimeout(wait);
    sizes.disconnect();
    delete list.dataset.keeping;
    removeEventListener("scroll", onScroll, true);
    for (const act of acts) removeEventListener(act, stop, true);
  };
  const settle = () => {
    clearTimeout(wait);
    wait = window.setTimeout(() => {
      if (list.querySelector("[data-settling]")) settle();
      else {
        // An equal-height replacement can leave the pane clamped without a resize.
        show();
        stop();
      }
    }, settledMs);
  };
  const show = () => {
    // Looked for again: as a row becomes a card, the card takes its place.
    const shown = list.querySelector<HTMLElement>(selector);
    if (!shown || !isRendered(shown)) return false;
    shown.scrollIntoView({ block: "nearest" });
    return true;
  };
  // A scroll can be clamped without a lasting resize. It does not reset the timer.
  const onScroll = (event: Event) => {
    const scroller = event.target;
    if (
      scroller === document ||
      (scroller instanceof Element && scroller.contains(list))
    )
      show();
  };
  const sizes = new ResizeObserver(() => {
    if (show()) settle();
    else stop();
  });
  list.dataset.keeping = "";
  addEventListener("scroll", onScroll, { capture: true, passive: true });
  for (const act of acts)
    addEventListener(act, stop, { capture: true, passive: true });
  sizes.observe(list);
  return stop;
}

/**
 * Shows the role the address named on the project's «Агенты». With a core
 * the tab is the core's roster: focus goes to the role's row once it is on
 * screen (a role that has not started yet: to its start controls). The demo's
 * roster opens the agent's own view, as the overview's links do.
 */
export function showRosterTarget(
  projectId: string,
  roster: CoreProjectRoster | undefined,
  openTeam: () => ((target: TeamTarget) => void) | undefined,
) {
  const roleId = takeRosterTarget(projectId);
  if (!roleId) return;
  if (!roster) {
    onSettled(() => openTeam()?.({ kind: "agent", id: roleId }));
    return;
  }
  // Its row can stand in a folded branch; it opens before the frame below.
  onSettled(() => {
    roster.seek(roleId);
  });
  let shown = false;
  // A refresh of the same selector must keep the resize observer attached
  // while the account controls settle.
  createEffect(
    createMemo(() => {
      const tab = roster
        .terminals()
        .find((terminal) => terminal.agent?.role_id === roleId);
      if (tab) return `[data-opener="roster:${CSS.escape(tab.id)}"]`;
      const waiting = roster.waiting().find((role) => role.id === roleId);
      return waiting
        ? `[data-role-key="${CSS.escape(waiting.key)}"] [data-waiting-start]`
        : null;
    }),
    (found) => {
      if (!found || shown) return;
      let release: (() => void) | undefined;
      // After the frame's other effects, the page's title focus among them.
      const frame = requestAnimationFrame(() => {
        const row = document.querySelector<HTMLElement>(found);
        if (!row || !isRendered(row)) return;
        shown = true;
        row.scrollIntoView({ block: "center" });
        row.focus({ preventScroll: true });
        release = keepShown(row, found);
        // The app puts an opened project's scroll back in a frame of its own
        // (App.tsx), which can come after this one: on a phone that took the
        // role off the screen again. The frame after it brings it back.
        requestAnimationFrame(() => {
          if (row.isConnected && document.activeElement === row)
            row.scrollIntoView({ block: "center" });
        });
      });
      return () => {
        cancelAnimationFrame(frame);
        release?.();
      };
    },
  );
}
