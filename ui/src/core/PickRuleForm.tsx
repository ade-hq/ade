import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import schema from "../../../contracts/core-ipc/pick-policy.schema.json";
import defaultPolicy from "../../../crates/ade-core/src/pick/default-policy.json";
import { createModelOptions, effortLabel } from "../clients/ModelPicker";
import { modelName } from "../clients/model-name";
import type { AccountActions } from "../data/projects-source";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { ChevronDown, TrashIcon } from "../shell/icons";
import { strings } from "../strings";

const text = strings.core.pickPolicy;
const kinds = schema.$defs.kind.enum as (keyof typeof text.kinds)[];
const clients = schema.$defs.client.enum as Common_AccountClient[];
const efforts = schema.$defs.effort.enum;
const maxTier = schema.$defs.option.properties.tier.maximum;
const modelKey = (client: string, model: string) =>
  JSON.stringify([client, model]);
const shippedTiers = modelTiers(defaultPolicy.kinds);

export type Policy = Record<string, unknown>;

export function isPolicyObject(value: unknown): value is Policy {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export type RuleIssue = {
  kind: string;
  index?: number;
  field?: string;
  message: string;
};

type TierLookup = (client: string, model: string) => number | null;

type Catalogs = ReadonlyMap<
  Common_AccountClient,
  ReturnType<typeof createRuleSuggestions>
>;

function createRuleSuggestions(
  accounts: () => AccountActions | null,
  client: Common_AccountClient,
) {
  const live = createModelOptions(accounts, () => ({ client }));
  const suggestions = createMemo(() => {
    const options = live.options();
    const catalog = options?.catalog;
    if (
      !options ||
      !catalog?.source ||
      catalog.source === "ade_builtin" ||
      catalog.status === "unavailable"
    )
      return;

    const account = accounts()
      ?.list()
      .find(
        (row) =>
          row.client === client &&
          row.is_default &&
          row.id === catalog.account_id &&
          row.kind === catalog.account_kind,
      );
    if (!account) return;
    const label =
      catalog.status === "ready"
        ? text.defaultSuggestions(account.label)
        : text.lastKnownSuggestions(account.label);
    return { options, label };
  });
  return { suggestions, open: live.open };
}

function field(row: Policy, key: string) {
  const value = row[key];
  return typeof value === "string" ? value : "";
}

function validTier(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isInteger(value) &&
    value >= 0 &&
    value <= maxTier
  );
}

function modelTiers(tables: Policy | undefined) {
  const tiers = new Map<string, number | null>();
  for (const kind of kinds) {
    const rows = tables?.[kind];
    if (!Array.isArray(rows)) continue;
    for (const row of rows as unknown[]) {
      if (!isPolicyObject(row) || !validTier(row.tier)) continue;
      const key = modelKey(field(row, "client"), field(row, "model"));
      tiers.set(
        key,
        tiers.has(key) && tiers.get(key) !== row.tier ? null : row.tier,
      );
    }
  }
  return tiers;
}

