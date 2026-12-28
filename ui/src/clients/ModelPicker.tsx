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
import {
  clientEfforts,
  defaultName,
  entryName,
  modelEfforts,
  modelEntry,
} from "./model-entry";
import { modelName } from "./model-name";
import type { Hold } from "../shell/press";
import { createModelOptions, heldModelOptions } from "./model-options";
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

export { createModelOptions, heldModelOptions };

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
  const accountClient = {
    claude: "claude_code",
    codex: "codex",
    qwen: "qwen_code",
    antigravity: "antigravity",
  } as const;
  return {
    default_model: models[0] ?? null,
    models: models.map((id) => ({
      id,
      output_micros_per_mtok: null,
      efforts: null,
    })),
    efforts: [...clientEfforts[accountClient[client]]],
  };
}

export function ModelPicker(props: {
  options?: Common_account_model_options_result;
  model: string;
  effort?: string;
  onModel: (value: string) => void;
  onEffort?: (value: string) => void;
  disabled?: boolean;
  /** The plan sets both: they stand locked, and a choice made here comes back after it. */
  planned?: boolean;
  /** The plan gives the model where none is named here. */
  plan?: { name?: string };
  modelName?: string;
  effortName?: string;
  describedBy?: string;
  live?: ReturnType<typeof createModelOptions> & { hold?: Hold };
  anchored?: boolean;
  roleLayout?: boolean;
  launchOrder?: boolean;
  onCustom?: (custom: boolean) => void;
  /**
   * ADE-817: for a form where «Default» starts nothing. With no models to list, the identifier is
   * typed at once, with this line under it, and no list or footer stands beside it.
   */
  typedHint?: string;
}) {
  const modelId = createUniqueId();
  const customId = createUniqueId();
  const effortId = createUniqueId();
  const typedHintId = createUniqueId();
  const catalogHintId = createUniqueId();
  const defaultHintId = createUniqueId();
  const launchOrderHintId = createUniqueId();
  const refreshFailedId = createUniqueId();
  const offlineId = createUniqueId();
  const tryLaterId = createUniqueId();
  const [typing, setEditing] = createSignal(false);
  const editing = () => typing() && !props.planned;
  const chosen = () => (props.planned ? "" : props.model);
  const chosenEffort = () => (props.planned ? "" : props.effort);
  const disabled = () => props.disabled || props.planned;
  const [effortFocused, setEffortFocused] = createSignal(false);
  const [refreshFocused, setRefreshFocused] = createSignal(false);
  // A press elsewhere takes the focus: what stands for it goes after the press.
  const hold: Hold = props.live?.hold ?? ((read) => read);
  const effortKept = hold(effortFocused);
  const refreshKept = hold(refreshFocused);
  let input: HTMLInputElement | undefined;
  const options = () => (props.live ? props.live.options() : props.options);
  const catalog = () => options()?.catalog;
  // Unnegotiated and bundled lists cannot establish live options.
  const source = () => {
    const list = catalog();
    if (list?.source !== "ade_builtin" && list?.status !== "unavailable")
      return list?.source;
  };
  const sourcedOptions = () =>
    !props.live || source() ? options() : undefined;
  const models = () => sourcedOptions()?.models ?? [];
  const defaultModel = () =>
    options()?.default_model_source
      ? options()?.default_model
      : sourcedOptions()?.default_model;
  const typedOnly = () =>
    props.typedHint !== undefined && models().length === 0;
  const canRefresh = () =>
    !!props.live &&
    !!catalog()?.refreshable &&
    catalog()?.source !== "ade_builtin";
  const catalogLabel = () => {
    const list = catalog();
    if (!list) return props.live?.unavailable() ? text.unavailable : "";
    if (list.set_by_organization) return text.organization;
    const from = source();
    if (!from) return text.unavailable;
    if (from === "documented") return text.documented;
    const client = props.live?.client();
    const program = client && strings.accounts.clients[client];
    if (from === "configured") return text.configured(program);
    if (list.fetched_at) return text.listAsOf(catalogTime(list.fetched_at));
    if (from === "vendor_cache") return text.cached(program);
    return from === "vendor_api" ? text.provider : text.client(program);
  };
  const refreshNotice = () => {
    const notice = props.live?.refreshNotice();
    return notice ? text[notice] : "";
  };
  const catalogHint = () => props.live && !props.planned && catalogLabel();
  const refreshFailed = () => props.live?.unrefreshed();
  const offline = () => source() && catalog()?.status === "offline";
  const tryLater = () =>
    options()?.refresh_throttled && props.live?.refreshNotice() === "tryLater";
  const footer = () => (
    <div class="model-catalog-footer">
      <Show when={defaultHint()}>
        {(hint) => <div id={defaultHintId}>{hint()}</div>}
      </Show>
      <div class="model-catalog-status">
        <span
          id={catalogHintId}
          role="status"
          class={
            source() === "documented" ? "model-catalog-documented" : undefined
          }
        >
          <span>{catalogLabel()}</span>
          <Show
            when={
              !source() && catalogLabel() && !catalog()?.set_by_organization
            }
          >{`. ${text.fallback}`}</Show>
        </span>
        <Show when={canRefresh() || refreshKept()}>
          <button
            type="button"
            class="model-catalog-refresh"
            aria-disabled={
              !canRefresh() || props.live?.refreshing() || props.disabled
                ? "true"
                : undefined
            }
            onFocus={() => setRefreshFocused(true)}
            onBlur={() => setRefreshFocused(false)}
            onClick={() => {
              if (canRefresh() && !props.disabled) props.live?.refresh();
            }}
          >
            {props.live?.refreshing() ? text.refreshing : text.refresh}
          </button>
        </Show>
        {/* Beside the button, which is tall enough for its two lines, so a
            low window loses no row of the list to it. */}
        <span
          id={refreshFailedId}
          role="status"
          class="model-catalog-unrefreshed"
          data-said={refreshFailed() ? "" : undefined}
        >
          {refreshFailed() ? text.refreshFailed : ""}
        </span>
      </div>
      <div role="status">
        <Show when={offline()}>
          <div id={offlineId}>{text.offline}</div>
        </Show>
        <Show when={tryLater()}>
          <div id={tryLaterId}>{text.tryLater}</div>
        </Show>
        {/* The sentence beside the button says it where it stands, so it is
            said once. */}
        <span class="visually-hidden">
          {refreshFailed() ? "" : refreshNotice()}
        </span>
      </div>
    </div>
  );
  const entryOf = (model: string | null | undefined) =>
    modelEntry(models(), model);
  const defaultEntry = () => entryOf(defaultModel());
  const defaultPrice = createMemo(
    () => defaultEntry()?.output_micros_per_mtok ?? null,
  );
  const priceHint = (id: string, price: number | null) => {
    const baseline = defaultPrice();
    if (price === null) return;
    const kind = catalog()?.account_kind;
    if (kind === "api_key" || kind === "prepaid") {
      return text.outputRate(price / 1_000_000);
    }
    if (kind !== "subscription" || baseline === null) return;
    if (id === defaultModel() || id === defaultEntry()?.id) return;
    if (price === baseline) return text.samePrice;
    if (price === 0) return text.free;
    if (baseline === 0) return text.paid;
    const factor = Math.max(price, baseline) / Math.min(price, baseline);
    return text.priceDifference(price > baseline, factor);
  };
  const current = () => models().find((item) => item.id === chosen());
  const selection = () =>
    editing() ? other : chosen() ? listed(chosen()) : "";
  const efforts = () => {
    const error = catalog()?.error;
    if (
      error?.startsWith("profile_") ||
      error === "auth_required" ||
      error === "access_denied"
    )
      return [];
    return modelEfforts(
      models(),
      chosen() || (editing() || props.plan ? undefined : defaultModel()),
      sourcedOptions()?.efforts,
      props.live?.client(),
    );
  };
  const savedEffort = () => {
    const value = chosenEffort();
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
  // Launch order warns that another account can have a different default.
  // A pending plan has yet to supply the model for this field.
  const namedDefault = () =>
    props.planned || props.plan ? undefined : defaultModel();
  const defaultModelName = () => {
    const model = namedDefault();
    return (
      props.plan?.name ?? (model ? defaultName(models(), model) : undefined)
    );
  };
  const defaultLabel = () => {
    const name = defaultModelName();
    return name ? text.namedDefault(name) : text.default;
  };
  const defaultAccountLabel = () => {
    const id = catalog()?.account_id;
    if (id && options()?.default_model_source === "account_settings")
      return props.live?.accountLabel(id);
  };
  const defaultOrigin = () => {
    if (!namedDefault()) return;
    switch (options()?.default_model_source) {
      case "account_settings": {
        const label = defaultAccountLabel();
        return label ? text.defaultFromAccount(label) : undefined;
      }
      case "project_settings":
        return text.defaultFromProject;
      case "launch_environment":
        return text.defaultFromEnvironment;
    }
  };
  const accountSlot = "\uFFFC";
  const keepAccountName = (message: string, account: string) => {
    const [before, after] = message.split(accountSlot);
    return (
      <>
        {before}
        <span translate="no">{account}</span>
        {after}
      </>
    );
  };
  const originLabel = (origin: string) => {
    const account = defaultAccountLabel();
    return account
      ? keepAccountName(text.defaultFromAccount(accountSlot), account)
      : origin;
  };
  const defaultHint = createMemo(() => {
    const model = namedDefault();
    if (selection() !== "" || !model) return;
    const name = defaultName(models(), model);
    const account = defaultAccountLabel();
    if (account)
      return keepAccountName(
        text.defaultAccountSentence(name, accountSlot),
        account,
      );
    switch (options()?.default_model_source) {
      case "project_settings":
        return text.defaultProjectSentence(name);
      case "launch_environment":
        return `${name}, ${text.defaultFromEnvironment}.`;
    }
  });
  const detailedDefaultLabel = () => {
    const origin = defaultOrigin();
    return origin ? `${defaultLabel()}, ${origin}` : defaultLabel();
  };
  const showLaunchOrder = () =>
    props.launchOrder && !props.planned && !props.plan && selection() === "";
  const identifier = (describedBy?: string) => (
    <input
      ref={(element) => (input = element)}
      id={customId}
      class="role-input"
      name={props.modelName}
      value={chosen()}
      maxlength={200}
      autocomplete="off"
      autocapitalize="off"
      spellcheck={false}
      required
      disabled={disabled()}
      aria-describedby={describedBy}
      onInput={(event) => props.onModel(event.currentTarget.value)}
    />
  );
  /** The identifier alone, under its own name. */
  const typed = () => (
    <div class="single-agent-field">
      <label for={customId}>{text.custom}</label>
      {identifier(typedHintId)}
      <small id={typedHintId} class="muted">
        {props.typedHint}
      </small>
    </div>
  );
  return (
    <Show when={!typedOnly()} fallback={typed()}>
      <div class="single-agent-field">
        <label for={modelId}>{text.model}</label>
        <Dropdown
          class="model-choice"
          id={modelId}
          label={text.model}
          fullValueTitle={props.roleLayout}
          // A list cut after a whole row would not be seen to go on.
          cutRow
          describedBy={
            [
              props.describedBy,
              defaultHint() ? defaultHintId : undefined,
              showLaunchOrder() ? launchOrderHintId : undefined,
              ...(props.roleLayout && catalogHint()
                ? [
                    catalogHintId,
                    refreshFailed() ? refreshFailedId : undefined,
                    offline() ? offlineId : undefined,
                    tryLater() ? tryLaterId : undefined,
                  ]
                : []),
            ]
              .filter(Boolean)
              .join(" ") || undefined
          }
          onOpen={() => props.live?.setOpen("model", true)}
          onClose={() => props.live?.setOpen("model", false)}
          footer={
            props.live
              ? // Where the plan picks the model, the list is no help. An answer
                // changes the words of the line and keeps its button, which
                // can have the focus.
                () => (
                  <Show
                    when={
                      (!props.planned && (catalogLabel() || defaultHint())) ||
                      refreshKept()
                    }
                  >
                    {footer()}
                  </Show>
                )
              : undefined
          }
          // Fixed under the open list, this long sentence leaves a low window
          // one row of names. The footer keeps it for the closed field and
          // for a screen reader.
          tail={() => (
            <Show when={source() === "documented" && !props.planned}>
              <p class="model-catalog-tail" aria-hidden="true">
                {text.documented}
              </p>
            </Show>
          )}
          anchored={props.anchored}
          value={selection()}
          renderLabel={(option, place) => {
            if (option.value) return option.label;
            const name = defaultModelName();
            const origin = place === "row" ? defaultOrigin() : undefined;
            return (
              <>
                {name ? (
                  <>
                    <span class="model-label-prefix">
                      {text.namedDefault("")}
                    </span>
                    <span class="model-label-name">{name}</span>
                  </>
                ) : (
                  text.default
                )}
                {origin && (
                  <>
                    {", "}
                    {originLabel(origin)}
                  </>
                )}
              </>
            );
          }}
          options={[
            {
              value: "",
              label: detailedDefaultLabel(),
              hint: props.plan
                ? undefined
                : priceHint(defaultModel() ?? "", defaultPrice()),
              description: namedDefault() ?? undefined,
            },
            ...models().map((model) => ({
              value: listed(model.id),
              label: entryName(model),
              hint: priceHint(model.id, model.output_micros_per_mtok),
              description: model.id,
            })),
            ...(chosen() && !editing() && !current()
              ? [
                  {
                    value: listed(chosen()),
                    label: modelName(chosen()),
                    // Without a list, or with names alone, there is nothing to
                    // miss it in.
                    hint:
                      source() &&
                      source() !== "documented" &&
                      !entryOf(chosen())
                        ? text.notListed
                        : undefined,
                    description: chosen(),
                    disabled: !entryOf(chosen()),
                  },
                ]
              : []),
            { value: other, label: text.other },
          ]}
          onChange={chooseModel}
          disabled={disabled()}
        />
        <Show when={!props.live && defaultHint()}>
          {(hint) => (
            <small id={defaultHintId} class="muted">
              {hint()}
            </small>
          )}
        </Show>
        <Show when={showLaunchOrder()}>
          <small id={launchOrderHintId} class="muted">
            {text.launchOrderDefault}
          </small>
        </Show>
        <Show when={editing()}>
          <label for={customId}>{text.custom}</label>
          {identifier()}
        </Show>
        <Show when={!editing() && props.modelName}>
          <input type="hidden" name={props.modelName} value={chosen()} />
        </Show>
      </div>
      <Show
        when={
          props.onEffort &&
          (efforts().length > 0 || savedEffort() || effortKept())
        }
      >
        <div
          class="single-agent-field"
          onFocusIn={() => setEffortFocused(true)}
          onFocusOut={(event) => {
            if (
              !(event.relatedTarget instanceof Node) ||
              !event.currentTarget.contains(event.relatedTarget)
            ) {
              setEffortFocused(false);
            }
          }}
        >
          <label for={effortId}>{text.effort}</label>
          <Dropdown
            id={effortId}
            label={text.effort}
            class="model-effort-picker"
            onOpen={() => props.live?.setOpen("effort", true)}
            onClose={() => props.live?.setOpen("effort", false)}
            anchored={props.anchored}
            name={props.effortName}
            value={chosenEffort() ?? ""}
            options={effortOptions()}
            onChange={(value) => props.onEffort?.(value)}
            disabled={disabled()}
          />
        </div>
      </Show>
    </Show>
  );
}
