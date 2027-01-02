import { flush } from "solid-js";
import { expect, it, vi } from "vitest";
import { fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import { encodeDataFrame } from "../ipc/wire";
import { speechPlayer } from "./player";

it("resumes the same next sentence when the core has room again", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  const sources: { onended: (() => void) | null }[] = [];
  // Supply the browser audio API while keeping the real player and IPC client.
  vi.stubGlobal(
    "AudioContext",
    class {
      destination = {};
      resume = async () => undefined;
      close = async () => undefined;
      decodeAudioData = async () => ({});
      createBufferSource() {
        const source = {
          onended: null,
          playbackRate: { value: 1 },
          connect() {},
          disconnect() {},
          start() {},
          stop() {},
        };
        sources.push(source);
        return source;
      }
    },
  );
  const core = new CoreHarness();
  const client = await core.connect({
    ...fixtureWelcome,
    features: ["speech"],
  });
  const job = { job_id: "01a254bc-f780-7000-8000-830000000010", stream_id: 3 };
  const next = () => core.requests.filter(({ op }) => op === "speech.next");
  const sentence = (seq: number) => {
    core.frame({
      t: "evt",
      stream: job.stream_id,
      name: "speech.job",
      data: { job_id: job.job_id, state: "streaming", bytes: 1 },
    });
    core.emit(
      encodeDataFrame({
        kind: "output",
        stream: job.stream_id,
        seq,
        last: false,
        bytes: new Uint8Array([1]),
      }),
    );
  };
  core.onRequest = (request) => {
    if (request.op === "speech.speak") core.reply(request, job);
    if (request.op === "speech.stop") core.reply(request, {});
  };
  try {
    await speechPlayer.play(client, "preview", {
      preview: { voice: "supertonic-3-m1", language: "en" },
    });
    await vi.advanceTimersByTimeAsync(0);
    core.reply(next()[0]!, {});
    sentence(0);
    await vi.advanceTimersByTimeAsync(0);
    expect(sources).toHaveLength(1);
    expect(next()).toHaveLength(2);
    const second = next()[1]!;
    core.refuse(second, {
      code: "too_many_requests",
      message: "Too many requests",
      admitted: false,
      retryable: true,
      details: { limit: client.welcome.limits.max_inflight },
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(speechPlayer.status()?.phase).toBe("playing");
    sources[0]!.onended?.();
    flush();
    expect(speechPlayer.status()?.phase).toBe("preparing");
    expect(next()).toHaveLength(2);

    await vi.advanceTimersByTimeAsync(100);
    expect(next()).toHaveLength(3);
    const retried = next()[2]!;
    expect(retried.args).toEqual(second.args);
    core.reply(retried, {});
    sentence(1);
    core.frame({
      t: "evt",
      stream: job.stream_id,
      name: "speech.job",
      data: { job_id: job.job_id, state: "done" },
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(sources).toHaveLength(2);
    expect(speechPlayer.status()?.phase).toBe("playing");
    sources[1]!.onended?.();
    flush();
    expect(speechPlayer.status()?.phase).toBe("done");
  } finally {
    client.close();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});
