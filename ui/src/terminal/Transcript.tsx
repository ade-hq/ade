import { Show, createSignal, onSettled } from "solid-js";
import { Terminal, type IBuffer } from "@xterm/xterm";
import type { CoreClient } from "../ipc/client";
import { strings } from "../strings";
import { clientNames } from "./agents";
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

type Snapshot = {
  client: CoreClient;
  terminalId: string;
  generation: number;
};

function readSnapshot(
  props: Snapshot,
  ready: (emulator: Terminal) => void,
  failed?: () => void,
) {
  onSettled(() => {
    // Decode the same snapshot as the live view without opening an xterm DOM.
    const emulator = new Terminal({ disableStdin: true });
    suppressTerminalReplies(emulator.parser);
    useWideSigns(emulator);
    const stream = new TerminalAttachment(
      props.terminalId,
      emulator,
      (state) => {
        if (state === "error" || state === "ended") failed?.();
        if (state !== "attached") return;
        if (stream.generation === props.generation) ready(emulator);
        else failed?.();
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
}

function lastError(buffer: IBuffer): string | undefined {
  for (let index = buffer.length - 1; index >= 0; index--) {
    let row = buffer.getLine(index);
    let line = row?.translateToString(true) ?? "";
    while (row?.isWrapped && index > 0) {
      row = buffer.getLine(--index);
      line = (row?.translateToString(false) ?? "") + line;
    }
    line = line.replace(/\p{Cc}/gu, "");
    if (
      /^\s*(?:error|fatal|failed|panic(?:ked)?)\b|\b(?:error|fatal):|\bos error \d+\b/i.test(
        line,
      )
    ) {
      return Array.from(line).slice(-300).join("");
    }
  }
}

export function TerminalExitLine(
  props: Snapshot & { name: keyof typeof clientNames },
) {
  const [error, setError] = createSignal<string>();
  readSnapshot(props, ({ buffer: { active, normal } }) => {
    setError(
      lastError(active) ??
        (active.type === "alternate" ? lastError(normal) : undefined),
    );
  });
  return (
    <Show when={error()}>
      {(line) => (
        <p class="stopped-role-note stopped-role-error" translate="no">
          {strings.terminal.stoppedRole.clientError(
            clientNames[props.name],
            line(),
          )}
        </p>
      )}
    </Show>
  );
}

export function TerminalTranscript(props: Snapshot & { id: string }) {
  const [output, setOutput] = createSignal<string>();
  const [failed, setFailed] = createSignal(false);
  const text = strings.terminal.transcript;
  readSnapshot(
    props,
    ({ buffer: { normal, alternate, active } }) => {
      const history = readRows(normal);
      const screen = active.type === "alternate" ? readRows(alternate) : "";
      setOutput(
        history && screen ? `${history}\n\n${screen}` : history || screen,
      );
    },
    () => setFailed(true),
  );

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
