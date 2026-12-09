import { isTauri } from "@tauri-apps/api/core";
import { For } from "solid-js";
import {
  dataChoiceUrl,
  dataChoices,
  type DataChoice,
} from "../data/source-choice";
import { strings } from "../strings";

/**
 * "Demo data / Worst case" switch: picks the demo source's dataset and
 * reloads. In the desktop window it also offers the owner's own projects.
 */
export function DemoDataSwitch(props: { current: DataChoice }) {
  const desktop = isTauri();
  return (
    <div class="demo-switch">
      <span id="demo-switch-label" class="demo-switch-label">
        {strings.demo.label}
      </span>
      <div class="segmented" role="group" aria-labelledby="demo-switch-label">
        <For each={dataChoices(desktop)}>
          {(choice) => (
            <button
              type="button"
              aria-pressed={props.current === choice ? "true" : "false"}
              onClick={() => {
                if (props.current !== choice)
                  location.assign(
                    dataChoiceUrl(choice, location.href, desktop),
                  );
              }}
            >
              {choice === "core"
                ? strings.demo.real
                : strings.demo.datasets[choice]}
            </button>
          )}
        </For>
      </div>
    </div>
  );
}
