import { createSignal } from "solid-js";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type { Speech_job } from "../ipc/wire.generated";

type Phase =
  "preparing" | "playing" | "done" | "stopped" | "failed" | "missing";
type Run = {
  client: CoreClient;
  key: string;
  context: AudioContext;
  nextRequest: AbortController;
  job?: Speech_job;
  source?: AudioBufferSourceNode;
  buffer?: Uint8Array<ArrayBuffer>;
  filled: number;
  offset: number;
  decoding: boolean;
  queued?: AudioBuffer;
  done: boolean;
  dispose?: () => void;
};

let current: Run | undefined;
const [status, setStatus] = createSignal<{
  key: string;
  phase: Phase;
  bytes?: number;
}>();
const [speed, setSpeed] = createSignal(1);

function finish(run: Run, phase: Phase, bytes?: number, background = true) {
  if (current !== run) return;
  current = undefined;
  run.nextRequest.abort();
  run.dispose?.();
  run.source?.stop();
  run.buffer = undefined;
  run.queued = undefined;
  void run.context.close().catch(() => undefined);
  if (run.job) {
    void run.client
      .request("speech.stop", { job_id: run.job.job_id }, undefined, {
        background,
      })
      .catch(() => undefined);
  }
  setStatus({ key: run.key, phase, bytes });
}

function settle(run: Run) {
  if (current !== run || run.source) return;
  if (run.queued) {
    const source = run.context.createBufferSource();
    source.buffer = run.queued;
    source.playbackRate.value = speed();
    source.connect(run.context.destination);
    run.queued = undefined;
    run.source = source;
    source.onended = () => {
      source.disconnect();
      run.source = undefined;
      settle(run);
    };
    source.start();
    setStatus({ key: run.key, phase: "playing" });
    // Keep only the sentence playing and at most one sentence ahead of it.
    if (!run.done) next(run);
  } else if (run.done && !run.decoding && !run.buffer) {
    finish(run, "done");
  } else {
    setStatus({ key: run.key, phase: "preparing" });
  }
}

function next(run: Run) {
  if (run.job) {
    void run.client
      .request("speech.next", { job_id: run.job.job_id }, undefined, {
        background: true,
        signal: run.nextRequest.signal,
      })
      .catch(() => finish(run, "failed"));
  }
}

async function play(
  client: CoreClient,
  key: string,
  args: Args<"speech.speak">,
) {
  if (current) finish(current, "stopped", undefined, false);
  let context: AudioContext;
  try {
    context = new AudioContext();
  } catch {
    setStatus({ key, phase: "failed" });
    return;
  }
  const run: Run = {
    client,
    key,
    context,
    nextRequest: new AbortController(),
    filled: 0,
    offset: 0,
    decoding: false,
    done: false,
  };
  current = run;
  setStatus({ key, phase: "preparing" });
  try {
    // Invoke from the Listen click so phone browsers can unlock playback.
    await context.resume();
    if (current !== run) return;
    const job = await client.request("speech.speak", args);
    if (current !== run) {
      void client
        .request("speech.stop", { job_id: job.job_id }, undefined, {
          background: true,
        })
        .catch(() => undefined);
      return;
    }
    run.job = job;
    const offEvent = client.onEvent((event) => {
      if (
        event.name !== "speech.job" ||
        event.stream !== job.stream_id ||
        event.data?.job_id !== job.job_id
      )
        return;
      switch (event.data.state) {
        case "streaming":
          if (run.buffer || run.decoding || run.queued) {
            finish(run, "failed");
            return;
          }
          run.buffer = new Uint8Array(event.data.bytes);
          run.filled = 0;
          break;
        case "done":
          run.done = true;
          settle(run);
          break;
        case "failed":
          finish(run, "failed");
          break;
        case "cancelled":
          finish(run, "stopped");
          break;
      }
    });
    const offData = client.onData((frame) => {
      if (frame.stream !== job.stream_id) return;
      const target = run.buffer;
      if (
        !target ||
        frame.kind !== "output" ||
        frame.seq !== run.offset ||
        run.filled + frame.bytes.length > target.length
      ) {
        finish(run, "failed");
        return;
      }
      target.set(frame.bytes, run.filled);
      run.filled += frame.bytes.length;
      run.offset += frame.bytes.length;
      if (run.filled !== target.length) return;
      run.buffer = undefined;
      run.decoding = true;
      void context
        .decodeAudioData(target.buffer)
        .then((audio) => {
          if (current !== run) return;
          run.decoding = false;
          run.queued = audio;
          settle(run);
        })
        .catch(() => finish(run, "failed"));
    });
    const offClose = client.onClose(() => finish(run, "stopped"));
    run.dispose = () => {
      offEvent();
      offData();
      offClose();
    };
    if (current === run) next(run);
    else run.dispose();
  } catch (error) {
    const details =
      error instanceof CoreError ? error.payload.details : undefined;
    if (details?.reason === "voice_not_installed") {
      finish(
        run,
        "missing",
        typeof details.download_bytes === "number"
          ? details.download_bytes
          : undefined,
      );
    } else {
      finish(run, "failed");
    }
  }
}

export const speechPlayer = {
  play,
  status,
  speed,
  changeSpeed(value: number) {
    setSpeed(value);
    if (current?.source) current.source.playbackRate.value = value;
  },
  stop(key: string) {
    if (current?.key === key) finish(current, "stopped", undefined, false);
  },
};
