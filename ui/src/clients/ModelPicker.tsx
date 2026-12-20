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
import { modelName, resolveClaudeAlias } from "./model-name";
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

export function createModelOptions(
  actions: () => AccountActions | null,
  scope: () => Args<"account.model_options"> | undefined,
) {
  const [options, setOptions] =
    createSignal<Common_account_model_options_result>();
  const [refreshing, setRefreshing] = createSignal(false);
  const [refreshNotice, setRefreshNotice] = createSignal("");
  const selection = createMemo(scope, {
    equals: (previous, next) =>
      previous?.client === next?.client &&
      previous?.account_id === next?.account_id &&
      previous?.project_id === next?.project_id &&
      previous?.role_id === next?.role_id,
  });
  let picker: { open: () => void; refresh: () => void } | undefined;
  createEffect(
    () => ({ actions: actions(), scope: selection() }),
    ({ actions, scope }) => {
      setOptions(undefined);
      setRefreshing(false);
      setRefreshNotice("");
      if (!actions || !scope) return;
      let current = true;
      let reading = false;
      let opened = false;
      let busy = false;

      const refresh = async (mode: "if_stale" | "force") => {
        const catalog = options()?.catalog;
        const id = catalog?.account_id;
        if (!current || busy || !id || !catalog.refreshable) return;
        busy = true;
        setRefreshNotice("");
        setRefreshing(true);
        try {
          const result = await actions.refreshModelOptions({
            client: scope.client,
            account_id: id,
            mode,
          });
          if (current && result.catalog.account_id === id) {
            setOptions(result);
            if (result.refresh_throttled && mode === "force") {
              setRefreshNotice(text.tryLater);
            } else if (result.catalog.status === "ready") {
              setRefreshNotice(text.refreshed);
            } else if (result.catalog.status !== "offline") {
              setRefreshNotice(text.refreshFailed);
            }
          }
        } catch {
          if (current) setRefreshNotice(text.refreshFailed);
        } finally {
          busy = false;
          if (current) setRefreshing(false);
        }
      };

      const read = async () => {
        if (reading || busy) return;
        reading = true;
        try {
          const result = await actions.modelOptions(scope);
          if (!current) return;
          setOptions(result);
          if (
            opened &&
            (result.catalog?.status === "stale" ||
              result.catalog?.status === "offline" ||
              result.catalog?.status === "unavailable")
          ) {
            void refresh("if_stale");
          }
        } catch {
          // A disconnected core leaves Default and custom model entry usable.
        } finally {
          reading = false;
          opened = false;
        }
      };
      picker = {
        open: () => {
          opened = true;
          void read();
        },
        refresh: () => void refresh("force"),
      };
      void read();
      return () => {
        current = false;
        picker = undefined;
      };
    },
  );
  return {
    options,
    refreshing,
    refreshNotice,
    open: () => picker?.open(),
    refresh: () => picker?.refresh(),
  };
}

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
  const options = () => props.live?.options() ?? props.options;
  const models = () => options()?.models ?? [];
  const defaultModel = () => options()?.default_model;
  const catalog = () => options()?.catalog;
  const catalogLabel = () => {
    const list = catalog();
    if (!list) return "";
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
            props.live?.refreshNotice() === text.tryLater
          }
        >
          <div>{text.tryLater}</div>
        </Show>
        <span class="visually-hidden">{props.live?.refreshNotice()}</span>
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
    const selected = selectedModel() || defaultModel();
    return (
      models().find((item) => item.id === selected)?.efforts ??
      options()?.efforts ??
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
          onOpen={props.live?.open}
          footer={props.live ? () => catalog() && footer() : undefined}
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
