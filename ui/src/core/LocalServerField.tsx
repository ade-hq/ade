import { createSignal, createUniqueId, Show } from "solid-js";
import type {
  Common_LocalDestination,
  Common_LocalServerSupport,
} from "../ipc/wire.generated";
import { strings } from "../strings";

export function LocalServerField(props: {
  support: Common_LocalServerSupport;
  busy: boolean;
  change: (destination: Common_LocalDestination | undefined) => void;
}) {
  const text = strings.terminal.single;
  const addressId = createUniqueId();
  const modelId = createUniqueId();
  const [address, setAddress] = createSignal("");
  const [model, setModel] = createSignal("");
  function update() {
    props.change(
      address() && model() ? { address: address(), model: model() } : undefined,
    );
  }
  const platform = () =>
    ({ linux: "Linux", macos: "macOS", windows: "Windows" })[
      props.support.platform
    ];

  return (
    <Show
      when={props.support.qualified}
      fallback={<p role="status">{text.local.platform(platform())}</p>}
    >
      <div class="single-agent-field">
        <label for={addressId}>{text.local.address}</label>
        <input
          id={addressId}
          type="url"
          autocomplete="off"
          spellcheck={false}
          disabled={props.busy}
          value={address()}
          onInput={(event) => {
            setAddress(event.currentTarget.value.trim());
            update();
          }}
        />
      </div>
      <div class="single-agent-field">
        <label for={modelId}>{text.model}</label>
        <input
          id={modelId}
          autocomplete="off"
          spellcheck={false}
          disabled={props.busy}
          value={model()}
          onInput={(event) => {
            setModel(event.currentTarget.value.trim());
            update();
          }}
        />
      </div>
      <p>{text.local.terms}</p>
    </Show>
  );
}
