import { render } from "@solidjs/web";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { App } from "./App";
import { createCoreOverviewSource } from "./data/core-overview";
import { createCoreSource } from "./data/core-source";
import { createDemoSource } from "./data/demo-source";
import {
  ProjectsSourceContext,
  type DesktopBuild,
  type Repository,
} from "./data/projects-source";
import { readDataChoice } from "./data/source-choice";
import { desktopCarrier, restartDesktopCore } from "./ipc/carriers";
import { CoreClient } from "./ipc/client";
import { OverviewSourceContext } from "./overview/overview-source";
import { applyTheme } from "./shell/themes";
import "./styles.css";

applyTheme();

// The desktop window shows the owner's projects from the core; the browser
// stand and the demo switch show the demo datasets.
const desktop = isTauri();
const choice = readDataChoice(location.search, desktop);
const coreSource =
  choice === "core"
    ? createCoreSource({
        connect: () => CoreClient.connect(desktopCarrier()),
        listRepositories: (folder) =>
          invoke<Repository[]>("list_repositories", { root: folder }),
        desktopBuild: () => invoke<DesktopBuild>("desktop_build"),
        restartCore: restartDesktopCore,
      })
    : null;
const source =
  coreSource ?? createDemoSource(choice === "core" ? "demo" : choice);

const root = document.getElementById("app");
if (!root) throw new Error("Missing application root");
render(
  () =>
    coreSource ? (
      <ProjectsSourceContext value={coreSource}>
        <OverviewSourceContext value={createCoreOverviewSource(coreSource)}>
          <App demo={choice} />
        </OverviewSourceContext>
      </ProjectsSourceContext>
    ) : (
      <ProjectsSourceContext value={source}>
        <App demo={choice} />
      </ProjectsSourceContext>
    ),
  root,
);

if (desktop) {
  // The window reports ready first, then reaches the core: the smoke run
  // ends at ready and starts no core.
  requestAnimationFrame(() => {
    const ready = root.querySelector("[data-ui-ready]")
      ? invoke("ui_ready")
      : Promise.resolve();
    void ready.catch(() => undefined).then(() => coreSource?.start());
  });
}
