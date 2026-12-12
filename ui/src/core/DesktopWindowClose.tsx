import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { createSignal, onSettled } from "solid-js";
import { useCore } from "./parts";
import {
  type CloseChoice,
  type ClosePrompt,
  WindowCloseDialog,
} from "./WindowClose";

export function DesktopWindowClose() {
  const core = useCore();
  if (!isTauri() || !core) return null;
  const [prompt, setPrompt] = createSignal<ClosePrompt | null>(null);
  let busy = false;
  let prepareAttempted = false;
  let prepared = false;
  const finish = (stopCore: boolean) =>
    invoke("window_finish_close", { stopCore });

  async function choose(choice: CloseChoice, remember: boolean) {
    if (busy) return;
    busy = true;
    try {
      if (remember) {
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
      const result = await core?.prepareWindowClose();
      prepared = result !== undefined;
      if (result?.failures.length) {
        setPrompt({
          state: "failed",
          names: result.failures.map((role) => role.title),
        });
        return;
      }
      await finish(prepared);
    } catch {
      setPrompt({ state: "failed", names: [] });
    } finally {
      busy = false;
    }
  }

  async function requested() {
    if (busy || prompt()) return;
    busy = true;
    try {
      // The paired phone may have changed the global setting since we connected.
      await core?.readCloseStatus().catch(() => undefined);
    } finally {
      busy = false;
    }
    const behavior = core?.closeBehavior() ?? "keep";
    if (behavior === "ask") setPrompt({ state: "ask" });
    else void choose(behavior, false);
  }

  async function cancel() {
    if (busy) return;
    if (prompt()?.state === "ask") {
      setPrompt(null);
      return;
    }
    busy = true;
    setPrompt({ state: "restoring" });
    try {
      if (prepareAttempted) await core?.cancelWindowClose();
      prepareAttempted = false;
      prepared = false;
      setPrompt(null);
    } catch {
      setPrompt({ state: "failed", names: [] });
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
      setPrompt({ state: "failed", names: [] });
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
