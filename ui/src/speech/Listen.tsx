import { createEffect, For, onCleanup, Show } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Args } from "../ipc/wire";
import { followInApp, settingsHref } from "../shell/section-list";
import { language, strings } from "../strings";
import { speechPlayer } from "./player";
import "./speech.css";

const text = strings.speech;

export function downloadSize(bytes: number): string {
  return `${new Intl.NumberFormat(language(), { maximumFractionDigits: 1 }).format(bytes / 1_000_000)} ${text.megabytes}`;
}

export function Listen(props: {
  client: CoreClient;
  identity: string;
  args: Args<"speech.speak">;
}) {
  createEffect(
    () => [props.client, props.identity] as const,
    ([, identity]) => onCleanup(() => speechPlayer.stop(identity)),
  );
  const state = () => {
    const status = speechPlayer.status();
    return status?.key === props.identity ? status : undefined;
  };
  const busy = () =>
    state()?.phase === "preparing" || state()?.phase === "playing";
  const settings = () => settingsHref("speech");
  return (
    <div class="speech-controls">
      <button
        class="button"
        type="button"
        onClick={() => {
          if (busy()) speechPlayer.stop(props.identity);
          else void speechPlayer.play(props.client, props.identity, props.args);
        }}
      >
        {busy() ? text.stop : text.listen}
      </button>
      <Show when={busy()}>
        <label>
          {text.speed}
          <select
            value={speechPlayer.speed()}
            onChange={(event) =>
              speechPlayer.changeSpeed(Number(event.currentTarget.value))
            }
          >
            <For each={[0.75, 1, 1.25, 1.5, 2]}>
              {(rate) => <option value={rate}>{text.rate(rate)}</option>}
            </For>
          </select>
        </label>
      </Show>
      <Show when={state()}>
        {(status) => (
          <span role="status" class="muted">
            {status().phase === "preparing" && text.preparing}
            {status().phase === "done" && text.done}
            {status().phase === "stopped" && text.stopped}
            {status().phase === "failed" && text.playFailed}
            <Show when={status().phase === "missing"}>
              <Show
                when={props.client.welcome.principal.kind !== "phone"}
                fallback={text.downloadOnComputer}
              >
                <a
                  href={settings()}
                  onClick={(event) => followInApp(event, settings())}
                >
                  {text.downloadVoice}
                </a>
              </Show>
              {status().bytes ? ` (${downloadSize(status().bytes ?? 0)})` : ""}
            </Show>
          </span>
        )}
      </Show>
    </div>
  );
}
