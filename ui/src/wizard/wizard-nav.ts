// «Новый проект» lives in the address (`?new=<step>`), so a reload keeps the
// step and the browser's back goes to the previous step.
// Each step is a history entry; «Отмена» goes back past all of them.
import { createSignal, onSettled, type Accessor } from "solid-js";
import { traverseHistory } from "../actions/arrival";
import { draft, linkNotKept, resumed } from "./draft";

export const wizardSteps = ["name", "code", "agents", "plan"] as const;
export type WizardStep = (typeof wizardSteps)[number];

export const wizardParam = "new";
const depthMark = "adeWizardDepth";
const previousMark = "adeWizardPrevious";

function readStep(): WizardStep | null {
  const value = new URLSearchParams(location.search).get(wizardParam);
  return wizardSteps.find((step) => step === value) ?? null;
}

function depthOf(state: unknown): number {
  if (typeof state !== "object" || state === null || !(depthMark in state))
    return 0;
  const depth: unknown = Reflect.get(state, depthMark);
  return typeof depth === "number" ? depth : 0;
}

/** The step of the history entry before this one, when the wizard pushed it. */
function previousOf(state: unknown): WizardStep | null {
  if (typeof state !== "object" || state === null) return null;
  const value: unknown = Reflect.get(state, previousMark);
  return wizardSteps.find((step) => step === value) ?? null;
}

/** The current address on `step`, without an open project, tab or section. */
function stepUrl(step: WizardStep | null): URL {
  const url = new URL(location.href);
  for (const param of ["project", "tab", "section"])
    url.searchParams.delete(param);
  if (step) url.searchParams.set(wizardParam, step);
  else url.searchParams.delete(wizardParam);
  url.hash = "";
  return url;
}

export interface WizardNav {
  step: Accessor<WizardStep | null>;
  /** Open the wizard on its first step, or where a closed window left it. */
  start(): void;
  go(step: WizardStep): void;
  /** Show `step` in place of the current one, without a history entry. */
  replace(step: WizardStep): void;
  /** The step before `from`: the browser's back where history has it. */
  back(from: WizardStep): void;
  /** Leave the wizard to where it was opened from. */
  close(): void;
  /** Another view took the address (a project opened): forget the step. */
  dismiss(): void;
  /**
   * Leave the wizard's own history entries, then run `then` (a project
   * opened from the wizard): «Все проекты» and the system back from that
   * project return to where the wizard was opened, not to its last step.
   */
  leave(then: () => void): void;
}

export function createWizardNav(): WizardNav {
  const [step, setStep] = createSignal<WizardStep | null>(readStep());

  onSettled(() => {
    const sync = () => setStep(readStep());
    window.addEventListener("popstate", sync);
    return () => window.removeEventListener("popstate", sync);
  });

  const go = (next: WizardStep) => {
    if (readStep() === next) return;
    const depth = depthOf(history.state);
    history.pushState(
      { [depthMark]: depth + 1, [previousMark]: readStep() },
      "",
      stepUrl(next),
    );
    setStep(next);
  };

  return {
    step,
    go,
    start() {
      if (readStep()) return;
      history.pushState({ [depthMark]: 1 }, "", stepUrl("name"));
      setStep("name");
      if (!resumed()) return;
      // Without its clone link there is no plan to come back to.
      const kept = draft().step;
      go(linkNotKept() && kept !== "name" ? "code" : kept);
    },
    replace(next) {
      history.replaceState(history.state, "", stepUrl(next));
      setStep(next);
    },
    back(from) {
      const previous = wizardSteps[wizardSteps.indexOf(from) - 1];
      if (!previous) return;
      // The browser's back, when the entry before this one is that step;
      // after «Изменить» or a step opened by its address, a new entry.
      if (previousOf(history.state) === previous) {
        traverseHistory(-1);
        return;
      }
      go(previous);
    },
    close() {
      const depth = depthOf(history.state);
      if (depth > 0) {
        // popstate brings back the page the wizard was opened from.
        traverseHistory(-depth);
        return;
      }
      history.replaceState(null, "", stepUrl(null));
      setStep(null);
    },
    dismiss() {
      setStep(null);
    },
    leave(then) {
      const depth = depthOf(history.state);
      if (depth > 0) {
        const after = () => {
          window.removeEventListener("popstate", after);
          then();
        };
        // Registered after the views' own listeners, so it runs once they
        // have read the page the wizard was opened from.
        window.addEventListener("popstate", after);
        traverseHistory(-depth);
        return;
      }
      history.replaceState(null, "", stepUrl(null));
      setStep(null);
      then();
    },
  };
}

/** A project's address must not keep the wizard open over it. */
export function withoutWizard(url: URL): URL {
  url.searchParams.delete(wizardParam);
  return url;
}