function RuleRow(props: {
  row: Policy;
  catalogs: Catalogs;
  index: number;
  count: number;
  disabled: boolean;
  issue?: RuleIssue;
  tierFor: TierLookup;
  onChange: (row: Policy) => void;
  onMove: (step: number) => void;
  onRemove: () => void;
}) {
  const id = createUniqueId();
  const client = () => field(props.row, "client");
  const model = () => field(props.row, "model");
  const tier = () =>
    typeof props.row.tier === "number" ? props.row.tier : undefined;
  const effort = () => field(props.row, "effort");
  const catalog = () => props.catalogs.get(client() as Common_AccountClient);
  const suggestions = () => catalog()?.suggestions();
  const models = () => suggestions()?.options.models ?? [];
  // The pick evaluator reads effort suffixes on Antigravity models.
  const encodedEffort = (modelId: string) =>
    client() === "antigravity" &&
    efforts.some((level) => modelId.endsWith("-" + level));
  const availableEfforts = (modelId: string) => {
    if (encodedEffort(modelId)) return [];
    const entry = models().find((entry) => entry.id === modelId);
    if (!entry) return [];
    const levels = entry.efforts ?? suggestions()?.options.efforts ?? [];
    return efforts.filter((level) => levels.includes(level));
  };
  const allowedEfforts = () => availableEfforts(model());
  const savedEffort = () =>
    allowedEfforts().includes(effort()) ? "" : effort();
  const [editingTier, setEditingTier] = createSignal(false);
  const needsTier = () =>
    model() && (editingTier() || !validTier(props.row.tier));
  const missingModel = () => props.issue?.field === "model" && !model();
  const sourceId = id + "-source";
  const describe = () => (props.issue ? id + "-issue" : undefined);
  const describeSuggestions = () => (catalog() ? sourceId : undefined);
  const issueNotice = () => (
    <p
      class="core-error pick-rule-issue"
      id={id + "-issue"}
      role="alert"
      tabindex={-1}
    >
      {missingModel() ? text.chooseModel : props.issue?.message}
    </p>
  );
  const clientOptions = () => [
    { value: "", label: text.chooseClient, disabled: true },
    ...clients.map((value) => ({
      value,
      label: strings.accounts.clients[value],
    })),
    ...(client() && !catalog()
      ? [{ value: client(), label: client(), disabled: true }]
      : []),
  ];
  const modelOptions = () => [
    {
      value: "",
      label:
        suggestions() && !models().length ? text.noModels : text.chooseModel,
      disabled: true,
    },
    ...models().map((entry) => ({
      value: entry.id,
      label: entry.display_name ?? modelName(entry.id),
      description: entry.id,
    })),
    ...(model() && !models().some((entry) => entry.id === model())
      ? [{ value: model(), label: modelName(model()), disabled: true }]
      : []),
  ];
  const effortOptions = () => [
    {
      value: "",
      label: allowedEfforts().length
        ? text.chosenEffort
        : encodedEffort(model())
          ? text.fixedEffort
          : text.noEffortOptions,
    },
    ...allowedEfforts().map((value) => ({ value, label: effortLabel(value) })),
    ...(savedEffort()
      ? [
          {
            value: savedEffort(),
            label: effortLabel(savedEffort()),
            description: strings.ownerPages.states.unavailable,
            disabled: true,
          },
        ]
      : []),
  ];

  return (
    <div
      class="pick-rule-row"
      role="group"
      aria-label={text.row(props.index + 1)}
    >
      <span class="pick-rule-number" aria-hidden="true">
        {props.index + 1}
      </span>
      <div class="pick-rule-field">
        <label for={id + "-client"}>{text.client}</label>
        <Dropdown
          id={id + "-client"}
          label={text.client}
          value={client()}
          options={clientOptions()}
          disabled={props.disabled}
          describedBy={missingModel() ? undefined : describe()}
          onChange={(value) => {
            if (value === client()) return;
            props.onChange({
              ...props.row,
              client: value,
              model: "",
              effort: null,
              tier: null,
            });
          }}
        />
      </div>
      <div class="pick-rule-field">
        <label for={id + "-model"}>{strings.modelPicker.model}</label>
        <Dropdown
          id={id + "-model"}
          label={strings.modelPicker.model}
          class={model() ? undefined : "pick-rule-placeholder"}
          value={model()}
          options={modelOptions()}
          disabled={props.disabled || !catalog()}
          describedBy={describe() ?? describeSuggestions()}
          onOpen={() => catalog()?.open()}
          onChange={(value) => {
            if (value === model()) return;
            props.onChange({
              ...props.row,
              model: value,
              effort: availableEfforts(value).includes(effort())
                ? effort()
                : null,
              tier: props.tierFor(client(), value),
            });
          }}
        />
      </div>
      <div class="pick-rule-field">
        <label for={id + "-effort"}>{strings.modelPicker.effort}</label>
        <Dropdown
          id={id + "-effort"}
          label={strings.modelPicker.effort}
          class={effort() ? undefined : "pick-rule-placeholder"}
          value={effort()}
          options={effortOptions()}
          disabled={props.disabled || !allowedEfforts().length}
          describedBy={
            missingModel() ? undefined : (describe() ?? describeSuggestions())
          }
          onChange={(value) =>
            props.onChange({ ...props.row, effort: value || null })
          }
        />
      </div>
      <div class="pick-rule-actions">
        <button
          class="icon-button quiet"
          type="button"
          data-move="-1"
          aria-label={text.moveUp}
          title={text.moveUp}
          disabled={props.disabled || props.index === 0}
          onClick={() => props.onMove(-1)}
        >
          <ChevronDown />
        </button>
        <button
          class="icon-button quiet"
          type="button"
          data-move="1"
          aria-label={text.moveDown}
          title={text.moveDown}
          disabled={props.disabled || props.index === props.count - 1}
          onClick={() => props.onMove(1)}
        >
          <ChevronDown />
        </button>
        <button
          class="icon-button quiet"
          type="button"
          aria-label={text.removeRule}
          title={text.removeRule}
          disabled={props.disabled || props.count === 1}
          onClick={props.onRemove}
        >
          <TrashIcon />
        </button>
      </div>
      <Show when={catalog()}>
        <p id={sourceId} class="muted pick-rule-source">
          {suggestions()?.label ?? text.suggestionsUnavailable}
        </p>
      </Show>
      <Show when={needsTier()}>
        <div class="pick-rule-tier-input">
          <label for={id + "-tier"}>{text.strength}</label>
          <input
            id={id + "-tier"}
            type="number"
            min={0}
            max={maxTier}
            step={1}
            value={tier() ?? ""}
            disabled={props.disabled}
            aria-describedby={[id + "-tier-help", describe()]
              .filter(Boolean)
              .join(" ")}
            onFocus={() => setEditingTier(true)}
            onBlur={() => setEditingTier(false)}
            onInput={(event) => {
              const value = event.currentTarget.valueAsNumber;
              props.onChange({
                ...props.row,
                tier: Number.isFinite(value) ? value : null,
              });
            }}
          />
          <span class="muted" id={id + "-tier-help"}>
            {text.strengthHelp}
          </span>
        </div>
      </Show>
      <Show when={props.issue}>{issueNotice()}</Show>
    </div>
  );
}

