import {
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { ClientId } from "../team/team-source";
import type { Common_account_model_options_result } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { modelName, resolveClaudeAlias } from "./model-name";
import { createModelOptions } from "./model-options";
import "./model-picker.css";

const text = strings.modelPicker;
const other = "other";
const listed = (model: string) => `model:${model}`;

export function effortLabel(value: string) {
  if (!value) return text.default;
  return Object.hasOwn(text.levels, value)
    ? text.levels[value as keyof typeof text.levels]
    : value;
}

export { createModelOptions };

function catalogTime(value: string) {
  const date = new Date(value);
  const today = new Date();
  const sameDay = date.toDateString() === today.toDateString();
  return new Intl.DateTimeFormat(strings.locale, {
    timeStyle: "short",
    ...(sameDay ? {} : { dateStyle: "short" }),
  }).format(date);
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
  live?: ReturnType<typeof createModelOptions>;
  anchored?: boolean;
  onCustom?: (custom: boolean) => void;
}) {
  const modelId = createUniqueId();
  const customId = createUniqueId();
  const effortId = createUniqueId();
  const [editing, setEditing] = createSignal(false);
  let input: HTMLInputElement | undefined;
  const options = () => (props.live ? props.live.options() : props.options);
  const models = () => options()?.models ?? [];
  const defaultModel = () => options()?.default_model;
  const catalog = () => options()?.catalog;
  const catalogLabel = () => {
    const list = catalog();
    if (!list) return props.live?.unavailable() ? text.unavailable : "";
    if (list.published_on) {
      const date = new Date(list.published_on + "T00:00:00Z");
      return text.builtIn(
        new Intl.DateTimeFormat(strings.locale, {
          dateStyle: "short",
          timeZone: "UTC",
        }).format(date),
      );
    }
    if (list.fetched_at) return text.listAsOf(catalogTime(list.fetched_at));
    if (list.source === "configured") return text.configured;
    if (list.source === "vendor_cache") return text.cached;
    return text.unavailable;
  };
  const refreshNotice = () => {
    const notice = props.live?.refreshNotice();
    return notice ? text[notice] : "";
  };
  const footer = () => (
    <div class="model-catalog-footer">
      <div class="model-catalog-status">
        <span role="status">{catalogLabel()}</span>
        <Show when={catalog()?.refreshable && props.live}>
          <span aria-hidden="true">·</span>
          <button
            type="button"
            class="model-catalog-refresh"
            aria-disabled={
              props.live?.refreshing() || props.disabled ? "true" : undefined
            }
            onClick={() => {
              if (!props.disabled) props.live?.refresh();
            }}
          >
            {props.live?.refreshing() ? text.refreshing : text.refresh}
          </button>
        </Show>
      </div>
      <div role="status">
        <Show when={catalog()?.status === "offline"}>
          <div>{text.offline}</div>
        </Show>
        <Show
          when={
            options()?.refresh_throttled &&
            props.live?.refreshNotice() === "tryLater"
          }
        >
          <div>{text.tryLater}</div>
        </Show>
        <span class="visually-hidden">{refreshNotice()}</span>
      </div>
    </div>
  );
  const defaultPrice = createMemo(
    () =>
      models().find((model) => model.id === defaultModel())
        ?.output_micros_per_mtok ?? null,
  );
  const priceHint = (id: string, price: number | null) => {
    const baseline = defaultPrice();
    if (price === null) return;
    const kind = catalog()?.account_kind;
    if (kind === "api_key" || kind === "prepaid") {
      return text.outputRate(price / 1_000_000);
    }
    if (kind !== "subscription" || id === defaultModel() || baseline === null)
      return;
    if (price === baseline) return text.samePrice;
    if (price === 0) return text.free;
    if (baseline === 0) return text.paid;
    const factor = Math.max(price, baseline) / Math.min(price, baseline);
    return text.priceDifference(price > baseline, factor);
  };
  const alias = createMemo(() =>
    resolveClaudeAlias(
      props.model,
      models().map((item) => item.id),
    ),
  );
  const selectedModel = () => alias()?.id ?? props.model;
  const current = () => models().find((item) => item.id === selectedModel());
  const selection = () =>
    editing() ? other : props.model ? listed(selectedModel()) : "";
  const efforts = () => {
    if (props.live && props.model && !current() && !editing()) return [];
    const selected = selectedModel() || defaultModel();
    return (
      models().find((item) => item.id === selected)?.efforts ??
      options()?.efforts ??
      []
    );
  };
  const savedEffort = () => {
    const value = props.effort;
    return value && !efforts().includes(value) ? value : undefined;
  };
  const effortOptions = () => {
    const saved = savedEffort();
    return [
      { value: "", label: text.default },
      ...efforts().map((level) => ({
        value: level,
        label: effortLabel(level),
      })),
      ...(saved
        ? [
            {
              value: saved,
              label: effortLabel(saved),
              description: strings.ownerPages.states.unavailable,
              disabled: true,
            },
          ]
        : []),
    ];
  };
  const chooseModel = (value: string) => {
    const custom = value === other;
    setEditing(custom);
    props.onCustom?.(custom);
    props.onModel(custom ? "" : value.slice(6));
    if (custom) onSettled(() => input?.focus());
  };
  const defaultLabel = () => {
    const model = defaultModel();
    const resolved = alias();
    return model &&
      !(resolved && (model === resolved.id || model === props.model))
      ? text.namedDefault(modelName(model))
      : text.default;
  };
  return (
    <>
      <div class="single-agent-field">
        <label for={modelId}>{text.model}</label>
        <Dropdown
          id={modelId}
          label={text.model}
          describedBy={props.describedBy}
          onOpen={() => props.live?.setOpen("model", true)}
          onClose={() => props.live?.setOpen("model", false)}
          footer={
            props.live
              ? () => (catalog() || props.live?.unavailable()) && footer()
              : undefined
          }
          anchored={props.anchored}
          value={selection()}
          options={[
            {
              value: "",
              label: defaultLabel(),
              hint: priceHint(defaultModel() ?? "", defaultPrice()),
              description: defaultModel() ?? undefined,
            },
            ...models()
              .filter((model) => !alias() || model.id !== props.model)
              .map((model) => {
                const resolved = alias();
                const notes = [
                  resolved?.id === model.id
                    ? text.latestFamily(resolved.family)
                    : undefined,
                  priceHint(model.id, model.output_micros_per_mtok),
                ];
                return {
                  value: listed(model.id),
                  label: model.display_name ?? modelName(model.id),
                  hint: notes.filter(Boolean).join(" · "),
                  description: model.id,
                };
              }),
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
            autocapitalize="off"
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
      <Show when={props.onEffort && (efforts().length > 0 || savedEffort())}>
        <div class="single-agent-field">
          <label for={effortId}>{text.effort}</label>
          <Dropdown
            id={effortId}
            label={text.effort}
            class="model-effort-picker"
            onOpen={() => props.live?.setOpen("effort", true)}
            onClose={() => props.live?.setOpen("effort", false)}
            anchored={props.anchored}
            name={props.effortName}
            value={props.effort ?? ""}
            options={effortOptions()}
            onChange={(value) => props.onEffort?.(value)}
            disabled={props.disabled}
          />
        </div>
      </Show>
    </>
  );
}
