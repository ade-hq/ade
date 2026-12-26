import { createSignal, createUniqueId, onCleanup, Show } from "solid-js";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Common_LocalDestination,
  Common_LocalModel,
  Common_LocalServerSupport,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { reasonText } from "./errors";

function usable(item: Common_LocalModel, minimum: number) {
  return item.tools !== false && (item.context ?? Infinity) >= minimum;
}

export function LocalServerField(props: {
  support: Common_LocalServerSupport;
  client: () => CoreClient | null | undefined;
  busy: boolean;
  initial?: Common_LocalDestination;
  change: (destination: Common_LocalDestination | undefined) => void;
}) {
  const text = strings.terminal.single;
  const local = text.local;
  const addressId = createUniqueId();
  const keyId = createUniqueId();
  const modelId = createUniqueId();
  const [address, setAddress] = createSignal(props.initial?.address ?? "");
  const [model, setModel] = createSignal(props.initial?.model ?? "");
  const [saved, setSaved] = createSignal(props.initial?.key_id);
  const [hasKey, setHasKey] = createSignal(false);
  const [catalogue, setCatalogue] =
    createSignal<Result<"agent.local_models">>();
  const [failure, setFailure] = createSignal("");
  const [checking, setChecking] = createSignal(false);
  /** The model the form came back with, shown until the server is asked again. */
  const [restored, setRestored] = createSignal(props.initial?.model);
  let key!: HTMLInputElement;
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });
  const busy = () => props.busy || checking();
  const platform = () =>
    ({ linux: "Linux", macos: "macOS", windows: "Windows" })[
      props.support.platform
    ];
  const chosen = () => catalogue()?.models?.find((item) => item.id === model());
  const cleartext = () => {
    try {
      const raw = address();
      const url = new URL(raw.includes("://") ? raw : `http://${raw}`);
      return (
        url.protocol === "http:" &&
        !["localhost", "[::1]"].includes(url.hostname) &&
        !url.hostname.startsWith("127.")
      );
    } catch {
      return false;
    }
  };
  const warning = () => {
    const tokens = chosen()?.context;
    if (tokens == null) return local.unknownContext;
    if (tokens < (catalogue()?.minimum ?? 0)) {
      return local.tooSmall(model(), tokens, catalogue()?.minimum ?? 0);
    }
    return tokens < 32000
      ? local.small(model(), tokens)
      : local.context(tokens);
  };
  function reset() {
    setRestored(undefined);
    setCatalogue(undefined);
    setFailure("");
    props.change(undefined);
  }

  function select(value: string, answer = catalogue()) {
    setModel(value);
    const item = answer?.models?.find((candidate) => candidate.id === value);
    const canStart =
      value &&
      answer &&
      (item ? usable(item, answer.minimum) : answer.models === null);
    props.change(
      canStart
        ? {
            address: answer.address ?? address(),
            model: value,
            ...(answer.key_id ? { key_id: answer.key_id } : {}),
          }
        : undefined,
    );
  }

  async function check() {
    const core = props.client();
    if (busy() || !core || !address()) return;
    reset();
    setChecking(true);
    try {
      const answer = await core.request("agent.local_models", {
        address: address(),
        ...(key.value
          ? { key: key.value }
          : saved()
            ? { key_id: saved() }
            : {}),
      });
      if (disposed) return;
      if (answer.address) setAddress(answer.address);
      setSaved(answer.key_id);
      key.value = "";
      setHasKey(false);
      setCatalogue(answer);
      if (answer.models === null) {
        select(model(), answer);
      } else {
        const previous = answer.models.find((item) => item.id === model());
        const choices = answer.models.filter((item) =>
          usable(item, answer.minimum),
        );
        const only =
          choices.length === 1 && choices[0]?.tools ? choices[0] : undefined;
        select(previous?.id ?? only?.id ?? "", answer);
      }
    } catch (error) {
      if (disposed) return;
      setFailure(
        error instanceof CoreError
          ? (reasonText(error.code, error.payload.details) ?? local.server)
          : local.server,
      );
    } finally {
      setChecking(false);
    }
  }

  return (
    <Show
      when={props.support.qualified}
      fallback={<p role="status">{local.platform(platform())}</p>}
    >
      <div class="local-server-fields">
        <div class="single-agent-field">
          <label for={addressId}>{local.address}</label>
          <input
            id={addressId}
            class="role-input"
            type="url"
            autocomplete="off"
            spellcheck={false}
            aria-describedby={`${addressId}-hint`}
            disabled={busy()}
            value={address()}
            onInput={(event) => {
              setAddress(event.currentTarget.value.trim());
              setSaved(undefined);
              setModel("");
              reset();
            }}
          />
          <p id={`${addressId}-hint`}>{local.example}</p>
        </div>
        <div class="single-agent-field">
          <label for={keyId}>{local.key}</label>
          <input
            ref={(input) => {
              key = input;
            }}
            id={keyId}
            class="role-input"
            type="password"
            autocomplete="new-password"
            disabled={busy()}
            placeholder={saved() ? "••••••••" : ""}
            onInput={(event) => {
              setSaved(undefined);
              setHasKey(Boolean(event.currentTarget.value));
              reset();
            }}
          />
        </div>
        <p>{local.terms}</p>
        <Show when={(hasKey() || saved()) && cleartext()}>
          <p role="status">{local.insecure}</p>
        </Show>
        <button
          type="button"
          // Not `disabled` while it checks: that would drop the keyboard's place.
          disabled={props.busy || !address() || !props.client()}
          aria-disabled={checking() ? "true" : undefined}
          aria-busy={checking() ? "true" : undefined}
          onClick={() => void check()}
        >
          {checking() ? local.checking : local.check}
        </button>
        <Show when={failure()}>
          <div class="core-error" role="alert">
            {failure()}
          </div>
        </Show>
        <Show when={restored()}>
          {(kept) => (
            <div class="single-agent-field">
              <label for={modelId}>{text.model}</label>
              <Dropdown
                id={modelId}
                label={text.model}
                value={kept()}
                disabled
                options={[{ value: kept(), label: kept() }]}
                onChange={select}
              />
            </div>
          )}
        </Show>
        <Show when={catalogue()?.models}>
          {(models) => <p role="status">{local.answered(models().length)}</p>}
        </Show>
        <Show when={catalogue()}>
          {(answer) => (
            <Show
              when={answer().models?.length !== 0}
              fallback={<p role="status">{local.empty}</p>}
            >
              <div class="single-agent-field">
                <label for={modelId}>{text.model}</label>
                <Show
                  when={answer().models}
                  fallback={
                    <>
                      <p id={`${modelId}-hint`}>{local.noList}</p>
                      <input
                        id={modelId}
                        class="role-input"
                        autocomplete="off"
                        spellcheck={false}
                        aria-describedby={`${modelId}-hint`}
                        disabled={busy()}
                        value={model()}
                        onInput={(event) =>
                          select(event.currentTarget.value.trim())
                        }
                      />
                    </>
                  }
                >
                  {(models) => (
                    <Dropdown
                      id={modelId}
                      label={text.model}
                      value={model()}
                      disabled={busy()}
                      options={[
                        {
                          value: "",
                          label: strings.core.pickPolicy.chooseModel,
                        },
                        ...models().map(({ id }) => ({ value: id, label: id })),
                      ]}
                      onChange={select}
                    />
                  )}
                </Show>
              </div>
              <Show when={model()}>
                <div role="status">
                  <p>
                    {local.source} · {model()}
                  </p>
                  <p
                    class={
                      (chosen()?.context ?? Infinity) < answer().minimum
                        ? "core-error"
                        : (chosen()?.context ?? Infinity) < 32000
                          ? "local-warning"
                          : undefined
                    }
                  >
                    {warning()}
                  </p>
                  <Show when={chosen()?.tools !== true}>
                    <p>
                      {chosen()?.tools === false
                        ? local.tools(model())
                        : local.unknownTools(model())}
                    </p>
                  </Show>
                </div>
              </Show>
            </Show>
          )}
        </Show>
      </div>
    </Show>
  );
}
