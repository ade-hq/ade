import { render } from "@solidjs/web";
import { App } from "../App";
import { createCoreOverviewSource } from "../data/core-overview";
import { createCoreUsageSource } from "../data/core-usage";
import { ProjectsSourceContext } from "../data/projects-source";
import { irohCarrier } from "../ipc/iroh";
import { OverviewSourceContext } from "../overview/overview-source";
import { keepMovedPresses } from "../shell/moved-press";
import { applyTheme } from "../shell/themes";
import { createCoreTeamSource } from "../team/core-team-source";
import { TeamSourceContext } from "../team/team-source";
import { UsageSourceContext } from "../usage/usage-source";
import { pageStylesOff } from "./loader";
import { keepBuild, keepWelcome, readWelcome, remoteSession } from "./pairing";
import { createPhoneApp } from "./session";
import "../styles.css";

export const phoneMountVersion = 1;

// Here and not in render: the page can mount the app again, and this is once for the page.
keepMovedPresses();

export const { mountPhoneApp, openPhoneApp } = createPhoneApp({
  link(core, key) {
    const carrier = irohCarrier(core, key);
    return {
      dial: carrier.dial,
      connect: (early) => remoteSession(carrier, early),
      onLost: carrier.onLost,
      abandon: carrier.abandon,
      close: carrier.close,
    };
  },
  lastWelcome: readWelcome,
  keepWelcome,
  render(root, source, path) {
    // ADE-204: this bundle loads apart from the phone's first page and holds its
    // own copy of the theme module. The open terminal and the client marks read
    // this copy, so it follows «Как в системе» itself; the first page's copy
    // recolours only the page's tokens.
    applyTheme();
    const pageStylesOn = pageStylesOff(path);
    try {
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
      return () => {
        dispose();
        pageStylesOn();
      };
    } catch (problem) {
      // The page shows its own screen again.
      pageStylesOn();
      throw problem;
    }
  },
  reopen(core, build) {
    keepBuild(core, build);
    location.reload();
  },
  // Not in a browser from before 2022, whatever the type says.
  browser: (navigator.locks as LockManager | undefined) && {
    locks: navigator.locks,
    document,
    window,
  },
});
