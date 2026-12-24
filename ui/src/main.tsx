import { render } from "@solidjs/web";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { App } from "./App";
import { createCoreOverviewSource } from "./data/core-overview";
import { createCoreSource, type CoreSource } from "./data/core-source";
import { createCoreUsageSource } from "./data/core-usage";
import { createDemoSource } from "./data/demo-source";
import { createDemoUsageSource } from "./data/demo-usage";
import {
  checkDevice,
  connectDevice,
  lanStart,
  leave,
  readDeviceToken,
  servedByCore,
  takeLeftReason,
} from "./data/lan";
import {
  ProjectsSourceContext,
  type DesktopBuild,
  type Repository,
} from "./data/projects-source";
import { readDataChoice } from "./data/source-choice";
import { desktopWindow } from "./desktop";
import { afterFirstFrame } from "./first-frame";
import { desktopCarrier, restartDesktopCore } from "./ipc/carriers";
import { CoreClient } from "./ipc/client";
import { LanUnreachable, PairingPage } from "./lan/PairingPage";
import { OverviewSourceContext } from "./overview/overview-source";
import { applyTheme } from "./shell/themes";
import { createCoreTeamSource } from "./team/core-team-source";
import { TeamSourceContext } from "./team/team-source";
import { UsageSourceContext } from "./usage/usage-source";
import "./styles.css";

applyTheme();

// macOS keeps its traffic lights over the window's top start corner (ADE-199):
// a surface that reaches that corner reads this to start below them.
if (desktopWindow()?.trafficLights) {
  document.documentElement.dataset.trafficLights = "";
}

// The desktop window shows the owner's projects from the core. A browser the
// core's LAN listener served (core-ipc.md 4.7) does the same once it is
// paired and the core has accepted its token on this load, and shows the
// pairing page until then. The browser stand and the demo switch show the
// demo datasets.
const desktop = isTauri();

// PROBE ADE-199, not for main: every press that reaches the page, and when it
// was made and seen, goes to desktop.log, one line after the other.
if (desktop) {
  let written: Promise<unknown> = Promise.resolve();
  const write = (line: string) => {
    written = written
      .then(() => invoke("core_not_reached", { reason: `probe ${line}` }))
      .catch(() => undefined);
  };
  const note = (event: Event) => {
    const own = event.type === "focus" || event.type === "blur";
    if (own && event.target !== window) return;
    const made = Math.round(performance.timeOrigin + event.timeStamp);
    write(`${event.type} ${made} ${Date.now()} ${document.hasFocus()}`);
    if (event.type !== "mouseup") return;
    setTimeout(() => {
      const open = document.querySelector("dialog.command-palette[open]");
      const now = Date.now();
      write(`palette-${open ? "open" : "closed"} ${now} ${now} true`);
    }, 300);
  };
  for (const type of [
    "focus",
    "blur",
    "pointerdown",
    "mousedown",
    "mouseup",
    "click",
  ])
    window.addEventListener(type, note, true);
}
const lan = !desktop && servedByCore();
const token = lan ? readDeviceToken() : null;
const choice = readDataChoice(location.search, desktop || lan);

function coreSourceFor(): CoreSource | null {
  if (choice !== "core") return null;
  if (desktop)
    return createCoreSource({
      connect: () => CoreClient.connect(desktopCarrier()),
      listRepositories: (folder) =>
        invoke<Repository[]>("list_repositories", { root: folder }),
      desktopBuild: () => invoke<DesktopBuild>("desktop_build"),
      restartCore: restartDesktopCore,
      recordReason: (reason) =>
        void invoke("core_not_reached", { reason }).catch(() => undefined),
    });
  if (token)
    return createCoreSource({
      connect: () => connectDevice(token),
      // Listing the projects folder reads the desktop's disk through the
      // window, which a browser does not have.
      listRepositories: () => Promise.resolve([]),
    });
  return null;
}

const coreSource = coreSourceFor();
const dataset = choice === "core" ? "demo" : choice;
const source = coreSource ?? createDemoSource(dataset);
const showDemoModelOutcomes = new URLSearchParams(location.search).has(
  "model_outcomes",
);

const root = document.getElementById("app");
if (!root) throw new Error("Missing application root");
const app = root;

function showApp() {
  render(
    () =>
      coreSource ? (
        <ProjectsSourceContext value={coreSource}>
          <OverviewSourceContext value={createCoreOverviewSource(coreSource)}>
            <UsageSourceContext
              value={createCoreUsageSource(
                coreSource,
                desktop
                  ? () => {
                      void invoke("refresh_qwen_consoles").catch(
                        () => undefined,
                      );
                    }
                  : undefined,
              )}
            >
              <TeamSourceContext value={createCoreTeamSource(coreSource)}>
                <App demo={choice} showDemoSwitch />
              </TeamSourceContext>
            </UsageSourceContext>
          </OverviewSourceContext>
        </ProjectsSourceContext>
      ) : (
        <ProjectsSourceContext value={source}>
          <UsageSourceContext
            value={createDemoUsageSource(dataset, showDemoModelOutcomes)}
          >
            <App demo={choice} showDemoSwitch />
          </UsageSourceContext>
        </ProjectsSourceContext>
      ),
    app,
  );
}

if (desktop) {
  showApp();
  // The window reports ready first, then reaches the core: the smoke run
  // ends at ready and starts no core. A window opened behind another one has
  // no frames, and it reaches the core all the same.
  afterFirstFrame(() => {
    const ready = app.querySelector("[data-ui-ready]")
      ? invoke("ui_ready")
      : Promise.resolve();
    void ready.catch(() => undefined).then(() => coreSource?.start());
  });
} else if (lan) {
  void lanStart(token, checkDevice).then((start) => {
    if (start === "revoked") leave("revoked");
    else if (start === "pairing")
      render(
        () => <PairingPage revoked={takeLeftReason() === "revoked"} />,
        app,
      );
    else if (start === "unreachable") render(() => <LanUnreachable />, app);
    else {
      showApp();
      coreSource?.start();
    }
  });
} else {
  showApp();
}
