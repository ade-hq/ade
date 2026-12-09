import { CoreClient } from "../client";
import type { CarrierHandlers, Incoming } from "../carriers";
import type { ClientFrame, ServerFrame } from "../wire";
import type { Wire } from "../wire.generated";
import { fixtureWelcome } from "./core";

export type Request = Extract<ClientFrame, { t: "req" }>;

export class CoreHarness {
  readonly requests: Request[] = [];
  readonly acks: Wire["ack"][] = [];
  onRequest?: (request: Request) => void;
  private handlers?: CarrierHandlers;

  connect(welcome: Wire["welcome"] = fixtureWelcome) {
    return CoreClient.connect({
      open: async (handlers) => {
        this.handlers = handlers;
      },
      close: () => {
        this.handlers = undefined;
      },
      send: async (text) => {
        const message = JSON.parse(text) as ClientFrame;
        if (message.t === "hello") this.frame(welcome);
        else if (message.t === "ntf") this.acks.push(message.args);
        else {
          this.requests.push(message);
          this.onRequest?.(message);
        }
      },
    });
  }

  disconnect() {
    this.handlers?.closed(new Error("Connection interrupted"));
  }
  emit(frame: Incoming) {
    this.handlers?.frame(frame);
  }
  frame(frame: ServerFrame) {
    this.emit(JSON.stringify(frame));
  }
  reply(request: Request, result: object, ev = 0) {
    this.frame({ t: "res", id: request.id, ev, ok: true, result });
  }
  refuse(request: Request, error: Wire["error"], ev = 0) {
    this.frame({ t: "res", id: request.id, ev, ok: false, error });
  }
}
