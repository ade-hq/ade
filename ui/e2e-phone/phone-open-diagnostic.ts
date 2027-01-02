import { mkdirSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import type { Page, TestInfo } from "@playwright/test";
import { decodeDataFrame } from "../src/ipc/wire";
import {
  phoneProbeEvent,
  phoneProbeSample,
  phoneReadyMarker,
} from "../src/terminal/phone-open-diagnostic";

type EventRecord = { at: number; stage: string } & Record<string, unknown>;
type BrowserProbe = { events: EventRecord[]; dropped: number };
type Stream = { ordinal: number; head?: number };

const eventLimit = 512;

function socketTrace(page: Page) {
  const events: EventRecord[] = [];
  let dropped = 0;
  let socketCount = 0;
  let streamCount = 0;
  page.on("websocket", (socket) => {
    if (new URL(socket.url()).pathname !== "/core") return;
    const connection = ++socketCount;
    const requests = new Map<number, string>();
    const streams = new Map<number, Stream>();

    function record(stage: string, detail: object = {}) {
      if (events.length === eventLimit) {
        dropped++;
        return;
      }
      events.push({
        at: performance.timeOrigin + performance.now(),
        stage,
        connection,
        ...detail,
      });
    }

    function stream(wire: number | undefined): Stream | undefined {
      if (wire === undefined) return undefined;
      const known = streams.get(wire);
      if (known) return known;
      const next = { ordinal: ++streamCount };
      streams.set(wire, next);
      return next;
    }

    function receive(payload: Buffer | string) {
      if (typeof payload !== "string") {
        try {
          const frame = decodeDataFrame(payload, 65_552);
          const tracked = stream(frame.stream);
          const end = frame.seq + frame.bytes.length;
          const replayBytes =
            frame.kind === "output" && tracked?.head !== undefined
              ? Math.min(
                  frame.bytes.length,
                  Math.max(0, tracked.head - frame.seq),
                )
              : undefined;
          record(frame.kind, {
            stream: tracked?.ordinal,
            seq: frame.seq,
            end: frame.kind === "output" ? end : undefined,
            bytes: frame.bytes.length,
            replayBytes,
            last: frame.last,
            marker: Buffer.from(frame.bytes).includes(phoneReadyMarker),
          });
        } catch {
          record("binary-frame-invalid");
        }
        return;
      }

      const frame = JSON.parse(payload) as {
        t: string;
        name?: string;
        id?: number;
        ok?: boolean;
        stream?: number;
        result?: {
          stream?: number;
          seq_head?: number;
          mode_used?: "snapshot" | "replay";
          size?: { cols: number; rows: number };
        };
        data?: {
          seq?: number;
          snap?: number;
          cols?: number;
          rows?: number;
          bytes?: number;
        };
      };
      if (frame.t === "res" && frame.id !== undefined) {
        const op = requests.get(frame.id);
        if (!op) return;
        requests.delete(frame.id);
        const tracked = stream(frame.result?.stream);
        if (tracked) tracked.head = frame.result?.seq_head;
        const mode = frame.result?.mode_used;
        record(`${op}-reply`, {
          ok: frame.ok,
          stream: tracked?.ordinal,
          head: tracked?.head,
          mode: mode === "snapshot" || mode === "replay" ? mode : undefined,
          cols: frame.result?.size?.cols,
          rows: frame.result?.size?.rows,
        });
      } else if (
        frame.t === "evt" &&
        frame.name &&
        [
          "stream.snapshot",
          "stream.resized",
          "stream.resync",
          "stream.generation",
          "stream.ended",
        ].includes(frame.name)
      ) {
        record(frame.name, {
          stream: stream(frame.stream)?.ordinal,
          seq: frame.data?.seq,
          snap: frame.data?.snap,
          cols: frame.data?.cols,
          rows: frame.data?.rows,
          bytes: frame.data?.bytes,
        });
      }
    }

    record("socket-open");
    socket.on("close", () => record("socket-close"));
    socket.on("framereceived", ({ payload }) => receive(payload));
    socket.on("framesent", ({ payload }) => {
      if (typeof payload !== "string") return;
      const frame = JSON.parse(payload) as {
        t: string;
        id?: number;
        op?: string;
        args?: {
          stream?: number;
          seq?: number;
          snap?: number;
          cols?: number;
          rows?: number;
          resume?: { seq: number };
        };
      };
      if (
        !frame.op ||
        ![
          "terminal.attach",
          "terminal.detach",
          "terminal.resize",
          "stream.ack",
        ].includes(frame.op)
      )
        return;
      if (frame.t === "req" && frame.id !== undefined)
        requests.set(frame.id, frame.op);
      record(frame.op, {
        stream: stream(frame.args?.stream)?.ordinal,
        seq: frame.args?.seq,
        snap: frame.args?.snap,
        cols: frame.args?.cols,
        rows: frame.args?.rows,
        from: frame.args?.resume?.seq,
      });
    });
  });
  return () => ({ events, dropped });
}

export async function observePhoneOpen(page: Page, info: TestInfo) {
  const started = performance.now();
  const wire = socketTrace(page);
  await page.addInitScript(
    ({ name, limit }) => {
      const probe: BrowserProbe = { events: [], dropped: 0 };
      Object.defineProperty(window, "ade1263PhoneProbe", { value: probe });
      document.addEventListener(name, (event) => {
        if (probe.events.length === limit) {
          probe.dropped++;
          return;
        }
        if (event instanceof CustomEvent) {
          probe.events.push({
            ...(event.detail as EventRecord),
            at: performance.timeOrigin + performance.now(),
          });
        }
      });
    },
    { name: phoneProbeEvent, limit: eventLimit },
  );

  const sample = () =>
    page.evaluate((name) => {
      document.dispatchEvent(new Event(name));
      return Reflect.get(window, "ade1263PhoneProbe") as
        BrowserProbe | undefined;
    }, phoneProbeSample);

  function save(name: string, browser: BrowserProbe | undefined) {
    const path = info.outputPath(`${name}.json`);
    mkdirSync(dirname(path), { recursive: true });
    const network = wire();
    const timeline = [...network.events, ...(browser?.events ?? [])].sort(
      (a, b) => a.at - b.at,
    );
    writeFileSync(
      path,
      JSON.stringify(
        {
          round: info.repeatEachIndex + 1,
          dropped: { wire: network.dropped, browser: browser?.dropped },
          timeline,
        },
        null,
        2,
      ),
    );
  }

  return async (outcome: "passed" | "blank-tree" | "other-failure") => {
    const original = await sample();
    save(outcome, original);
    if (outcome !== "blank-tree") return;

    // Capture the original page without scrolling. Reveal only after this failure is recorded.
    const deadline = Math.min(
      started + info.timeout - 250,
      performance.now() + 2_000,
    );
    const remaining = () =>
      Math.max(1, Math.floor(deadline - performance.now()));
    await page.screenshot({
      path: info.outputPath("blank-tree.png"),
      timeout: remaining(),
    });
    if (deadline <= performance.now()) return;
    const screen = page.locator(
      ".project-terminals .terminal-screen .xterm-screen",
    );
    await screen.evaluate(
      (element) =>
        element.scrollIntoView({ block: "start", behavior: "instant" }),
      undefined,
      { timeout: remaining() },
    );
    try {
      await page.waitForFunction(
        (marker) => {
          const terminal = document.querySelector(
            ".project-terminals .terminal-screen",
          );
          const tree = terminal?.querySelector(".xterm-accessibility-tree");
          return tree?.textContent?.includes(marker);
        },
        phoneReadyMarker,
        { timeout: Math.max(1, remaining() - 350) },
      );
    } finally {
      save("after-reveal", await sample());
      if (deadline > performance.now()) {
        await page.screenshot({
          path: info.outputPath("after-reveal.png"),
          timeout: remaining(),
        });
      }
    }
  };
}
