// The whole input of a request the status carries only the start of, read from
// the core in parts (adapters.md 13.6).
import { CoreError } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type { AnswerDraft } from "./agent-question";
import { byteLength } from "./approval-input";

type InputPart = NonNullable<Result<"dialogue.turn">["input_part"]>;
export type ReadPart = (offset: number) => Promise<InputPart | undefined>;

/** What has come so far; `next` is null once all of it is here. */
export type Loaded = { text: string; next: number | null };
export const nothingLoaded: Loaded = { text: "", next: 0 };

/**
 * Reads on from what is `loaded`. "left" means that the page no longer shows
 * the request, "ended" that the core no longer asks it.
 */
export async function loadWhole(
  read: ReadPart,
  requestId: string,
  bytes: number,
  loaded: Loaded,
  shown: () => boolean,
  onPart: (loaded: Loaded) => void,
): Promise<"whole" | "ended" | "failed" | "left"> {
  let { text, next } = loaded;
  while (next !== null) {
    let part: InputPart | undefined;
    try {
      part = await read(next);
    } catch (cause) {
      if (!shown()) return "left";
      const ended =
        cause instanceof CoreError &&
        cause.payload.details.reason === "approval_changed";
      return ended ? "ended" : "failed";
    }
    if (!shown()) return "left";
    if (part?.request_id !== requestId || part.offset !== next) return "failed";
    text += part.text;
    next = part.next;
    if (next === null && byteLength(text) !== bytes) {
      onPart(nothingLoaded);
      return "failed";
    }
    onPart({ text, next });
  }
  return "whole";
}

/** What a request's card keeps while it is off the page. */
export type KeptRequest = {
  loaded: Loaded;
  opened: boolean;
  answers: readonly AnswerDraft[] | null;
};

// A folded row or one failed read of the status takes the card off the page;
// neither may cost the person the text they loaded or the answer they typed.
const kept = new Map<string, KeptRequest>();
const KEPT_REQUESTS = 16;

const holdsAnswer = ({ answers }: KeptRequest) =>
  answers?.some(
    ({ choices, ownChosen, own }) => choices.length > 0 || ownChosen || own,
  ) ?? false;

export const keptRequest = (requestId: string): KeptRequest =>
  kept.get(requestId) ?? {
    loaded: nothingLoaded,
    opened: false,
    answers: null,
  };

export function keepRequest(requestId: string, patch: Partial<KeptRequest>) {
  const next = { ...keptRequest(requestId), ...patch };
  kept.delete(requestId);
  kept.set(requestId, next);
  if (kept.size <= KEPT_REQUESTS) return;
  // A text can be loaded again, an answer only typed again.
  const entries = [...kept];
  const [out] = entries.find(([, entry]) => !holdsAnswer(entry)) ?? entries[0]!;
  kept.delete(out);
}
