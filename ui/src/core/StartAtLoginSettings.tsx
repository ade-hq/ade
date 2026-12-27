import { Show, createSignal, onSettled } from "solid-js";
import { SettingsSwitch } from "../components/SettingsSwitch";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Result } from "../ipc/wire";
import { strings } from "../strings";
import { pollRead } from "../usage/refresh";
import { settingText } from "./settings-registry";
import { useCore } from "./parts";

const text = strings.shell.settings.startAtLogin;
type Status = Result<"core.autostart">;

export function StartAtLoginSettings() {
  const core = useCore();
  return (
    <Show when={core?.terminalClient()} keyed>
      {(client) => (
        <StartAtLoginSwitch
          client={client}
          restartAvailable={core?.buildCheck()?.remedy === "restart"}
        />
      )}
    </Show>
  );
}

function StartAtLoginSwitch(props: {
  client: CoreClient;
  restartAvailable: boolean;
}) {
  const [state, setState] = createSignal<Status["state"]>();
  const [busy, setBusy] = createSignal(false);
  const [failure, setFailure] = createSignal<
    "readError" | "writeError" | "wouldStopCore"
  >();

  let revision = 0;

  async function update(enabled?: boolean) {
    if (busy()) return;
    ++revision;
    setBusy(true);
    setFailure(undefined);
    try {
      const status =
        enabled === undefined
          ? await props.client.request("core.autostart", {})
          : await props.client.request("core.set_autostart", { enabled });
      setState(status.state);
    } catch (error) {
      if (
        enabled === false &&
        error instanceof CoreError &&
        error.code === "conflict" &&
        error.payload.details.platform_code === "autostart_would_stop_core"
      ) {
        setFailure("wouldStopCore");
      } else {
        setState(undefined);
        setFailure(enabled === undefined ? "readError" : "writeError");
      }
    } finally {
      setBusy(false);
    }
  }

  onSettled(() => {
    void update();
    return pollRead(3000, (signal) => {
      if (busy() || state() === undefined || state() === "unavailable") return;
      const started = revision;
      return props.client
        .request("core.autostart", {}, undefined, {
          background: true,
          signal,
        })
        .then(
          (status) => {
            if (!signal.aborted && started === revision) setState(status.state);
          },
          () => undefined,
        );
    });
  });

  return (
    <div class="start-at-login-settings">
      <SettingsSwitch
        label={settingText("start_at_login", "label")}
        hint={settingText("start_at_login", "description")}
        checked={state() === "on" || state() === "needs_user_approval"}
        disabled={busy() || state() === undefined || state() === "unavailable"}
        onChange={(checked) => void update(checked)}
      />
      <Show when={state() === "needs_user_approval"}>
        <p role="status" class="muted">
          {text.needsUserApproval}
        </p>
      </Show>
      <Show when={state() === "unavailable"}>
        <p role="status" class="muted">
          {props.restartAvailable
            ? strings.startAtLoginOtherBuild
            : text.unavailable}
        </p>
      </Show>
      <Show when={failure()}>
        {(kind) => (
          <>
            <div class="core-error" role="alert">
              <p>{text[kind()]}</p>
            </div>
            <Show when={kind() !== "wouldStopCore"}>
              <button type="button" class="quiet" onClick={() => void update()}>
                {text.retry}
              </button>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
