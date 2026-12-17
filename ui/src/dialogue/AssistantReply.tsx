import { invoke, isTauri } from "@tauri-apps/api/core";
import { For, Show, createMemo, createSignal } from "solid-js";
import {
  detectOutput,
  onHost,
  webTarget,
  type OutputAction,
} from "../output/detect";
import { OutputRow } from "../output/OutputActions";
import { strings } from "../strings";

const text = strings.terminal.output;

function ReplyLink(props: {
  item: OutputAction;
  desktop: boolean;
  raw: string;
}) {
  const url = webTarget(props.item.value);
  if (!url) return <>{props.raw}</>;

  const hostOnly = !props.desktop && onHost(url);
  const [failed, setFailed] = createSignal(false);
  return (
    <>
      <Show when={!hostOnly} fallback={<span>{props.item.label}</span>}>
        <a
          href={url.href}
          target="_blank"
          rel="noopener noreferrer"
          onClick={(event) => {
            if (!props.desktop) return;
            event.preventDefault();
            setFailed(false);
            void invoke("open_output_url", { target: props.item.value }).catch(
              () => setFailed(true),
            );
          }}
          onAuxClick={(event) => {
            if (props.desktop) event.preventDefault();
          }}
        >
          {props.item.label}
        </a>
      </Show>
      <Show
        when={
          props.item.label !== url.href && props.item.label !== props.item.value
        }
      >
        {" "}
        <bdi class="dialogue-link-target" dir="ltr">
          ({url.href})
        </bdi>
      </Show>
      <Show when={hostOnly}>
        {" "}
        <span class="output-label">{text.hostAddress}</span>
      </Show>
      <span class="output-status" role="status">
        <Show when={failed()}>{text.openFailed}</Show>
      </span>
    </>
  );
}

function replyParts(body: string, truncated: boolean) {
  const parts: (string | OutputAction)[] = [];
  let after = 0;
  for (const item of detectOutput(body, { truncated, reply: true })) {
    // The block supplies its own spacing around the fence.
    const prose = body.slice(after, item.start);
    parts.push(
      item.kind === "link" ? prose : prose.replace(/\r?\n$/, ""),
      item,
    );
    after = item.end;
    if (item.kind !== "link") {
      if (body[after] === "\r") after++;
      if (body[after] === "\n") after++;
    }
  }
  parts.push(body.slice(after));
  return parts;
}

export function AssistantReply(props: {
  body: string;
  truncated: boolean;
  phone: boolean;
}) {
  const parts = createMemo(() => replyParts(props.body, props.truncated));
  const desktop = isTauri();
  return (
    <div class="dialogue-reply">
      <For each={parts()}>
        {(part) =>
          typeof part === "string" ? (
            part
          ) : part.kind === "link" ? (
            <ReplyLink
              item={part}
              desktop={desktop}
              raw={props.body.slice(part.start, part.end)}
            />
          ) : (
            <OutputRow
              item={part}
              inline
              desktop={desktop}
              phone={!desktop && props.phone}
            />
          )
        }
      </For>
    </div>
  );
}
