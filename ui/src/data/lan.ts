// ADE in a browser on the home network (core-ipc.md 4.7): the core's LAN
// listener serves this interface with a marker in index.html, and the page
// talks to that core over `/core` with the device token it got at pairing.
import { webSocketCarrier } from "../ipc/carriers";
import { CoreBye, CoreClient } from "../ipc/client";

const tokenKey = "ade.lan.device.v1";
const leftKey = "ade.lan.left.v1";

/** Why the page shows pairing again instead of the projects. */
export type LeftReason = "revoked";

/** The core's LAN listener served this page (core-ipc.md 4.7). */
export function servedByCore(): boolean {
  return (
    document.querySelector('meta[name="ade-core"][content="lan"]') !== null
  );
}

/** The protocol's WebSocket on the listener that served the page. */
export function coreUrl(): URL {
  const url = new URL("/core", location.href);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  return url;
}

export function readDeviceToken(): string | null {
  try {
    return localStorage.getItem(tokenKey);
  } catch {
    return null;
  }
}

export function saveDeviceToken(token: string): void {
  localStorage.setItem(tokenKey, token);
  sessionStorage.removeItem(leftKey);
}

/** Why the last token stopped working, once; null when nothing happened. */
export function takeLeftReason(): LeftReason | null {
  try {
    const reason = sessionStorage.getItem(leftKey);
    sessionStorage.removeItem(leftKey);
    return reason === "revoked" ? reason : null;
  } catch {
    return null;
  }
}

/** The core no longer accepts this browser's token: it was revoked or is unknown. */
export function refusesToken(error: unknown): boolean {
  return (
    error instanceof CoreBye &&
    (error.frame.code === "unauthenticated" ||
      error.frame.code === "capability_revoked")
  );
}

/** Forgets the token and opens the pairing page with the reason. */
export function leave(reason: LeftReason): void {
  try {
    localStorage.removeItem(tokenKey);
    sessionStorage.setItem(leftKey, reason);
  } catch {
    // The reload below still shows pairing when the token is gone.
  }
  location.replace(new URL("/", location.href));
}

/**
 * Connects with the device token. A refused token, at connect or later on a
 * live connection, sends the browser back to pairing.
 */
export async function connectDevice(token: string): Promise<CoreClient> {
  try {
    const client = await sessionWith(token);
    client.onClose((error) => {
      if (refusesToken(error)) leave("revoked");
    });
    return client;
  } catch (error) {
    if (refusesToken(error)) leave("revoked");
    throw error;
  }
}

/** What the core answers this browser's token. */
export type DeviceCheck = "accepted" | "refused" | "unreachable";

function sessionWith(token: string): Promise<CoreClient> {
  return CoreClient.connect(webSocketCarrier(coreUrl()), {
    scheme: "phone-session",
    proof: token,
  });
}

/** Opens one connection with the token and closes it again. */
export async function checkDevice(
  token: string,
  connect: (token: string) => Promise<CoreClient> = sessionWith,
): Promise<DeviceCheck> {
  try {
    (await connect(token)).close();
    return "accepted";
  } catch (error) {
    return refusesToken(error) ? "refused" : "unreachable";
  }
}

/**
 * What a page the LAN listener served shows first. With a token, nothing of
 * the interface, a demo dataset included, before the core has accepted it: a
 * demo holds no connection, so a revoked token would otherwise keep opening it.
 */
export type LanStart = "pairing" | "revoked" | "unreachable" | "app";

export async function lanStart(
  token: string | null,
  check: (token: string) => Promise<DeviceCheck>,
): Promise<LanStart> {
  if (!token) return "pairing";
  const answer = await check(token);
  if (answer === "refused") return "revoked";
  return answer === "accepted" ? "app" : "unreachable";
}

/** Pairs this browser with a code shown in the desktop window; returns the token. */
export async function pair(code: string, name: string): Promise<string> {
  const client = await CoreClient.connect(webSocketCarrier(coreUrl()), {
    scheme: "phone-pairing",
  });
  try {
    const { token } = await client.request("device.pair", { code, name });
    return token;
  } finally {
    client.close();
  }
}

/** A name for this device the owner can keep or change. */
export function guessDeviceName(
  agent: string,
  names: { phone: string; tablet: string; computer: string },
): string {
  if (/iPad|Tablet/i.test(agent)) return names.tablet;
  if (/Mobi|Android|iPhone/i.test(agent)) return names.phone;
  return names.computer;
}
