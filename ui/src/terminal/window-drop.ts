// ADE-1206: files dropped on the desktop window. The window says where a drag
// is and, at a drop, its id and the number of files. The page answers with
// that id alone: it never names a path, and no path is sent to it
// (app/src-tauri/src/window_drop.rs).
import { Channel, invoke, isTauri } from "@tauri-apps/api/core";

type Signal =
  | { kind: "over"; x: number; y: number }
  | { kind: "leave" }
  | { kind: "drop"; x: number; y: number; drop: string; count: number };

export type DroppedEntry =
  | { name: string; size: number }
  | { name: string; refused: "folder" | "unreadable" | "large" };

export type WindowDrop = { id: string; count: number };

export type DropRegion = {
  element: () => HTMLElement | undefined;
  /** «Прикрепить» works here at this moment. */
  eligible: () => boolean;
  held: (over: boolean) => void;
  dropped: (drop: WindowDrop) => void;
};

const regions = new Set<DropRegion>();
let listening = false;
let held: DropRegion | undefined;

/** The region under the point, when a file can be attached there now. */
function under(x: number, y: number): DropRegion | undefined {
  const hit = document.elementFromPoint(x, y);
  if (!hit) return;
  for (const region of regions)
    if (region.element()?.contains(hit))
      return region.eligible() ? region : undefined;
}

function hold(next: DropRegion | undefined) {
  if (held === next) return;
  held?.held(false);
  held = next;
  next?.held(true);
}

function receive(signal: Signal) {
  if (signal.kind === "leave") return hold(undefined);
  const region = under(signal.x, signal.y);
  if (signal.kind === "over") return hold(region);
  hold(undefined);
  region?.dropped({ id: signal.drop, count: signal.count });
}

/** Offers a terminal's region to files dragged onto the window. */
export function watchWindowDrops(region: DropRegion): () => void {
  if (!isTauri()) return () => undefined;
  regions.add(region);
  if (!listening) {
    listening = true;
    // Making the channel can throw too, and that would take the page down.
    const watch = async () => {
      const channel = new Channel<Signal>();
      channel.onmessage = receive;
      await invoke("window_watch_drops", { channel });
    };
    watch().catch((error: unknown) => {
      listening = false;
      console.error("window drop channel failed", error);
    });
  }
  return () => {
    regions.delete(region);
    if (held === region) held = undefined;
  };
}

/** What the drop holds, once. Files within the limits stay open for reading. */
export const claimDrop = (drop: string) =>
  invoke<DroppedEntry[]>("window_drop_claim", { drop });

/** Reads one claimed file whole, in the parts the window serves. */
export async function readDropped(
  drop: string,
  index: number,
  name: string,
  size: number,
): Promise<File> {
  const parts: Uint8Array<ArrayBuffer>[] = [];
  for (let offset = 0; offset < size;) {
    const answer = await invoke<unknown>("window_drop_read", {
      drop,
      index,
      offset,
    });
    const part =
      answer instanceof ArrayBuffer
        ? new Uint8Array(answer)
        : answer instanceof Uint8Array
          ? new Uint8Array(answer)
          : undefined;
    if (!part || part.byteLength === 0 || offset + part.byteLength > size)
      throw new Error("The dropped file could not be read");
    parts.push(part);
    offset += part.byteLength;
  }
  return new File(parts, name);
}

export function releaseDrop(drop: string): void {
  invoke("window_drop_release", { drop }).catch(() => undefined);
}
