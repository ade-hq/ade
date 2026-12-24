// ADE-658, a probe: the local relay behind a link with a named round trip.
// Each chunk waits half of it in each direction, in order. A connection's first
// chunk to the relay waits two whole round trips more, which TCP and TLS 1.3
// take on a real network before a request can leave. Bandwidth, loss, the name
// lookup and the way from the relay to the core are not in it.
import { once } from "node:events";
import { connect, createServer } from "node:net";

function delayed(from, to, oneWay, extra) {
  const queue = [];
  const opened = performance.now();
  let timer;
  const drain = () => {
    timer = undefined;
    while (queue.length > 0 && queue[0].due <= performance.now()) {
      const { chunk } = queue.shift();
      if (chunk === null) to.end();
      else if (!to.destroyed) to.write(chunk);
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
    timer ??= setTimeout(drain, Math.ceil(due - performance.now()));
  };
  from.on("data", put);
  from.on("close", () => put(null));
  from.on("error", () => undefined);
}

export async function startSlowLink(relay) {
  const { hostname, port } = new URL(relay);
  let roundTrip = 0;
  const server = createServer({ noDelay: true }, (near) => {
    const far = connect({ host: hostname, port: Number(port), noDelay: true });
    delayed(near, far, roundTrip / 2, roundTrip * 2);
    delayed(far, near, roundTrip / 2, 0);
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
    close: () => server.close(),
  };
}
