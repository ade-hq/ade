import { connect } from "node:net";

const variables = [
  "XDG_CONFIG_HOME",
  "XDG_DATA_HOME",
  "XDG_CACHE_HOME",
  "XDG_STATE_HOME",
  "TMPDIR",
  "TMP",
  "TEMP",
];

// The person's own server opens its port only once its model is loaded, which takes minutes
// after a restart, and the client gives up on a refused connection after about 84 seconds. So
// each try after the first waits here until the address takes a connection, a minute at most.
const PROVIDER = "ade-local";
const HOLD = 60_000;
// The core stops the agent then; a wait never goes past it, also with no core left.
const LIMIT = 600_000;
const STEP = 2_000;
const NO_CONNECTION =
  /\b(ECONNREFUSED|ENOTFOUND|EAI_AGAIN|ENETUNREACH|EHOSTUNREACH|ENETDOWN|ETIMEDOUT|ConnectionRefused|FailedToOpenSocket)\b/;

// A server that answered, also with 429 or 503, and a connection that was lost in an answer
// are left to the client.
const failedConnect = (error) =>
  error?.type === "provider.transport" &&
  error.status === undefined &&
  !error.message.startsWith("Connection lost") &&
  NO_CONNECTION.test(error.message);

function address() {
  const content = JSON.parse(process.env.OPENCODE_CONFIG_CONTENT);
  const url = new URL(content.providers[PROVIDER].settings.baseURL);
  return {
    host: url.hostname.replace(/^\[|\]$/g, ""),
    port: Number(url.port || (url.protocol === "https:" ? 443 : 80)),
  };
}

const listens = (target) =>
  new Promise((answer) => {
    const socket = connect(target);
    const end = (connected) => {
      socket.destroy();
      answer(connected);
    };
    socket.setTimeout(STEP, () => end(false));
    socket.once("connect", () => end(true));
    socket.once("error", () => end(false));
  });

// Only the moment of the client's next question moves; its decision is never changed. A
// person's interrupt and the server's end drop the wait with the turn.
function holdRetries() {
  const outages = new Map();
  return async (event) => {
    try {
      if (event.model.providerID !== PROVIDER) return;
      if (!event.decision.retry || !failedConnect(event.error)) {
        outages.delete(event.sessionID);
        return;
      }
      const outage = outages.get(event.sessionID);
      // The first failed try goes on at once: the core starts its clock by it. A count that
      // went back is another turn.
      if (!outage || event.attempt <= outage.attempt) {
        outages.set(event.sessionID, {
          since: Date.now(),
          attempt: event.attempt,
        });
        return;
      }
      outage.attempt = event.attempt;
      const target = address();
      const until = Math.min(Date.now() + HOLD, outage.since + LIMIT);
      while (Date.now() < until) {
        if (await listens(target)) {
          outages.delete(event.sessionID);
          return;
        }
        await new Promise((next) => setTimeout(next, STEP));
      }
    } catch {
      // The client retries as it would without this.
    }
  };
}

export default {
  id: "ade-tool-environment",
  async setup(ctx) {
    await ctx.shell.hook("create.before", ({ env }) => {
      delete env.ADE_OPENCODE_LOCAL_KEY;
      delete env.OPENCODE_PASSWORD;
      delete env.OPENCODE_SERVER_PASSWORD;
      delete env.OPENCODE_SERVER_URL;
      for (const name of variables) {
        const saved = `ADE_OPENCODE_TOOL_${name}`;
        env[name] = process.env[saved] ?? "";
        delete env[saved];
      }
    });
    try {
      await ctx.session.hook("retry", holdRetries(), { providerID: PROVIDER });
    } catch {
      // A client without this hook keeps its own tries, and the tools their environment.
    }
  },
};
