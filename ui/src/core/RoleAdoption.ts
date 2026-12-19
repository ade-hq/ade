import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import type {
  Common_AccountClient,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { clientNames } from "../terminal/agents";
import {
  adoptionReason,
  canStartRole,
  type RoleLaunchDefaults,
} from "./CoreRoleForm";
import type { ProjectTerminalActions } from "./ProjectTerminals";

const text = strings.team.roster.live;

export function createRoleAdoption(
  controls: ProjectTerminalActions,
  single = () => false,
) {
  const [checking, setChecking] = createSignal(false);

  function forTerminal(
    terminal: () => Common_Terminal,
    client: () => Common_AccountClient,
    open: (button: HTMLButtonElement, defaults: RoleLaunchDefaults) => void,
    prepare?: () => Promise<boolean>,
  ) {
    const id = createUniqueId();
    const facts = () => terminal().hand_session;
    const [fallback, setFallback] = createSignal<string>();
    const sessionKey = createMemo(() => {
      const current = terminal();
      const hand = current.hand_session;
      return JSON.stringify([
        current.id,
        current.generation,
        client(),
        hand?.client,
        hand?.session_id,
        hand?.transcript_path,
      ]);
    });
    createEffect(sessionKey, () => setFallback(undefined));
    const freshAvailable = () => canStartRole(client());

    const check = async (button: HTMLButtonElement) => {
      if (checking()) return;
      if (fallback()) {
        open(button, {
          client: client(),
          model: facts()?.model,
          effort: facts()?.effort,
          account_id: facts()?.account_id,
        });
        return;
      }
      const { id: terminal_id, generation: expect_generation } = terminal();
      const checkedSession = sessionKey();
      const connected = controls.client();
      const stillCurrent = () =>
        button.isConnected &&
        controls.client() === connected &&
        sessionKey() === checkedSession;
      setChecking(true);
      try {
        if (prepare && !(await prepare())) return;
        if (!stillCurrent()) return;
        const observedClient = client();
        if (
          !connected ||
          (observedClient !== "claude_code" && observedClient !== "codex")
        ) {
          setFallback(text.makeRoleReason);
          return;
        }
        if (facts() && !facts()?.account_id) {
          setFallback(text.adoptionErrors.adoption_account_unknown!);
          return;
        }
        const { adoption } = await connected.request("terminal.list", {
          project_id: controls.projectId(),
          adoption: { terminal_id, expect_generation },
        });
        if (!stillCurrent()) return;
        if (!adoption) {
          setFallback(text.makeRoleReason);
          return;
        }
        open(button, {
          client: adoption.client,
          account_id: adoption.account_id,
          resume: {
            terminal_id,
            expect_generation,
            session_id: adoption.session_id,
          },
        });
      } catch (error) {
        if (stillCurrent()) {
          setFallback(adoptionReason(error) ?? text.makeRoleReason);
        }
      } finally {
        setChecking(false);
      }
    };

    return {
      id,
      check,
      visible: () => !fallback() || freshAvailable(),
      label: (initial = text.makeRole) =>
        fallback()
          ? single()
            ? strings.terminal.role.newSession
            : text.startNew
          : initial,
      reason: () => {
        const failure = fallback();
        if (!failure) return undefined;
        const next = freshAvailable()
          ? single()
            ? strings.team.global.makeAgentAlternative
            : text.makeRoleAlternative
          : text.launchUnavailable(clientNames[client()]);
        return `${failure} ${next}`;
      },
    };
  }

  return { checking, forTerminal };
}

export type RoleAdoption = ReturnType<typeof createRoleAdoption>;
