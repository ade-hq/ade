import type { Carrier, CarrierHandlers } from "../carriers";
import {
  encodeDataFrame,
  fromBase64,
  utf8,
  type Args,
  type ClientFrame,
  type Result,
  type ServerFrame,
} from "../wire";
import type { Common_Terminal, Wire } from "../wire.generated";
import { live, prompt, startup } from "./fixture";

const epoch = "01a254bc-f780-7000-8000-5eed00000000";
export const fixtureTerminalId = "01a254bc-f780-7006-8006-5eed00000006";
const at = "2026-12-08T08:20:00.000Z";
export const fixtureWelcome: Wire["welcome"] = {
  t: "welcome",
  protocol: 1,
  core: {
    version: "0.1.0",
    instance_id: epoch,
    boot: "demo",
    state: "ready",
    started_at: at,
  },
  features: [],
  limits: {
    max_frame_bytes: 4_194_304,
    max_inflight: 64,
    max_input_bytes: 65_536,
    input_queue_bytes: 1_048_576,
    max_snapshot_bytes: 2_097_152,
    journal_events: 10_000,
    journal_ms: 600_000,
    max_sub_pending: 2_000,
    max_outbound_bytes: 16_777_216,
    hello_timeout_ms: 5_000,
  },
  principal: { kind: "owner", via: "peer" },
  grants: [{ ops: ["*"], scope: { kind: "all" } }],
};

type Stream = {
  id: number;
  mode: "control" | "view";
  window: number;
  snap: number;
  sent: number;
  acked: number;
  mark: number;
};

type TerminalUpdate = { ev: number; terminal: Common_Terminal };

/**
 * In-page conformance fake. It exercises the same serialized frames as IPC.
 * With a `transcript`, the session starts empty and the transcript is written
 * once the first view sets its size, as a full-screen program redraws on a
 * resize (the rendering sample of ADE-280).
 */
