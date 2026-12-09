import { render } from "@solidjs/web";
import { App } from "../App";
import { createCoreOverviewSource } from "../data/core-overview";
import { createCoreSource } from "../data/core-source";
import { ProjectsSourceContext } from "../data/projects-source";
import type { CoreClient } from "../ipc/client";
import { OverviewSourceContext } from "../overview/overview-source";
import "../styles.css";

export function mountPhoneApp(
  root: HTMLElement,
  connect: () => Promise<CoreClient>,
) {
  const source = createCoreSource({
    connect,
    listRepositories: () => Promise.resolve([]),
  });
  const dispose = render(
    () => (
      <ProjectsSourceContext value={source}>
        <OverviewSourceContext value={createCoreOverviewSource(source)}>
          <App demo="core" />
        </OverviewSourceContext>
      </ProjectsSourceContext>
    ),
    root,
  );
  source.start();
  return {
    resume() {
      source.core.retry();
    },
    dispose() {
      source.stop();
      dispose();
    },
  };
}