function RuleKind(props: {
  kind: keyof typeof text.kinds;
  rows: unknown;
  catalogs: Catalogs;
  disabled: boolean;
  issue?: RuleIssue;
  tierFor: TierLookup;
  onChange: (rows: unknown[]) => void;
}) {
  const rows = (): unknown[] => (Array.isArray(props.rows) ? props.rows : []);
  const malformed = () =>
    props.rows !== undefined && !Array.isArray(props.rows);
  let details: HTMLDetailsElement | undefined;
  let list: HTMLOListElement | undefined;
  let add: HTMLButtonElement | undefined;
  const [notice, setNotice] = createSignal("");
  const issue = () =>
    props.issue?.kind === props.kind ? props.issue : undefined;
  const rowIssue = (index: number) =>
    issue()?.index === index ? issue() : undefined;
  const kindIssue = () => {
    const problem = issue();
    if (
      problem &&
      (problem.index === undefined || problem.index >= rows().length)
    )
      return problem.message;
  };

  createEffect(issue, (problem) => {
    if (problem && details) {
      details.open = true;
      onSettled(() =>
        details?.querySelector<HTMLElement>(".pick-rule-issue")?.focus(),
      );
    }
  });

  function move(index: number, step: number) {
    const moved = rows().slice();
    const next = index + step;
    [moved[index], moved[next]] = [moved[next], moved[index]];
    props.onChange(moved);
    setNotice(text.moved(index + 1, next + 1));
    onSettled(() => {
      const row = list?.children[next];
      const buttons = row?.querySelectorAll<HTMLButtonElement>(
        "[data-move]:enabled",
      );
      const button = row?.querySelector<HTMLButtonElement>(
        `[data-move="${step}"]:enabled`,
      );
      (button ?? buttons?.[0])?.focus();
    });
  }

  return (
    <details
      class="pick-rule-kind"
      data-pick-kind={props.kind}
      open={props.kind === "standing" || props.kind === "client"}
      ref={(element) => (details = element)}
    >
      <summary>
        <span>{text.kinds[props.kind]}</span>
        <span class="muted">{rows().length}</span>
      </summary>
      <Show when={kindIssue()}>
        <p class="core-error pick-rule-issue" role="alert" tabindex={-1}>
          {kindIssue()}
        </p>
      </Show>
      <Show when={malformed() && !kindIssue()}>
        <p class="muted">{text.editJson}</p>
      </Show>
      <Show when={rows().length}>
        <div class="pick-rule-columns" aria-hidden="true">
          <span>{text.client}</span>
          <span>{strings.modelPicker.model}</span>
          <span>{strings.modelPicker.effort}</span>
        </div>
      </Show>
      <ol class="pick-rule-list" ref={(element) => (list = element)}>
        <For each={rows()} keyed={false}>
          {(row, index) => (
            <li>
              <Show
                when={isPolicyObject(row())}
                fallback={
                  <p
                    class="core-error pick-rule-issue"
                    tabindex={-1}
                    role="alert"
                  >
                    {rowIssue(index)?.message ?? text.editJson}
                  </p>
                }
              >
                <RuleRow
                  row={row() as Policy}
                  catalogs={props.catalogs}
                  index={index}
                  count={rows().length}
                  disabled={props.disabled}
                  issue={rowIssue(index)}
                  tierFor={props.tierFor}
                  onChange={(updated) =>
                    props.onChange(
                      rows().map((item, i) => (i === index ? updated : item)),
                    )
                  }
                  onMove={(step) => move(index, step)}
                  onRemove={() => {
                    props.onChange(rows().filter((_, i) => i !== index));
                    onSettled(() => add?.focus());
                  }}
                />
              </Show>
            </li>
          )}
        </For>
      </ol>
      <button
        type="button"
        ref={(element) => (add = element)}
        disabled={props.disabled || malformed()}
        onClick={() => {
          props.onChange([
            ...rows(),
            { client: "", model: "", effort: null, tier: null },
          ]);
          onSettled(() =>
            list?.lastElementChild
              ?.querySelector<HTMLElement>('[role="combobox"]')
              ?.focus(),
          );
        }}
      >
        {text.addRule}
      </button>
      <span class="visually-hidden" role="status">
        {notice()}
      </span>
    </details>
  );
}

