import { render } from "@solidjs/web";
import { App } from "../App";
import { createCoreOverviewSource } from "../data/core-overview";
import { createCoreSource } from "../data/core-source";
import { createCoreUsageSource } from "../data/core-usage";
import { refusesToken } from "../data/lan";
import { ProjectsSourceContext } from "../data/projects-source";
import type { HandoffCarrier } from "../ipc/carriers";
import { ClosedHere, CoreClient, type EarlyReads } from "../ipc/client";
import { irohCarrier, type RemoteCore } from "../ipc/iroh";
import type { Wire } from "../ipc/wire.generated";
import { OverviewSourceContext } from "../overview/overview-source";
import { applyTheme } from "../shell/themes";
import { createCoreTeamSource } from "../team/core-team-source";
import { TeamSourceContext } from "../team/team-source";
import { UsageSourceContext } from "../usage/usage-source";
import { buildPath, PhoneBuildError } from "./loader";
import { remoteSession } from "./pairing";
import "../styles.css";

export const phoneMountVersion = 1;

type PhoneSession = {
  carrier: HandoffCarrier;
  welcome: Wire["welcome"];
  core: RemoteCore;
  key: Uint8Array;
  revoked(): void;
};

export function mountPhoneApp(
  root: HTMLElement,
  { carrier, welcome, core, key, revoked }: PhoneSession,
) {
  // ADE-204: this bundle loads apart from the phone's first page and holds its
  // own copy of the theme module. The open terminal and the client marks read
  // this copy, so it follows «Как в системе» itself; the first page's copy
  // recolours only the page's tokens.
  applyTheme();
  const expected = buildPath(welcome.core.build);
  // The shell connects to find the build. Only this build's hello can
  // negotiate the app's features, and the core accepts one hello per stream.
  carrier.close();
  let active: CoreClient | undefined;
  let disposed = false;
  // The page is going away: no reconnect may attach a terminal again.
  let suspended = false;

  async function connect(early?: EarlyReads): Promise<CoreClient> {
    if (suspended) throw new ClosedHere("ADE page is closing");
    try {
      const client = await remoteSession(irohCarrier(core, key), early);
      if (disposed || suspended) {
        client.close();
        throw new ClosedHere("ADE connection replaced");
      }
      try {
        if (buildPath(client.welcome.core.build) !== expected)
          throw new PhoneBuildError();
      } catch (problem) {
        client.close();
        location.reload();
        throw problem;
      }
      active = client;
      client.onClose((problem) => {
        if (refusesToken(problem))
          queueMicrotask(() => {
            if (active === client && !disposed) revoked();
          });
      });
      return client;
    } catch (problem) {
      if (!disposed && refusesToken(problem)) revoked();
      throw problem;
    }
  }

  const source = createCoreSource({
    connect,
    listRepositories: () => Promise.resolve([]),
  });
  const dispose = render(
    () => (
      <ProjectsSourceContext value={source}>
        <OverviewSourceContext value={createCoreOverviewSource(source)}>
          <UsageSourceContext value={createCoreUsageSource(source)}>
            <TeamSourceContext value={createCoreTeamSource(source)}>
              <App demo="core" surface="phone" />
            </TeamSourceContext>
          </UsageSourceContext>
        </OverviewSourceContext>
      </ProjectsSourceContext>
    ),
    root,
  );
  source.start();
  return {
    resume() {
      suspended = false;
      active?.close();
      source.core.retry();
    },
    /** Closes the connection now so the core hands the terminals' size on. */
    suspend() {
      suspended = true;
      active?.close();
    },
    dispose() {
      disposed = true;
      source.stop();
      dispose();
    },
  };
}
