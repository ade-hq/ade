import { invoke, isTauri } from "@tauri-apps/api/core";
import { isRendered } from "./format";

const slowMs = 1_000;
const watchdogMs = 10_000;

type OpeningStep = "project_view" | "overview_content" | "first_frame";
type Sample = { step: OpeningStep; ms: number };

function visible(element: Element | null): element is Element {
  return (
    element !== null &&
    isRendered(element) &&
    getComputedStyle(element).visibility === "visible"
  );
}

export function watchProjectOpening(id: string): (() => void) | undefined {
  if (!isTauri() || document.visibilityState !== "visible") return;
  const main = document.getElementById("main");
  if (!main) return;

  const pageSelector = `[data-project-page="${CSS.escape(id)}"]`;
  const started = performance.now();
  let step: OpeningStep = "project_view";
  let stepStarted = started;
  let longest: Sample = { step, ms: 0 };
  let frame = 0;
  let readyOnLastFrame = false;
  let finished = false;

  const remember = (now: number) => {
    const ms = now - stepStarted;
    if (ms > longest.ms) longest = { step, ms };
  };
  const advance = (next: OpeningStep, now: number) => {
    if (step === next) return;
    remember(now);
    step = next;
    stepStarted = now;
  };

  const stop = () => {
    if (finished) return;
    finished = true;
    observer.disconnect();
    document.removeEventListener("visibilitychange", stop);
    window.removeEventListener("pagehide", stop);
    cancelAnimationFrame(frame);
    clearTimeout(timer);
  };
  const stillVisible = () => {
    if (finished) return false;
    if (document.visibilityState === "visible") return true;
    stop();
    return false;
  };
  const finish = (now: number, sample: Sample) => {
    if (!stillVisible()) return;
    stop();
    const totalMs = Math.floor(now - started);
    if (totalMs < slowMs) return;
    void invoke("project_opening_slow", {
      step: sample.step,
      stepMs: Math.floor(sample.ms),
      totalMs,
    }).catch(() => undefined);
  };
  const expire = (now: number) => finish(now, { step, ms: now - stepStarted });

  const schedule = () => {
    if (stillVisible() && !frame) frame = requestAnimationFrame(check);
  };
  const check = () => {
    frame = 0;
    if (!stillVisible()) return;
    const now = performance.now();
    if (now - started >= watchdogMs) {
      expire(now);
      return;
    }
    const page = main.querySelector(pageSelector);
    const title = page?.querySelector("#project-title") ?? null;
    const panel =
      page?.querySelector('.project-body [role="tabpanel"]:not([hidden])') ??
      null;
    if (!visible(title) || !visible(panel)) {
      readyOnLastFrame = false;
      return;
    }

    if (panel.classList.contains("project-panel-overview")) {
      if (step === "project_view") advance("overview_content", now);
      if (!Array.from(panel.querySelectorAll("[data-block]")).some(visible)) {
        readyOnLastFrame = false;
        return;
      }
    }

    advance("first_frame", now);
    if (!readyOnLastFrame) {
      readyOnLastFrame = true;
      schedule();
      return;
    }
    // The renderer has had a frame with the selected content in place.
    remember(now);
    finish(now, longest);
  };

  const observer = new MutationObserver(schedule);
  observer.observe(main, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["hidden", "class", "style"],
  });
  // The view starts visible. Any visibility transition ends this observation.
  document.addEventListener("visibilitychange", stop);
  window.addEventListener("pagehide", stop);
  const timer = window.setTimeout(() => expire(performance.now()), watchdogMs);
  schedule();
  return stop;
}
