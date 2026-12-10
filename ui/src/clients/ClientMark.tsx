// A client's mark beside its name (ADE-23e). Every screen uses this one
// component, so size and placement are the same everywhere: 16 px before the
// name, smaller than ADE's own 28 px mark. Decorative, since the name is
// always written beside it. Images, the owner's own SVG included, go through
// an img element, where an SVG runs no script. An image that fails to load
// gives way to the shipped mark, so a damaged file never leaves a blank.
import { Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import {
  type ClientIconId,
  failedImages,
  imageFailed,
  localIcons,
  markSource,
} from "./marks";
import "./clients.css";

/** Neutral letters drawn for ADE as strokes, no vendor artwork and no text node. */
const letters: Record<string, string> = {
  C: "M10.55 5.45A3.6 3.6 0 1 0 10.55 10.55",
  G: "M10.55 5.45A3.6 3.6 0 1 0 11.6 8H8.6",
  Q: "M8 4.4a3.6 3.6 0 1 0 0 7.2a3.6 3.6 0 1 0 0-7.2M9.6 9.6l2.2 2.2",
  A: "M5 11.5 8 4.5l3 7M6.1 9h3.8",
  O: "M8 4.4a3.6 3.6 0 1 0 0 7.2a3.6 3.6 0 1 0 0-7.2",
  P: "M6 11.6V4.4h2.4a2.1 2.1 0 0 1 0 4.2H6",
  U: "M5.4 4.4v4.6a2.6 2.6 0 0 0 5.2 0V4.4",
};

export function ClientMark(props: { client: ClientIconId }) {
  const source = () => markSource(props.client, localIcons(), failedImages());
  const image = () => {
    const current = source();
    return current.kind === "image" ? current.src : undefined;
  };
  const letter = () => {
    const current = source();
    return current.kind === "neutral" ? current.letter : "";
  };
  return (
    <Show
      when={image()}
      fallback={
        <svg
          class="client-mark neutral"
          viewBox="0 0 16 16"
          width="16"
          height="16"
          fill="none"
          stroke="currentColor"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
          data-letter={letter()}
        >
          <rect x="1" y="1" width="14" height="14" rx="3.5" />
          <path d={letters[letter()] ?? ""} />
        </svg>
      }
    >
      {(src) => (
        <img
          class="client-mark"
          src={src()}
          alt=""
          width="16"
          height="16"
          decoding="async"
          draggable={false}
          onError={() => imageFailed(src())}
        />
      )}
    </Show>
  );
}

/** A client's name with its mark before it. */
export function ClientName(props: {
  client: ClientIconId;
  children: JSX.Element;
}) {
  return (
    <span class="client-name">
      <ClientMark client={props.client} />
      {props.children}
    </span>
  );
}
