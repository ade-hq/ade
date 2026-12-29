import {
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { ClientId } from "../team/team-source";
import type {
  Common_AccountClient,
  Common_AccountModelOption,
  Common_account_model_options_result,
} from "../ipc/wire.generated";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { ListIcon } from "../shell/icons";
import { strings } from "../strings";
import {
  clientEfforts,
  defaultName,
  entryName,
  modelEfforts,
  modelEntry,
} from "./model-entry";
import { modelName } from "./model-name";
import {
  catalogueVersions,
  compareVersions,
  encodedModelEffort,
  modelVersionFamily,
} from "./model-versions";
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
  client?: Common_AccountClient;
  /** Rules retain an explicit model and apply literal entries only on confirmation. */
  requiredChoice?: {
    id: string;
    placeholder: string;
    defaultEffort: string;
    efforts: readonly string[];
    onCustom?: () => void;
    onOpen?: () => void;
    onClose?: () => void;
  };
  showEffortHint?: boolean;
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
  const ownModelId = createUniqueId();
  const modelId = () => props.requiredChoice?.id ?? ownModelId;
  const customId = createUniqueId();
  const effortId = createUniqueId();
  const typedHintId = createUniqueId();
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
  const [refreshFocused, setRefreshFocused] = createSignal(false);
  const [effortFocused, setEffortFocused] = createSignal(false);
  // A press elsewhere takes the focus: what stands for it goes after the press.
  const hold: Hold = props.live?.hold ?? ((read) => read);
  const refreshKept = hold(refreshFocused);
  const effortKept = hold(effortFocused);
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
  const client = () => props.live?.client() ?? props.client;
  const models = createMemo(() =>
    catalogueVersions(sourcedOptions()?.models ?? [], client()),
  );
  const [earlier, setEarlier] = createSignal(false);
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
    if (from === "vendor_cache") return text.cached(program);
    return from === "vendor_api" ? text.provider : text.client(program);
  };
  const refreshNotice = () => {
    const notice = props.live?.refreshNotice();
    return notice ? text[notice] : "";
  };
  const refreshFailed = () => props.live?.unrefreshed();
  const failedRefreshLine = () => {
    const at = catalog()?.fetched_at;
    return at ? text.refreshFailedFrom(catalogTime(at)) : text.refreshFailed;
  };
  const offline = () => source() && catalog()?.status === "offline";
  const tryLater = () =>
    options()?.refresh_throttled && props.live?.refreshNotice() === "tryLater";
  const showFallback = () =>
    !source() && catalogLabel() && !catalog()?.set_by_organization;
  const footer = () => (
    <div class="model-catalog-footer">
      <Show when={defaultHint()}>
        {(hint) => <div id={defaultHintId}>{hint()}</div>}
      </Show>
      <div class="model-catalog-status">
        <Show when={!source() || catalog()?.set_by_organization}>
          <span role="status" class="model-catalog-source">
            <span>
              {showFallback()
                ? unavailableReason().replace(/\.$/, "")
                : unavailableReason()}
            </span>
            <Show when={showFallback()}>{`. ${text.fallback}`}</Show>
          </span>
        </Show>
        <Show
          when={
            canRefresh() ||
            refreshKept() ||
            (source() && !catalog()?.set_by_organization)
          }
        >
          <div class="model-catalog-actions">
            <Show when={canRefresh() || refreshKept()}>
              <button
                type="button"
                class="model-catalog-refresh"
                onMouseDown={(event) => event.preventDefault()}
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
            <Show when={source() && !catalog()?.set_by_organization}>
              <details
                class={
                  source() === "documented"
                    ? "model-catalog-details model-catalog-documented"
                    : "model-catalog-details"
                }
              >
                <summary>{text.details}</summary>
                <p>{catalogLabel()}</p>
                <Show when={chosen() && !editing()}>
                  <p>
                    {strings.core.pickPolicy.savedModelId} <bdi>{chosen()}</bdi>
                  </p>
                </Show>
              </details>
            </Show>
          </div>
        </Show>
        {/* Leave the refresh and its notice on the same line in a small window. */}
        <span
          id={refreshFailedId}
          role="status"
          class="model-catalog-unrefreshed"
          data-said={refreshFailed() ? "" : undefined}
        >
          {refreshFailed() ? failedRefreshLine() : ""}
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
  const unavailableReason = () => {
    if (catalog()?.set_by_organization) return text.organization;
    switch (catalog()?.error) {
      case "auth_required":
        return text.signIn;
      case "access_denied":
        return text.accessDenied;
      default:
        return catalogLabel();
    }
  };
  const isFamilyAlias = (id: string, resolved?: string) =>
    !!resolved &&
    id !== resolved &&
    !!modelVersionFamily(client(), id) &&
    modelVersionFamily(client(), id) ===
      modelVersionFamily(client(), resolved) &&
    !/\d/.test(id.replace("[1m]", ""));
  const encodedVersion = (id: string) =>
    client() === "antigravity" ? encodedModelEffort(id) : undefined;
  const effortOrder = (id: string) =>
    clientEfforts.antigravity.indexOf(encodedVersion(id)?.level ?? "");

  const modelGroups = createMemo(() => {
    const groups = new Map<string | undefined, Common_AccountModelOption[]>();
    for (const entry of models()) {
      const family = modelVersionFamily(
        client(),
        entry.resolved_id ?? entry.id,
      );
      const rows = groups.get(family);
      if (rows) rows.push(entry);
      else groups.set(family, [entry]);
    }
    return Array.from(groups, ([family, rows]) => {
      const aliases = rows.filter((entry) =>
        isFamilyAlias(entry.id, entry.resolved_id),
      );
      const versions = new Map<string, [string, Common_AccountModelOption]>();
      for (const entry of rows) {
        if (aliases.includes(entry)) continue;
        const variant = encodedVersion(entry.id);
        const version = variant?.base ?? entry.id;
        const key = variant ? "encoded:" + version : "exact:" + entry.id;
        const previous = versions.get(key)?.[1];
        // Keep the saved variant. For a new choice start at the lowest listed effort.
        if (
          !previous ||
          entry.id === chosen() ||
          (previous.id !== chosen() &&
            effortOrder(entry.id) < effortOrder(previous.id))
        )
          versions.set(key, [version, entry]);
      }
      const ordered = [...versions.values()];
      if (family) ordered.sort(([a], [b]) => compareVersions(b, a));
      const distinct = new Set(ordered.map(([version]) => version));
      return {
        family,
        aliases,
        versions: ordered,
        current: new Set([...distinct].slice(0, 2)),
        hasEarlier: !!family && distinct.size > 2,
      };
    });
  });
  const modelOptions = createMemo(() => {
    const result: DropdownOption<string>[] = [];
    if (
      chosen() &&
      !editing() &&
      !models().some((entry) => entry.id === chosen())
    ) {
      result.push({
        value: listed(chosen()),
        label: modelName(chosen()),
        hint:
          source() && source() !== "documented"
            ? text.notListed
            : props.requiredChoice
              ? text.savedListUnavailable
              : undefined,
        description: chosen(),
        disabled: true,
      });
    }
    for (const { family, aliases, versions, current } of modelGroups()) {
      const familyLabel = family && modelName(family);
      const groupHint =
        family === "claude-opus" && source() !== "documented"
          ? text.opusHint
          : undefined;
      const group =
        familyLabel &&
        familyLabel !== family &&
        (aliases.length || versions.length > 1 || groupHint)
          ? familyLabel
          : undefined;
      for (const alias of aliases) {
        const name = modelName(alias.id);
        const resolved = entryName(alias);
        const version = resolved.startsWith(name + " ")
          ? resolved.slice(name.length + 1)
          : resolved;
        result.push({
          value: listed(alias.id),
          label: text.latestVersion(name, version),
          group,
          groupHint,
          description: alias.id,
          hint: priceHint(alias.id, alias.output_micros_per_mtok),
        });
      }
      for (const [version, entry] of versions) {
        result.push({
          value: listed(entry.id),
          label: version === entry.id ? entryName(entry) : modelName(version),
          group,
          groupHint,
          hint: priceHint(entry.id, entry.output_micros_per_mtok),
          description: entry.id,
          searchOnly:
            !!family &&
            !current.has(version) &&
            !earlier() &&
            entry.id !== chosen(),
        });
      }
    }
    return result;
  });
  const hasEarlier = () => modelGroups().some((group) => group.hasEarlier);
  const encoded = () =>
    !editing() && !props.planned ? encodedVersion(chosen()) : undefined;
  const encodedOptions = () => {
    const selected = encoded();
    if (!selected) return [];
    return models()
      .flatMap((entry) => {
        const variant = encodedVersion(entry.id);
        return variant && variant.base === selected.base
          ? [{ value: entry.id, label: effortLabel(variant.level) }]
          : [];
      })
      .sort((a, b) => effortOrder(a.value) - effortOrder(b.value));
  };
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
    if (encoded() || (props.requiredChoice && !chosen())) return [];
    const levels = modelEfforts(
      models(),
      chosen() || (editing() || props.plan ? undefined : defaultModel()),
      sourcedOptions()?.efforts,
      client(),
    );
    const allowed = props.requiredChoice?.efforts;
    return allowed ? levels.filter((level) => allowed.includes(level)) : levels;
  };
  const savedEffort = () => {
    const value = chosenEffort();
    return value && !efforts().includes(value) ? value : undefined;
  };
  const showEffort = () =>
    props.onEffort &&
    (props.requiredChoice ||
      encoded() ||
      efforts().length ||
      savedEffort() ||
      effortKept());
  const effortOptions = () => {
    const saved = savedEffort();
    return [
      {
        value: "",
        label: props.requiredChoice
          ? !efforts().length && savedEffort()
            ? strings.core.pickPolicy.clearEffort
            : !efforts().length
              ? strings.core.pickPolicy.noEffortOptions
              : props.requiredChoice.defaultEffort
          : text.default,
      },
      ...efforts().map((level) => ({
        value: level,
        label: effortLabel(level),
        hint: level === "ultracode" ? text.ultracodeHint : undefined,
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
    if (disabled()) return;
    const custom = value === other;
    if (custom && props.requiredChoice) {
      props.requiredChoice.onCustom?.();
      return;
    }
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
    if (props.requiredChoice || selection() !== "" || !model) return;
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
        <label for={modelId()}>{text.model}</label>
        <Dropdown
          class="model-choice"
          id={modelId()}
          label={text.model}
          fullValueTitle={props.roleLayout}
          // A list cut after a whole row would not be seen to go on.
          cutRow
          describedBy={
            [
              props.describedBy,
              defaultHint() ? defaultHintId : undefined,
              props.live && !props.planned && offline() ? offlineId : undefined,
              showLaunchOrder() ? launchOrderHintId : undefined,
            ]
              .filter(Boolean)
              .join(" ") || undefined
          }
          describeHints={!!props.requiredChoice}
          search={
            props.planned
              ? undefined
              : {
                  label: text.search,
                  empty: text.noMatches,
                  action: () => (
                    <Show when={hasEarlier()}>
                      <button
                        class="model-earlier"
                        onMouseDown={(event) => event.preventDefault()}
                        type="button"
                        aria-label={
                          earlier() ? text.hideEarlier : text.earlierVersions
                        }
                        title={
                          earlier() ? text.hideEarlier : text.earlierVersions
                        }
                        aria-expanded={earlier() ? "true" : "false"}
                        onClick={() => setEarlier(!earlier())}
                      >
                        <ListIcon />
                        <span class="model-earlier-label" aria-hidden="true">
                          {earlier() ? text.hideEarlier : text.earlierVersions}
                        </span>
                      </button>
                    </Show>
                  ),
                }
          }
          onOpen={() => {
            setEarlier(false);
            props.live?.setOpen("model", true);
            props.requiredChoice?.onOpen?.();
          }}
          onClose={() => {
            props.live?.setOpen("model", false);
            props.requiredChoice?.onClose?.();
          }}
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
          tail={() => (
            <Show when={source() === "documented" && !props.planned}>
              <p class="model-catalog-tail">{text.documented}</p>
            </Show>
          )}
          anchored={props.anchored}
          value={selection()}
          renderLabel={(option, place) => {
            if (option.value) {
              if (place === "field" && option.value.startsWith("model:")) {
                const entry = entryOf(option.value.slice(6));
                if (entry && isFamilyAlias(entry.id, entry.resolved_id))
                  return entryName(entry);
              }
              return option.label;
            }
            if (props.requiredChoice) return option.label;
            const name = defaultModelName();
            const origin = place === "row" ? defaultOrigin() : undefined;
            return (
              <>
                {name ? (
                  <>
                    <span class="model-label-prefix">
                      {text.namedDefault("")}
                    </span>
                    <span class="model-label-name">
                      {name}
                      {origin ? "," : ""}
                    </span>
                  </>
                ) : (
                  text.default
                )}
                {origin && <> {originLabel(origin)}</>}
              </>
            );
          }}
          options={[
            ...(props.requiredChoice
              ? [
                  {
                    value: "",
                    label: props.requiredChoice.placeholder,
                    disabled: true,
                  },
                ]
              : [
                  {
                    value: "",
                    label: detailedDefaultLabel(),
                    hint: props.plan
                      ? undefined
                      : priceHint(defaultModel() ?? "", defaultPrice()),
                    description: namedDefault() ?? undefined,
                  },
                ]),
            ...modelOptions(),
            ...(!props.requiredChoice || props.requiredChoice.onCustom
              ? [
                  {
                    value: other,
                    label: props.requiredChoice
                      ? strings.core.pickPolicy.enterModelId
                      : text.other,
                  },
                ]
              : []),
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
      <Show when={showEffort()}>
        <div
          class="single-agent-field model-effort-field"
          onFocusIn={() => setEffortFocused(true)}
          onFocusOut={(event) => {
            const next = event.relatedTarget;
            if (!(next instanceof Node) || !event.currentTarget.contains(next))
              setEffortFocused(false);
          }}
        >
          <label for={effortId}>{text.effort}</label>
          <Dropdown
            id={effortId}
            label={text.effort}
            class="model-effort-picker"
            describeHints
            onOpen={() => props.live?.setOpen("effort", true)}
            onClose={() => props.live?.setOpen("effort", false)}
            anchored={props.anchored}
            name={encoded() && !chosenEffort() ? undefined : props.effortName}
            value={
              encoded() && !chosenEffort() ? chosen() : (chosenEffort() ?? "")
            }
            options={
              encoded() && !chosenEffort()
                ? encodedOptions().some((option) => option.value === chosen())
                  ? encodedOptions()
                  : [{ value: chosen(), label: effortLabel(encoded()!.level) }]
                : effortOptions()
            }
            onChange={(value) => {
              if (disabled()) return;
              if (encoded() && !chosenEffort()) props.onModel(value);
              else props.onEffort?.(value);
            }}
            disabled={
              disabled() ||
              (!savedEffort() &&
                (props.requiredChoice || !effortKept()) &&
                (encoded() ? encodedOptions().length < 2 : !efforts().length))
            }
          />
        </div>
      </Show>
      <Show
        when={showEffort() && !props.planned && (props.showEffortHint ?? true)}
      >
        <small class="muted model-effort-hint">{text.effortHint}</small>
      </Show>
    </Show>
  );
}
