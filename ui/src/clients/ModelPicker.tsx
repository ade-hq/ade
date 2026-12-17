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
import { modelName } from "./model-name";

const text = strings.modelPicker;
const other = "other";
const listed = (model: string) => `model:${model}`;

export function effortLabel(value: string) {
  if (!value) return text.default;
  return Object.hasOwn(text.levels, value)
    ? text.levels[value as keyof typeof text.levels]
    : value;
}

export function createModelOptions(
  actions: () => AccountActions | null,
  scope: () => Args<"account.model_options"> | undefined,
) {
  const [options, setOptions] =
    createSignal<Common_account_model_options_result>();
  const selection = createMemo(scope, {
    equals: (previous, next) =>
      previous?.client === next?.client &&
      previous?.account_id === next?.account_id &&
      previous?.project_id === next?.project_id &&
      previous?.role_id === next?.role_id,
  });
  createEffect(
    () => ({ actions: actions(), scope: selection() }),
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
  anchored?: boolean;
  onCustom?: (custom: boolean) => void;
}) {
  const modelId = createUniqueId();
  const customId = createUniqueId();
  const effortId = createUniqueId();
  const [editing, setEditing] = createSignal(false);
  let input: HTMLInputElement | undefined;
  const models = () => props.options?.models ?? [];
  const defaultModel = () => props.options?.default_model;
  const defaultPrice = createMemo(
    () =>
      models().find((model) => model.id === defaultModel())
        ?.output_micros_per_mtok ?? null,
  );
  const priceHint = (id: string, price: number | null) => {
    const baseline = defaultPrice();
    if (id === defaultModel() || price === null || baseline === null) return;
    if (price === baseline) return text.samePrice;
    if (price === 0) return text.free;
    if (baseline === 0) return text.paid;
    const factor = Math.max(price, baseline) / Math.min(price, baseline);
    return text.priceDifference(price > baseline, factor);
  };
  const priceTitle = (price: number | null) =>
    price === null ? undefined : text.outputRate(price / 1_000_000);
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
          anchored={props.anchored}
          value={selection()}
          options={[
            {
              value: "",
              label: props.options?.default_model
                ? text.namedDefault(modelName(props.options.default_model))
                : text.default,
              title: priceTitle(defaultPrice()),
              description: defaultModel() ?? undefined,
            },
            ...models().map((model) => ({
              value: listed(model.id),
              label: modelName(model.id),
              hint: priceHint(model.id, model.output_micros_per_mtok),
              title: priceTitle(model.output_micros_per_mtok),
              description: model.id,
            })),
            ...(props.model && !editing() && !current()
              ? [
                  {
                    value: listed(props.model),
                    label: modelName(props.model),
                    description: props.model,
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
            anchored={props.anchored}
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
