// How the page opens the app of the core it is paired with.
import type { HandoffCarrier } from "../ipc/carriers";
import { CoreSilent, type CoreClient } from "../ipc/client";
import type { PhoneApp } from "./loader";
import type { MountedPhone, PhoneOpening, PhoneTarget } from "./session";

export interface PhonePage {
  /** The build this page was last live with on this core. */
  kept: string | undefined;
  load(build: string | undefined): Promise<PhoneApp>;
  /** Loads and starts the connection's code. */
  loadConnection(): Promise<unknown>;
  /** The page's own connection. It only learns the build. */
  connect(): Promise<{ carrier: HandoffCarrier; client: CoreClient }>;
  /** Puts the app in the place of the page's own screen, or keeps that screen and throws. */
  show(
    app: PhoneApp,
    mount: (root: HTMLElement) => MountedPhone,
    build: string | undefined,
  ): void;
}

/**
 * The app of the kept build makes the only connection (ADE-677). False if the
 * page has to ask the core for its build after all: the kept build's folder is
 * gone, or its app is older than this way in or does not start.
 */
async function openKept(
  page: PhonePage,
  kept: string,
  target: PhoneTarget,
): Promise<boolean> {
  // Both use the same code, so the app must find it started already.
  const connection = page.loadConnection();
  connection.catch(() => undefined);
  let build: string | undefined = kept;
  // After an update the core names its new build, whose app gets the second round.
  for (let round = 0; round < 2 && build !== undefined; round++) {
    let app: PhoneApp | undefined;
    let opening: PhoneOpening | undefined;
    try {
      app = await page.load(build);
      await connection;
      opening = await app.openPhoneApp?.(build, target);
      if (opening?.state === "ready") {
        page.show(app, opening.mount, build);
        return true;
      }
    } catch {
      opening = undefined;
    }
    app?.removeStyle();
    if (opening?.state === "revoked") {
      target.revoked();
      return true;
    }
    if (opening?.state === "silent")
      throw new CoreSilent("Core welcome timed out");
    if (opening?.state !== "other-build") return false;
    build = opening.build;
  }
  return false;
}

export async function openPhone(
  page: PhonePage,
  target: PhoneTarget,
): Promise<void> {
  if (page.kept !== undefined && (await openKept(page, page.kept, target)))
    return;
  const { carrier, client } = await page.connect();
  let failure: Error | undefined;
  const stopWatching = client.onClose((problem) => {
    failure = problem;
  });
  let app: PhoneApp | undefined;
  try {
    const { welcome } = client;
    const { build } = welcome.core;
    app = await page.load(build);
    if (failure) throw failure;
    const { mountPhoneApp } = app;
    page.show(
      app,
      (root) => mountPhoneApp(root, { carrier, welcome, ...target }),
      build,
    );
  } catch (problem) {
    client.close();
    app?.removeStyle();
    throw problem;
  } finally {
    stopWatching();
  }
}