export function PickRuleForm(props: {
  policy: Policy;
  accounts: () => AccountActions | null;
  disabled: boolean;
  issue?: RuleIssue;
  onChange: (policy: Policy) => void;
}) {
  const catalogs = new Map(
    clients.map((client) => [
      client,
      createRuleSuggestions(props.accounts, client),
    ]),
  );
  const tables = () =>
    isPolicyObject(props.policy.kinds) ? props.policy.kinds : undefined;
  const tiers = createMemo(() => modelTiers(tables()));
  const tierFor: TierLookup = (client, model) => {
    const key = modelKey(client, model);
    return shippedTiers.get(key) ?? tiers().get(key) ?? null;
  };

  return (
    <div class="pick-rule-form">
      <Show when={tables()}>
        <p class="muted">{text.ruleOrder}</p>
      </Show>
      <Show when={tables()} fallback={<p class="muted">{text.editJson}</p>}>
        {(tables) => (
          <For each={kinds}>
            {(kind) => (
              <RuleKind
                kind={kind}
                rows={tables()[kind]}
                catalogs={catalogs}
                disabled={props.disabled}
                issue={props.issue}
                tierFor={tierFor}
                onChange={(rows) =>
                  props.onChange({
                    ...props.policy,
                    kinds: { ...tables(), [kind]: rows },
                  })
                }
              />
            )}
          </For>
        )}
      </Show>
      <p class="muted">{text.accountPlan}</p>
    </div>
  );
}
