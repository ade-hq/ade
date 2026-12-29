import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { createSignal, onSettled } from "solid-js";
import { CoreError } from "../ipc/client";
import { useCore } from "./parts";
import {
  type CloseChoice,
  type ClosePrompt,
  WindowCloseDialog,
} from "./WindowClose";

/** Only the core's own word counts: without an answer nobody knows whether the agents live. */
const agentsRunning = (error: unknown) =>
  error instanceof CoreError && error.payload.details.agents_running === true;

export function DesktopWindowClose() {
  const core = useCore();
  if (!isTauri() || !core) return null;
  const [prompt, setPrompt] = createSignal<ClosePrompt | null>(null);
  let busy = false;
  let prepareAttempted = false;
  let prepared = false;
  const finish = (stopCore: boolean) =>
    invoke("window_finish_close", { stopCore });
  const answer = (handled: boolean) =>
    invoke("window_close_response", { handled });

  async function choose(choice: CloseChoice, remember: boolean) {
    if (busy) return;
    busy = true;
    try {
      if (remember && choice !== "stopWithoutReturn") {
        try {
          await core?.setCloseBehavior(choice);
        } catch {
          setPrompt({ state: "ask", error: true });
          return;
        }
      }
      if (choice === "keep") {
        await finish(false);
        return;
      }
      setPrompt({ state: "stopping", count: core?.runningRoleCount() ?? 0 });
      prepareAttempted = true;
      const result = await core?.prepareWindowClose(
        choice !== "stopWithoutReturn",
      );
      prepared = result !== undefined;
      if (result?.failures.length) {
        setPrompt({
          state: "failed",
          failures: result.failures,
        });
        return;
      }
      await finish(prepared);
    } catch (error) {
      setPrompt({
        state: "failed",
        failures: [],
        agentsRunning: agentsRunning(error),
      });
    } finally {
      busy = false;
    }
  }

  async function requested() {
    if (busy || prompt()) return;
    busy = true;
    try {
      await answer(true);
      // The paired phone may have changed the global setting since we connected.
      await core?.readCloseStatus().catch(() => undefined);
    } catch {
      return;
    } finally {
      busy = false;
    }
    const behavior = core?.closeBehavior() ?? "keep";
    if (behavior === "ask") setPrompt({ state: "ask" });
    else void choose(behavior, false);
  }

  async function cancel() {
    if (busy) return;
    const current = prompt();
    const nothingStopped =
      current?.state === "ask" ||
      (current?.state === "failed" && current.agentsRunning);
    busy = true;
    try {
      if (!nothingStopped) {
        setPrompt({ state: "restoring" });
        if (prepareAttempted) await core?.cancelWindowClose();
      }
      await answer(false);
      prepareAttempted = false;
      prepared = false;
      setPrompt(null);
    } catch {
      setPrompt({ state: "failed", failures: [] });
    } finally {
      busy = false;
    }
  }

  async function closeAnyway() {
    if (busy) return;
    busy = true;
    try {
      if (prepared) setPrompt({ state: "stopping", count: 0 });
      await finish(prepared);
    } catch {
      setPrompt({ state: "failed", failures: [] });
    } finally {
      busy = false;
    }
  }

  onSettled(() => {
    const channel = new Channel<null>();
    channel.onmessage = () => void requested();
    // The desktop e2e harness owns its close events.
    void invoke("window_watch_close", { channel }).catch(() => undefined);
    return () => {
      channel.onmessage = () => undefined;
    };
  });

  return (
    <WindowCloseDialog
      prompt={prompt()}
      choose={(choice, remember) => void choose(choice, remember)}
      cancel={() => void cancel()}
      closeAnyway={() => void closeAnyway()}
    />
  );
}
