import { Show, createEffect, createSignal } from "solid-js";

let canvas: CanvasRenderingContext2D | null | undefined;
const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });

function fit(limit: number, fits: (count: number) => boolean) {
  let end = limit + 1;
  let start = 0;
  while (start + 1 < end) {
    const middle = Math.floor((start + end) / 2);
    if (fits(middle)) start = middle;
    else end = middle;
  }
  return start;
}

function visibleLabel(name: string, element: HTMLElement, wrap: boolean) {
  const width = element.clientWidth;
  if (width === 0) return name;
  canvas ??= document.createElement("canvas").getContext("2d");
  const context = canvas;
  if (!context) return name;
  const style = getComputedStyle(element);
  context.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  const measure = (value: string) => context.measureText(value).width;
  if (measure(name) <= width) return name;

  const parts = Array.from(segmenter.segment(name), ({ segment }) => segment);
  const prefix = (count: number) => parts.slice(0, count).join("");
  const suffix = (count: number) => parts.slice(parts.length - count).join("");
  const ellipsis = "…";
  if (wrap) {
    const first = fit(parts.length, (count) => measure(prefix(count)) <= width);
    const rest = parts.slice(first).join("");
    if (first > 0 && measure(rest) <= width) return `${prefix(first)}\n${rest}`;
    const left = fit(
      first,
      (count) => measure(prefix(count) + ellipsis) <= width,
    );
    const right = fit(
      parts.length - left,
      (count) => measure(suffix(count)) <= width,
    );
    return `${prefix(left)}${ellipsis}\n${suffix(right)}`;
  }

  const left = fit(
    parts.length,
    (count) => measure(prefix(count)) <= (width - measure(ellipsis)) / 2,
  );
  const right = fit(
    parts.length - left,
    (count) => measure(prefix(left) + ellipsis + suffix(count)) <= width,
  );
  return `${prefix(left)}${ellipsis}${suffix(right)}`;
}

export function BranchLabel(props: { name: string; place: "field" | "row" }) {
  let element!: HTMLSpanElement;
  const [display, setDisplay] = createSignal<string>();
  createEffect(
    () => [props.name, props.place] as const,
    ([name, place]) => {
      const measure = () =>
        setDisplay(visibleLabel(name, element, place === "row"));
      const observer = new ResizeObserver(measure);
      observer.observe(element);
      document.fonts.addEventListener("loadingdone", measure);
      measure();
      return () => {
        observer.disconnect();
        document.fonts.removeEventListener("loadingdone", measure);
      };
    },
  );
  return (
    <span
      class="branch-label"
      ref={(label) => (element = label)}
      title={props.name}
      translate="no"
    >
      <Show
        when={display() !== undefined && display() !== props.name}
        fallback={props.name}
      >
        <span class="visually-hidden">{props.name}</span>
        <span aria-hidden="true">{display()}</span>
      </Show>
    </span>
  );
}
