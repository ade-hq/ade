import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { AccountActions } from "../data/projects-source";
import type { ClientId } from "../team/team-source";
import type { Args } from "../ipc/wire";
import type { Common_account_model_options_result } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";

const text = strings.modelPicker;
const other = "other";
const listed = (model: string) => `model:${model}`;

export function effortLabel(value: string) {
  return value
    ? (text.levels[value as keyof typeof text.levels] ?? value)
    : text.default;
}

export function createModelOptions(
  actions: () => AccountActions | null,
  scope: () => Args<"account.model_options"> | undefined,
) {
  const [options, setOptions] =
    createSignal<Common_account_model_options_result>();
  createEffect(
    () => ({ actions: actions(), scope: scope() }),
    ({ actions, scope }) => {
      setOptions(undefined);
      if (!actions || !scope) return;
      let current = true;
      void actions.modelOptions(scope).then(
        (result) => {
          if (current) setOptions(result);
        },
        () => {},
      );
      return () => {
        current = false;
      };
    },
  );
  return options;
}

/** The team concept already provides its own demo model inventory. */
export function demoModelOptions(
  client: ClientId,
  models: readonly string[],
): Common_account_model_options_result {
  const efforts = {
    claude: ["low", "medium", "high", "xhigh", "max", "ultracode"],
    codex: ["low", "medium", "high", "xhigh", "max", "ultra"],
    qwen: ["low", "medium", "high", "xhigh", "max"],
    antigravity: ["none", "low", "medium", "high", "xhigh", "max"],
  };
  return {
    default_model: models[0] ?? null,
    models: models.map((id) => ({
      id,
      output_micros_per_mtok: null,
      efforts: null,
    })),
    efforts: efforts[client],
  };
}

export function ModelPicker(props: {
  options?: Common_account_model_options_result;
  model: string;
  effort?: string;
  onModel: (value: string) => void;
  onEffort?: (value: string) => void;
  disabled?: boolean;
  modelName?: string;
  effortName?: string;
  describedBy?: string;
  popupAside?: boolean;
  onCustom?: (custom: boolean) => void;
}) {
  const modelId = createUniqueId();
  const customId = createUniqueId();
  const effortId = createUniqueId();
  const [editing, setEditing] = createSignal(false);
  let input: HTMLInputElement | undefined;
  const models = () => props.options?.models ?? [];
  const priceRange = createMemo(() => {
    const prices = models().flatMap((model) =>
      model.output_micros_per_mtok === null
        ? []
        : [model.output_micros_per_mtok],
    );
    return { low: Math.min(...prices), high: Math.max(...prices) };
  });
  const priceHint = (price: number | null) => {
    const { low, high } = priceRange();
    if (price === null || low === high) return;
    if (price === low) return text.cheaper;
    if (price === high) return text.pricier;
  };
  const current = () => models().find((item) => item.id === props.model);
  const selection = () =>
    editing() ? other : props.model ? listed(props.model) : "";
  const efforts = () => {
    const selected = props.model || props.options?.default_model;
    return (
      models().find((item) => item.id === selected)?.efforts ??
      props.options?.efforts ??
      []
    );
  };
  const availableEfforts = () => {
    const available = efforts();
    const saved = props.effort;
    return saved && !available.includes(saved)
      ? [...available, saved]
      : available;
  };
  const chooseModel = (value: string) => {
    const custom = value === other;
    setEditing(custom);
    props.onCustom?.(custom);
    props.onModel(custom ? "" : value.slice(6));
    if (custom) onSettled(() => input?.focus());
  };
  return (
    <>
      <div class="single-agent-field">
        <label for={modelId}>{text.model}</label>
        <Dropdown
          id={modelId}
          label={text.model}
          describedBy={props.describedBy}
          popupAside={props.popupAside}
          value={selection()}
          options={[
            {
              value: "",
              label: props.options?.default_model
                ? text.namedDefault(props.options.default_model)
                : text.default,
            },
            ...models().map((model) => ({
              value: listed(model.id),
              label: model.id,
              hint: priceHint(model.output_micros_per_mtok),
              title:
                model.output_micros_per_mtok === null
                  ? undefined
                  : text.outputRate(model.output_micros_per_mtok / 1_000_000),
            })),
            ...(props.model && !editing() && !current()
              ? [
                  {
                    value: listed(props.model),
                    label: props.model,
                    disabled: true,
                  },
                ]
              : []),
            { value: other, label: text.other },
          ]}
          onChange={chooseModel}
          disabled={props.disabled}
        />
        <Show when={editing()}>
          <label for={customId}>{text.custom}</label>
          <input
            ref={(element) => (input = element)}
            id={customId}
            class="role-input"
            name={props.modelName}
            value={props.model}
            maxlength={200}
            autocomplete="off"
            spellcheck={false}
            required
            disabled={props.disabled}
            onInput={(event) => props.onModel(event.currentTarget.value)}
          />
        </Show>
        <Show when={!editing() && props.modelName}>
          <input type="hidden" name={props.modelName} value={props.model} />
        </Show>
      </div>
      <Show when={props.onEffort && availableEfforts().length > 0}>
        <div class="single-agent-field">
          <label for={effortId}>{text.effort}</label>
          <Dropdown
            id={effortId}
            label={text.effort}
            name={props.effortName}
            value={props.effort ?? ""}
            options={[
              { value: "", label: text.default },
              ...availableEfforts().map((level) => ({
                value: level,
                label: effortLabel(level),
              })),
            ]}
            onChange={(value) => props.onEffort?.(value)}
            disabled={props.disabled}
          />
        </div>
      </Show>
    </>
  );
}
