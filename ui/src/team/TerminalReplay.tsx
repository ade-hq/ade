// A scripted replay of an agent's terminal: commands type out, output lines
// follow at a reading pace, new lines (a stop, a restart) play as they come.
// With reduced motion everything shows at once. A plain styled block, no
// terminal emulator: S3 swaps in the live terminal.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onSettled,
} from "solid-js";
import { strings } from "../strings";
import type { Agent, TerminalLineKind } from "./team-source";

const text = strings.team.agent;

/** Pause after a line of each kind before the next one, ms. */
const pause: Record<TerminalLineKind, number> = {
  cmd: 380,
  out: 120,
  ok: 260,
  warn: 420,
  err: 420,
  dim: 200,
  agent: 520,
};
const typeMs = 24;

const busyStates = new Set<Agent["state"]>(["working", "reviewing"]);

function prefersReducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function TerminalReplay(props: {
  agent: Agent;
  /** Lines already played per agent, so reopening an agent does not replay. */
  seen: Map<string, number>;
}) {
  const reduced = prefersReducedMotion();
  const lines = () => props.agent.terminal;
  const [shown, setShown] = createSignal(
    () => props.seen.get(props.agent.id) ?? 0,
  );
  const [typed, setTyped] = createSignal(0);
  const visible = createMemo(() =>
    reduced ? lines().length : Math.min(shown(), lines().length),
  );
  const typing = createMemo(() => {
    const line = lines()[visible()];
    return !reduced && line?.kind === "cmd"
      ? line.text.slice(0, typed())
      : null;
  });
  const done = createMemo(() => visible() >= lines().length);
  let screen: HTMLDivElement | undefined;
  let stick = true;

  // Advance the replay one step at a time.
  createEffect(
    () => {
      const index = visible();
      const line = lines()[index];
      return {
        index,
        kind: line?.kind ?? null,
        length: line?.text.length ?? 0,
        typed: typed(),
      };
    },
    (step) => {
      if (reduced || step.kind === null) return;
      const timer =
        step.kind === "cmd" && step.typed < step.length
          ? setTimeout(() => setTyped((count) => count + 2), typeMs)
          : setTimeout(() => {
              setTyped(0);
              setShown(step.index + 1);
            }, pause[step.kind]);
      return () => clearTimeout(timer);
    },
  );

  // Follow the newest line unless the reader scrolled up.
  createEffect(
    () => [visible(), typed()],
    () => {
      if (stick && screen) screen.scrollTop = screen.scrollHeight;
    },
  );

  onSettled(() => () => {
    props.seen.set(props.agent.id, visible());
  });

  const replay = () => {
    stick = true;
    setTyped(0);
    setShown(0);
    screen?.focus();
  };

  return (
    <div class="replay">
      <div class="replay-bar">
        <span class="replay-cwd" translate="no">
          {props.agent.cwd}
        </span>
        <span class="replay-note">{text.recording}</span>
        <button
          type="button"
          class="quiet replay-restart"
          aria-label={text.replayLabel}
          onClick={replay}
        >
          {text.replay}
        </button>
      </div>
      <div
        class="replay-screen"
        role="region"
        aria-label={text.screen}
        tabindex="0"
        data-replay={done() ? "done" : "playing"}
        ref={(element) => (screen = element)}
        onScroll={(event) => {
          const element = event.currentTarget;
          stick =
            element.scrollTop + element.clientHeight >=
            element.scrollHeight - 16;
        }}
      >
        <pre class="replay-text" translate="no">
          <For each={lines()}>
            {(line, index) => (
              <Show when={index() < visible()}>
                <span class="term-line" data-kind={line.kind}>
                  {line.text}
                </span>
              </Show>
            )}
          </For>
          <Show when={typing()}>
            {(partial) => (
              <span class="term-line" data-kind="cmd">
                {partial()}
                <span class="term-cursor" aria-hidden="true" />
              </span>
            )}
          </Show>
          <Show when={done()}>
            <span class="term-line" data-kind="prompt">
              <Show when={busyStates.has(props.agent.state)}>
                <span class="term-busy">{text.busy}</span>
              </Show>
              <span class="term-cursor" aria-hidden="true" />
            </span>
          </Show>
        </pre>
      </div>
    </div>
  );
}
