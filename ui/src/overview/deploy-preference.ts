import { onSettled, type Accessor } from "solid-js";
import type { CoreActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import { projectLayout, setBlockHidden } from "./layout";

const id = "show_deploy";
const pending = new Set<string>();
let revision = 0;

function ownerClient(core: CoreActions | undefined) {
  const client = core?.terminalClient();
  return client?.welcome.principal.kind === "owner" ? client : undefined;
}

export async function saveDeployPreference(
  core: CoreActions | undefined,
  projectId: string,
  visible: boolean,
) {
  const client = ownerClient(core);
  if (pending.has(projectId)) return;
  pending.add(projectId);
  ++revision;
  try {
    await client?.request("settings.set", {
      id,
      project_id: projectId,
      value: visible,
    });
    setBlockHidden(projectId, "deploy", !visible);
  } catch (error) {
    if (error instanceof CoreError && error.code === "unknown_op")
      setBlockHidden(projectId, "deploy", !visible);
    else throw error;
  } finally {
    pending.delete(projectId);
    ++revision;
  }
}

export function syncDeployPreference(
  core: CoreActions,
  activeProject: Accessor<string | null>,
) {
  onSettled(() => {
    let active = true;
    let refreshing = false;
    async function refresh() {
      const client = ownerClient(core);
      const projectId = activeProject();
      if (!client || !projectId || refreshing || pending.has(projectId)) return;
      refreshing = true;
      const started = revision;
      try {
        const result = await client.request("settings.get", {
          id,
          project_id: projectId,
        });
        if (!active || started !== revision || activeProject() !== projectId)
          return;
        if (result.configured && typeof result.value === "boolean") {
          const hidden = projectLayout(projectId).hidden.includes("deploy");
          if (hidden === result.value)
            setBlockHidden(projectId, "deploy", !result.value);
        }
      } catch {
        // A project keeps its device layout until the core has a saved preference.
      } finally {
        refreshing = false;
      }
    }
    void refresh();
    const timer = setInterval(() => void refresh(), 2000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  });
}
