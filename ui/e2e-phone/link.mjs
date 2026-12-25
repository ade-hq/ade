// ADE-676: the way from the phone to the local relay, which a test can slow down
// and cut. The core keeps its own way to the relay.
import { once } from "node:events";
import { connect, createServer } from "node:net";

/**
 * Passes chunks on in their order, each after half a round trip. The first one
 * of a connection to the relay waits two whole round trips more, which TCP and
 * TLS 1.3 take on a real network before a request can leave.
 */
function pass(from, to, pair, oneWay, extra) {
  const queue = [];
  const opened = performance.now();
  let timer;
  const drain = () => {
    timer = undefined;
    while (queue.length > 0 && queue[0].due <= performance.now()) {
      const { chunk } = queue.shift();
      if (pair.silent || to.destroyed) continue;
      if (chunk === null) to.end();
      else to.write(chunk);
    }
    if (queue.length > 0)
      timer = setTimeout(
        drain,
        Math.max(0, Math.ceil(queue[0].due - performance.now())),
      );
  };
  const put = (chunk) => {
    const due = Math.max(performance.now(), opened + extra) + oneWay;
    queue.push({ chunk, due });
    timer ??= setTimeout(
      drain,
      Math.max(0, Math.ceil(due - performance.now())),
    );
  };
  from.on("data", put);
  from.on("close", () => put(null));
  from.on("error", () => undefined);
}

export async function startLink(relay) {
  const { hostname, port } = new URL(relay);
  const pairs = new Set();
  let roundTrip = 0;
  const server = createServer({ noDelay: true }, (near) => {
    const far = connect({ host: hostname, port: Number(port), noDelay: true });
    const pair = { near, far, silent: false };
    pairs.add(pair);
    far.on("close", () => pairs.delete(pair));
    pass(near, far, pair, roundTrip / 2, roundTrip * 2);
    pass(far, near, pair, roundTrip / 2, 0);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return {
    origin: `http://127.0.0.1:${server.address().port}`,
    /** For the connections opened from now on. */
    setRoundTrip(ms) {
      if (!(ms >= 0 && ms <= 2_000)) throw new Error("Invalid round trip");
      roundTrip = ms;
    },
    /**
     * Cuts the connections open now; new ones pass. `silent`: neither end hears
     * of it, as when a network drops the phone's address. `closed`: both do.
     */
    cut(how) {
      // The probe: closes what is open now, just after the page is seen again.
      if (how === "later") {
        const now = [...pairs];
        setTimeout(() => {
          for (const pair of now) {
            pair.silent = true;
            pair.near.destroy();
            pair.far.destroy();
          }
        }, 40);
        return;
      }
      if (how !== "silent" && how !== "closed")
        throw new Error("Unknown way to cut the link");
      for (const pair of pairs) {
        pair.silent = true;
        if (how === "closed") {
          pair.near.destroy();
          pair.far.destroy();
        }
      }
    },
    close() {
      for (const { near, far } of pairs) {
        near.destroy();
        far.destroy();
      }
      server.close();
    },
  };
}
