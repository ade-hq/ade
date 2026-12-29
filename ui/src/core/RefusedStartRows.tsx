import { For, Show, createSignal, onCleanup, type Accessor } from "solid-js";
import type { JSX } from "@solidjs/web";
import { useConsentRoute } from "../actions/consent-route";
import type { Common_RefusedStart } from "../ipc/wire.generated";
import { followInApp } from "../shell/section-list";
import { requireFreshEnter } from "../shell/press";
import { strings } from "../strings";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import "./refused-starts.css";

const text = strings.refusedStart;

export function refusedStartText(line: Common_RefusedStart, running: boolean) {
  if (line.can_start)
    return line.new_role ? text.readyNewRole(line.new_role.title) : text.ready;
  const request = line.new_role
    ? text.newRole(line.new_role.title)
    : text[line.action](line.asker.title);
  const reason =
    line.reason === "vendor_limit_unknown"
      ? text.unknown(line.account_label)
      : line.resets_at
        ? text.until(line.account_label, line.resets_at)
        : text.undated(line.account_label);
  const next =
    running && line.action === "relaunch"
      ? text.running
      : !running && !line.resets_at
        ? text.byPerson
        : "";
  return request + reason + (next ? ` ${next}` : "");
}

export function RefusedStartRows(props: {
  controls: ProjectTerminalActions;
  lines?: readonly Common_RefusedStart[];
  running?: boolean;
  start?: () => void;
  open?: () => void;
  href?: string;
  stoppedStartSlot?: (refusalId: Accessor<string>) => JSX.Element;
}) {
  const consentRoute = useConsentRoute();
  return (
    <For each={props.lines ?? []} keyed={(line) => line.refusal_id}>
      {(line) => {
        const [pending, setPending] = createSignal(false);
        const [failed, setFailed] = createSignal(false);
        const busy = () => pending() || props.controls.busy();
        let mounted = true;
        onCleanup(() => (mounted = false));
        async function apply(dismiss: boolean) {
          const client = props.controls.client();
          if (!client || busy()) return;
          const here = consentRoute();
          setPending(true);
          setFailed(false);
          try {
            const args = { refusal_id: line().refusal_id };
            if (dismiss) {
              await client.request("agent.refused_start.dismiss", args);
            } else {
              const { start } = await client.request(
                "agent.refused_start.get",
                args,
              );
              if (mounted && here() && props.controls.client() === client)
                props.controls.mutateRole("agent.start", start);
            }
          } catch {
            setFailed(true);
          } finally {
            setPending(false);
          }
        }
        return (
          <div class="role-tab-limit" data-refusal={line().refusal_id}>
            <p role="status">
              {refusedStartText(
                line(),
                props.running === true && !line().new_role,
              )}
            </p>
            <div class="refused-start-actions">
              {props.stoppedStartSlot?.(() => line().refusal_id)}
              <Show when={line().new_role || props.start || props.open}>
                <button
                  type="button"
                  disabled={busy()}
                  ref={requireFreshEnter}
                  onClick={() => {
                    if (line().new_role) void apply(false);
                    else if (props.start) props.start();
                    else props.open?.();
                  }}
                >
                  {line().new_role || props.start
                    ? strings.terminal.role.start
                    : text.open}
                </button>
              </Show>
              <Show when={!line().new_role && props.href}>
                {(href) => (
                  <a
                    href={href()}
                    onClick={(event) => followInApp(event, href())}
                  >
                    {text.open}
                  </a>
                )}
              </Show>
              <button
                type="button"
                class="quiet"
                disabled={busy()}
                onClick={() => void apply(true)}
              >
                {text.gotIt}
              </button>
            </div>
            <Show when={failed()}>
              <p role="alert">{text.actionError}</p>
            </Show>
          </div>
        );
      }}
    </For>
  );
}
