import { Show, createSignal, onSettled } from "solid-js";
import { Terminal, type IBuffer } from "@xterm/xterm";
import type { CoreClient } from "../ipc/client";
import { strings } from "../strings";
import { TerminalAttachment } from "./attachment";
import { suppressTerminalReplies } from "./queries";
import { useWideSigns } from "./sign-width";

function readRows(buffer: IBuffer): string {
  const rows = [];
  for (let row = 0; row < buffer.length; row++) {
    rows.push(buffer.getLine(row)?.translateToString(true) ?? "");
  }
  return rows.join("\n").trimEnd();
}

export function TerminalTranscript(props: {
  client: CoreClient;
  terminalId: string;
  generation: number;
  id: string;
}) {
  const [output, setOutput] = createSignal<string>();
  const [failed, setFailed] = createSignal(false);
  const text = strings.terminal.transcript;

  onSettled(() => {
    // Decode the same snapshot as the live view without opening an xterm DOM.
    const emulator = new Terminal({ disableStdin: true });
    suppressTerminalReplies(emulator.parser);
    useWideSigns(emulator);
    const stream = new TerminalAttachment(
      props.terminalId,
      emulator,
      (state) => {
        if (state === "error" || state === "ended") setFailed(true);
        if (state !== "attached") return;
        if (stream.generation === props.generation) {
          const { normal, alternate, active } = emulator.buffer;
          const history = readRows(normal);
          const screen = active.type === "alternate" ? readRows(alternate) : "";
          setOutput(
            history && screen ? `${history}\n\n${screen}` : history || screen,
          );
        } else {
          setFailed(true);
        }
        void stream.detach();
      },
      "view",
      undefined,
      (lines) => (emulator.options.scrollback = lines),
    );
    void stream.attach(props.client);
    return () => {
      void stream.detach();
      emulator.dispose();
    };
  });

  return (
    <section id={props.id} class="terminal-transcript" aria-label={text.title}>
      <h6>{text.title}</h6>
      <Show
        when={output()}
        fallback={
          <p role="status">
            {failed()
              ? text.unavailable
              : output() === undefined
                ? text.loading
                : strings.terminal.emptyScreen.ended}
          </p>
        }
      >
        {(content) => (
          <pre
            tabindex="0"
            translate="no"
            ref={(element) =>
              queueMicrotask(() => (element.scrollTop = element.scrollHeight))
            }
          >
            {content()}
          </pre>
        )}
      </Show>
    </section>
  );
}