export function fixtureCore(options: { transcript?: string } = {}): Carrier {
  let handlers: CarrierHandlers | undefined;
  let pending = options.transcript;
  let output = utf8.encode(pending === undefined ? startup + live : "");
  const firstCut = pending === undefined ? utf8.encode(startup).length : 0;
  let initial = true;
  let size = { cols: 32, rows: 14 };
  let streamId = 0;
  const streams = new Map<number, Stream>();
  const marks: (Wire["size"] & { seq: number })[] = [];
  const decoder = new TextDecoder();
  let line = "";
  let subId = 0;
  let ev = 0;
  const subscriptions = new Set<number>();
  const journal: TerminalUpdate[] = [];

  function terminal(): Common_Terminal {
    return {
      id: fixtureTerminalId,
      project_id: null,
      worktree_id: null,
      cwd: "/demo",
      shell: { program: "/bin/sh", args: [] },
      title: "demo",
      title_user: null,
      title_program: null,
      size,
      state: "running",
      generation: 1,
      process: {
        pid: 41237,
        started: "8812345",
        boot: fixtureWelcome.core.boot,
      },
      exit: null,
      survivors: "none",
      output_epoch: epoch,
      seq_head: output.length,
      attached: streams.size,
      position: 0,
      created_at: at,
    };
  }

  function frame(message: ServerFrame) {
    handlers?.frame(JSON.stringify(message));
  }
  function response(id: number, result: object) {
    frame({ t: "res", id, ok: true, ev, result });
  }
  function error(
    id: number,
    code: Wire["errorCode"],
    details: Wire["error"]["details"] = {},
  ) {
    frame({
      t: "res",
      id,
      ok: false,
      ev,
      error: {
        code,
        message: code,
        retryable: code === "input_busy",
        admitted: false,
        details,
      },
    });
  }

  function sendUpdate(sub: number, update: TerminalUpdate) {
    frame({
      t: "evt",
      sub,
      ev: update.ev,
      name: "terminal.updated",
      data: { terminal: update.terminal },
    });
  }

  function updated() {
    const update = { ev: ++ev, terminal: terminal() };
    journal.push(update);
    if (journal.length > fixtureWelcome.limits.journal_events) journal.shift();
    for (const sub of subscriptions) sendUpdate(sub, update);
  }

  function pump(stream: Stream) {
    while (stream.sent < output.length || stream.mark < marks.length) {
      const next = marks[stream.mark];
      if (next && next.seq === stream.sent) {
        stream.mark++;
        frame({
          t: "evt",
          stream: stream.id,
          name: "stream.resized",
          data: next,
        });
        continue;
      }
      const credit = stream.window - (stream.sent - stream.acked);
      const end = Math.min(
        output.length,
        next?.seq ?? output.length,
        stream.sent + credit,
        stream.sent + 8192,
      );
      if (end <= stream.sent) return;
      const seq = stream.sent;
      stream.sent = end;
      handlers?.frame(
        encodeDataFrame({
          kind: "output",
          stream: stream.id,
          seq,
          last: false,
          bytes: output.subarray(seq, end),
        }),
      );
    }
  }

  function attach(id: number, args: Args<"terminal.attach">) {
    if (args.terminal_id !== fixtureTerminalId) {
      error(id, "not_found", { kind: "terminal", id: args.terminal_id });
      return;
    }
    const resume = args.resume;
    const replay = resume?.epoch === epoch && resume.seq <= output.length;
    const seq = replay ? resume.seq : initial ? firstCut : output.length;
    initial = false;
    const stream: Stream = {
      id: ++streamId,
      mode: args.mode ?? "control",
      window: args.window_bytes ?? 1_048_576,
      snap: replay ? 0 : 1,
      sent: seq,
      acked: seq,
      mark: marks.length,
    };
    if (replay) {
      const mark = marks.findIndex((entry) => entry.seq >= seq);
      if (mark >= 0) stream.mark = mark;
    }
    streams.set(stream.id, stream);
    updated();
    const result: Result<"terminal.attach"> = {
      stream: stream.id,
      mode: stream.mode,
      mode_used: replay ? "replay" : "snapshot",
      generation: 1,
      state: "running",
      size,
      output_epoch: epoch,
      seq_head: output.length,
    };
    response(id, result);
    if (!replay) {
      frame({
        t: "evt",
        stream: stream.id,
        name: "stream.snapshot",
        data: {
          snap: 1,
          seq,
          generation: 1,
          ...size,
          encoding: "vt-replay-1",
          bytes: seq,
        },
      });
      for (let start = 0; start < seq; start += 8192) {
        const end = Math.min(seq, start + 8192);
        handlers?.frame(
          encodeDataFrame({
            kind: "snapshot",
            stream: stream.id,
            seq,
            last: end === seq,
            bytes: output.subarray(start, end),
          }),
        );
      }
    }
    pump(stream);
  }

  function echo(bytes: Uint8Array) {
    let text = "";
    for (const ch of decoder.decode(bytes, { stream: true })) {
      if (ch === "\r" || ch === "\n") {
        text += `\r\n${line ? "Вы ввели: " + line + "\r\n" : ""}${prompt}`;
        line = "";
      } else if (ch === "\x7f") {
        if (line) {
          line = [...line].slice(0, -1).join("");
          text += "\b \b";
        }
      } else if (ch >= " " && line.length < 120) {
        line += ch;
        text += ch;
      }
    }
    append(text);
  }

  function append(text: string) {
    const chunk = utf8.encode(text);
    const updated = new Uint8Array(output.length + chunk.length);
    updated.set(output);
    updated.set(chunk, output.length);
    output = updated;
  }

  return {
    async open(callbacks) {
      handlers = callbacks;
    },
    close() {
      handlers = undefined;
      streams.clear();
      subscriptions.clear();
    },
    async send(text) {
      const msg = JSON.parse(text) as ClientFrame;
      if (msg.t === "hello") {
        frame(fixtureWelcome);
        return;
      }
      if (msg.t === "ntf") {
        const { stream, seq, snap } = msg.args;
        const target = streams.get(stream);
        if (
          target &&
          snap === target.snap &&
          seq <= target.sent &&
          seq > target.acked
        ) {
          target.acked = seq;
          pump(target);
        }
        return;
      }
      const { id, op } = msg;
      switch (op) {
        case "events.subscribe": {
          const { snapshot, topics, cursor } =
            msg.args as Args<"events.subscribe">;
          if (
            cursor &&
            (cursor.epoch !== epoch ||
              cursor.ev < ev - journal.length ||
              cursor.ev > ev)
          ) {
            error(id, "cursor_expired");
            return;
          }
          const sub = ++subId;
          const wantsTerminals = topics.includes("terminals");
          if (wantsTerminals) subscriptions.add(sub);
          response(id, {
            sub,
            cursor: cursor ?? { epoch, ev },
            ...(snapshot
              ? {
                  snapshot: {
                    terminals: wantsTerminals ? [terminal()] : [],
                  },
                }
              : {}),
          });
          if (cursor && wantsTerminals) {
            for (const update of journal) {
              if (update.ev > cursor.ev) sendUpdate(sub, update);
            }
          }
          return;
        }
        case "events.unsubscribe": {
          const { sub } = msg.args as Args<"events.unsubscribe">;
          subscriptions.delete(sub);
          response(id, { sub });
          return;
        }
        case "terminal.list":
          response(id, { terminals: [terminal()] });
          return;
        case "terminal.attach":
          attach(id, msg.args as Args<"terminal.attach">);
          return;
        case "terminal.detach": {
          const { stream } = msg.args as Args<"terminal.detach">;
          if (!streams.delete(stream)) {
            error(id, "stream_not_found", { stream });
            return;
          }
          updated();
          response(id, { stream });
          return;
        }
        case "terminal.input":
        case "terminal.resize": {
          const args = msg.args as
            Args<"terminal.input"> | Args<"terminal.resize">;
          const stream = streams.get(args.stream);
          if (!stream) {
            error(id, "stream_not_found", { stream: args.stream });
            return;
          }
          if (stream.mode !== "control") {
            error(id, "stream_view_only", { stream: args.stream });
            return;
          }
          if (args.expect_generation !== 1) {
            error(id, "generation_mismatch", { current: 1 });
            return;
          }
          if ("data" in args) {
            const bytes = fromBase64(args.data);
            if (
              output.length + bytes.length * 4 >
              fixtureWelcome.limits.max_snapshot_bytes
            ) {
              error(id, "input_busy", {
                queued_bytes: fixtureWelcome.limits.input_queue_bytes,
                limit: fixtureWelcome.limits.input_queue_bytes,
              });
              return;
            }
            echo(bytes);
            for (const target of streams.values()) pump(target);
            response(id, { written: bytes.length });
          } else {
            size = { cols: args.cols, rows: args.rows };
            marks.push({ seq: output.length, ...size });
            if (pending !== undefined) {
              append(pending);
              pending = undefined;
            }
            for (const target of streams.values()) pump(target);
            updated();
            response(id, { size });
          }
          return;
        }
        default:
          error(id, "unknown_op", { op });
      }
    },
  };
}
