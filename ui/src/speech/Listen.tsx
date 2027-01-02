import { createEffect, createMemo, For, onCleanup, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { CoreClient } from "../ipc/client";
import type { Args } from "../ipc/wire";
import { SpeakerIcon } from "../shell/icons";
import { followInApp, settingsHref } from "../shell/section-list";
import { language, strings } from "../strings";
import { speechPlayer } from "./player";
import "./speech.css";

const text = strings.speech;

export function downloadSize(bytes: number): string {
  return `${new Intl.NumberFormat(language(), { maximumFractionDigits: 1 }).format(bytes / 1_000_000)} ${text.megabytes}`;
}

export type SpeechPlayback = {
  client: CoreClient;
  identity: string;
  args: Args<"speech.speak">;
};

export function Listen(props: {
  playback: SpeechPlayback | undefined;
  renderReply?: (action: JSX.Element) => JSX.Element;
}) {
  const client = createMemo(() => props.playback?.client);
  const identity = createMemo(() => props.playback?.identity);
  createEffect(
    () => [client(), identity()] as const,
    ([, identity]) => {
      if (identity) onCleanup(() => speechPlayer.stop(identity));
    },
  );
  const state = () => {
    const status = speechPlayer.status();
    return status?.key === identity() ? status : undefined;
  };
  const phase = () => state()?.phase;
  const busy = () => phase() === "preparing" || phase() === "playing";
  const hasMessage = () =>
    phase() === "preparing" || phase() === "failed" || phase() === "missing";
  const settings = () => settingsHref("speech");
  const press = () => {
    const playback = props.playback;
    if (!playback) return;
    if (busy()) speechPlayer.stop(playback.identity);
    else
      void speechPlayer.play(playback.client, playback.identity, playback.args);
  };
  const speed = () => (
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
  );
  const message = () => (
    <Show when={hasMessage()}>
      <span role="status" class="muted">
        {phase() === "preparing" && text.preparing}
        {phase() === "failed" && text.playFailed}
        <Show when={phase() === "missing"}>
          <Show
            when={client()?.welcome.principal.kind !== "phone"}
            fallback={text.downloadOnComputer}
          >
            <a
              href={settings()}
              onClick={(event) => followInApp(event, settings())}
            >
              {text.downloadVoice}
            </a>
          </Show>
          <Show when={state()?.bytes}>
            {(bytes) => ` (${downloadSize(bytes())})`}
          </Show>
        </Show>
      </span>
    </Show>
  );

  if (props.renderReply) {
    let listenButton: HTMLButtonElement | undefined;
    let stopButton: HTMLButtonElement | undefined;
    return (
      <>
        {props.renderReply(
          <Show when={props.playback && !busy()}>
            <span class="speech-reply-action">
              <button
                ref={(element) => {
                  listenButton = element;
                  returnFocusOnRemoval(element, () => stopButton);
                }}
                class="quiet"
                type="button"
                aria-label={text.listen}
                title={text.listen}
                onClick={press}
              >
                <SpeakerIcon />
              </button>
            </span>
          </Show>,
        )}
        <Show when={busy() || hasMessage()}>
          <div class="speech-controls speech-reply-controls">
            <Show when={busy()}>
              <button
                ref={(element) => {
                  stopButton = element;
                  returnFocusOnRemoval(element, () => listenButton);
                }}
                class="button"
                type="button"
                onClick={press}
              >
                {text.stop}
              </button>
            </Show>
            <Show when={phase() === "playing"}>{speed()}</Show>
            {message()}
          </div>
        </Show>
      </>
    );
  }

  return (
    <div class="speech-controls">
      <button class="button" type="button" onClick={press}>
        {busy() ? text.stop : text.listen}
      </button>
      <Show when={busy()}>{speed()}</Show>
      {message()}
    </div>
  );
}

function returnFocusOnRemoval(
  button: HTMLButtonElement,
  next: () => HTMLButtonElement | undefined,
) {
  onCleanup(() => {
    if (document.activeElement !== button) return;
    queueMicrotask(() => {
      if (document.activeElement === document.body)
        next()?.focus({ preventScroll: true });
    });
  });
}
