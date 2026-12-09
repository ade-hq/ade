import { describe, expect, it, vi } from "vitest";
import type { CarrierHandlers } from "../ipc/carriers";
import { CoreClient } from "../ipc/client";
import { fixtureWelcome } from "../ipc/fake/core";
import { checkDevice, lanStart } from "./lan";

/**
 * The LAN listener's side of one `hello` with a device token: a welcome, or
 * the `bye` it sends a revoked or unknown token. A carrier, not a mock of the
 * client: the real client reads the frames.
 */
function core(answer: "welcome" | "unauthenticated" | "capability_revoked") {
  const closed = vi.fn();
  const connect = () => {
    let handlers: CarrierHandlers | undefined;
    return CoreClient.connect({
      open: async (opened) => {
        handlers = opened;
      },
      close: closed,
      send: async () => {
        handlers?.frame(
          JSON.stringify(
            answer === "welcome"
              ? fixtureWelcome
              : {
                  t: "bye",
                  code: answer,
                  message: "Refused",
                  reconnect_after_ms: null,
                },
          ),
        );
      },
    });
  };
  return { connect, closed };
}

const check =
  (connect: () => Promise<CoreClient>) =>
  (token: string): ReturnType<typeof checkDevice> =>
    checkDevice(token, connect);

describe("the first view of a page the LAN listener served", () => {
  it("is pairing without a token, and asks the core nothing", async () => {
    const asked = vi.fn(check(core("welcome").connect));
    expect(await lanStart(null, asked)).toBe("pairing");
    expect(asked).not.toHaveBeenCalled();
  });

  it("is the interface once the core accepts the token, whose check connection closes", async () => {
    const accepting = core("welcome");
    expect(await lanStart("token", check(accepting.connect))).toBe("app");
    expect(accepting.closed).toHaveBeenCalledOnce();
  });

  it("is pairing with the reason when the core refuses the token", async () => {
    for (const code of ["capability_revoked", "unauthenticated"] as const)
      expect(await lanStart("token", check(core(code).connect))).toBe(
        "revoked",
      );
  });

  it("keeps the token and shows nothing else while the core cannot be reached", async () => {
    const unreachable = () =>
      CoreClient.connect({
        open: () => Promise.reject(new Error("connection refused")),
        close: () => undefined,
        send: async () => undefined,
      });
    expect(await lanStart("token", check(unreachable))).toBe("unreachable");
  });
});
