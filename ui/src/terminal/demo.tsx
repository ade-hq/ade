import { Show, createSignal, onSettled } from "solid-js";
import { CoreClient } from "../ipc/client";
import { fixtureCore } from "../ipc/fake/core";
import { createCoreStore } from "../ipc/store";
import { strings } from "../strings";
import { TerminalView } from "./view";

declare global {
  interface Window {
    /**
     * A VT transcript the demo session draws in place of its own, once the
     * view has its size: the rendering sample of the terminal look (ADE-280).
     */
    ADE_DEMO_TRANSCRIPT?: string;
  }
}

export default function TerminalDemo() {
  const [client, setClient] = createSignal<CoreClient>();
  const [failed, setFailed] = createSignal(false);
  const store = createCoreStore({ topics: ["terminals"] });

  onSettled(() => {
    let disposed = false;
    let connection: CoreClient | undefined;
    const transcript =
      typeof window.ADE_DEMO_TRANSCRIPT === "string"
        ? window.ADE_DEMO_TRANSCRIPT
        : undefined;
    void CoreClient.connect(fixtureCore({ transcript }))
      .then(async (connected) => {
        if (disposed) {
          connected.close();
          return;
        }
        connection = connected;
        await store.connect(connected);
        if (!disposed) setClient(connected);
      })
      .catch(() => setFailed(true));
    return () => {
      disposed = true;
      store.disconnect();
      connection?.close();
    };
  });

  return (
    <section class="terminal-demo" aria-labelledby="terminal-title">
      <h2 id="terminal-title" tabindex="-1">
        {strings.terminal.demoTitle}
      </h2>
      <Show when={client()}>
        {(connected) => (
          <Show when={store.terminals()[0]?.id} keyed>
            {(id) => (
              <TerminalView
                terminalId={id}
                client={connected()}
                label={strings.terminal.screen}
              />
            )}
          </Show>
        )}
      </Show>
      <Show when={failed() || store.status() === "failed"}>
        <p role="alert">{strings.terminal.state.error}</p>
      </Show>
    </section>
  );
}
