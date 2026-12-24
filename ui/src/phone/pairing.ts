import type { Carrier } from "../ipc/carriers";
import { CoreClient, type EarlyReads } from "../ipc/client";
import { irohCarrier, type RemoteCore } from "../ipc/iroh";
import { base64, fromBase64 } from "../ipc/wire";
import type { Wire } from "../ipc/wire.generated";

const keyStorage = "ade.remote.phone-key.v1";
const targetStorage = "ade.remote.core.v1";
const welcomeStorage = "ade.remote.welcome.v1";

export type PairingLink = {
  core: RemoteCore;
  secret: string | null;
};

export type SavedCore = {
  core: RemoteCore;
  paired: boolean;
  /** The build this phone was last live with on that core. */
  build?: string;
};

export class PhoneStorageError extends Error {}

function localRelay(hostname: string): boolean {
  return ["localhost", "127.0.0.1", "[::1]"].includes(hostname);
}

function coreFromLink(endpoint: string, relay: string): RemoteCore | null {
  if (!/^[a-f0-9]{64}$/i.test(endpoint)) return null;
  if (
    !/^https?:\/\/(?:[a-z0-9-]+(?:\.[a-z0-9-]+)*|\[::1\])(?::[0-9]+)?$/i.test(
      relay,
    )
  )
    return null;
  const url = new URL(relay);
  if (
    url.protocol !== "https:" &&
    !(localRelay(url.hostname) && localRelay(location.hostname))
  )
    return null;
  return { endpoint: endpoint.toLowerCase(), relay: url.origin };
}

function readLink(link: URL): PairingLink | null {
  if (link.origin !== location.origin || link.username || link.password)
    return null;
  const fields = new URLSearchParams(link.hash.slice(1));
  for (const key of ["v", "n", "r", "c"])
    if (fields.getAll(key).length > 1) return null;
  if (fields.get("v") !== "1") return null;
  const core = coreFromLink(fields.get("n") ?? "", fields.get("r") ?? "");
  const secret = fields.get("c");
  if (!core || (secret !== null && !/^[A-Za-z0-9_-]{22,128}$/.test(secret)))
    return null;
  return { core, secret };
}

export function parseLink(value: string): PairingLink | null {
  try {
    return readLink(new URL(value));
  } catch {
    return null;
  }
}

export function takeFragment(): { link: PairingLink | null } | null {
  if (!location.hash) return null;
  const url = new URL(location.href);
  history.replaceState(history.state, "", location.pathname + location.search);
  return { link: parseLink(url.href) };
}

export function readCore(): SavedCore | null {
  try {
    const saved: unknown = JSON.parse(
      localStorage.getItem(targetStorage) ?? "null",
    );
    if (
      typeof saved !== "object" ||
      !saved ||
      !("endpoint" in saved) ||
      !("relay" in saved) ||
      !("paired" in saved) ||
      typeof saved.endpoint !== "string" ||
      typeof saved.relay !== "string"
    )
      return null;
    const core = coreFromLink(saved.endpoint, saved.relay);
    if (!core) return null;
    const build = "build" in saved ? saved.build : undefined;
    return {
      core,
      paired: saved.paired === true,
      ...(typeof build === "string" ? { build } : {}),
    };
  } catch {
    return null;
  }
}

export function saveCore(
  core: RemoteCore,
  paired: boolean,
  build?: string,
): void {
  try {
    localStorage.setItem(
      targetStorage,
      JSON.stringify({ ...core, paired, build }),
    );
  } catch {
    throw new PhoneStorageError();
  }
}

/** What is saved about `core`, if this phone is paired with it. */
export function pairedWith(core: RemoteCore): SavedCore | null {
  const saved = readCore();
  return saved?.paired &&
    saved.core.endpoint === core.endpoint &&
    saved.core.relay === core.relay
    ? saved
    : null;
}

/** Keeps the build whose app the next opening starts with. */
export function keepBuild(core: RemoteCore, build: string | undefined): void {
  // Another tab may have paired this phone with another core meanwhile.
  if (!pairedWith(core)) return;
  try {
    saveCore(core, true, build);
  } catch {
    // The next opening asks the core for its build first.
  }
}

/**
 * Keeps what the core said of itself and of this phone: no project, agent or
 * limit. The next page asks its first questions by it, behind its hello.
 */
export function keepWelcome(core: RemoteCore, welcome: Wire["welcome"]): void {
  // As in keepBuild.
  if (!pairedWith(core)) return;
  try {
    localStorage.setItem(
      welcomeStorage,
      JSON.stringify({ endpoint: core.endpoint, welcome }),
    );
  } catch {
    // The next page asks once it has its own welcome.
  }
}

/** Only an app of the build in it may use it: that build wrote it. */
export function readWelcome(core: RemoteCore): Wire["welcome"] | undefined {
  try {
    const kept = JSON.parse(localStorage.getItem(welcomeStorage) ?? "null") as {
      endpoint: string;
      welcome: Wire["welcome"];
    } | null;
    return kept?.endpoint === core.endpoint ? kept.welcome : undefined;
  } catch {
    return undefined;
  }
}

export function readKey(): Uint8Array | null {
  try {
    const encoded = localStorage.getItem(keyStorage);
    if (!encoded || encoded.length !== 44) return null;
    const key = fromBase64(encoded);
    return key.length === 32 ? key : null;
  } catch {
    return null;
  }
}

function phoneKey(): Uint8Array {
  const saved = readKey();
  if (saved) return saved;
  const key = crypto.getRandomValues(new Uint8Array(32));
  try {
    localStorage.setItem(keyStorage, base64(key));
  } catch {
    throw new PhoneStorageError();
  }
  return key;
}

export function remoteSession(
  carrier: Carrier,
  early?: EarlyReads,
): Promise<CoreClient> {
  return CoreClient.connect(carrier, { scheme: "remote-session" }, early);
}

export async function pairPhone(
  core: RemoteCore,
  args: { name: string } & ({ secret: string } | { code: string }),
): Promise<Uint8Array> {
  const key = phoneKey();
  const client = await CoreClient.connect(irohCarrier(core, key), {
    scheme: "remote-pairing",
  });
  let timeout: ReturnType<typeof setTimeout> | undefined;
  try {
    const deadline = new Promise<never>((_, reject) => {
      timeout = setTimeout(
        () => reject(new Error("Pairing timed out")),
        15_000,
      );
    });
    await Promise.race([client.request("remote.pair", args), deadline]);
    saveCore(core, true);
    return key;
  } finally {
    clearTimeout(timeout);
    client.close();
  }
}
