import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import schema from "../../../contracts/core-ipc/pick-policy.schema.json";
import defaultPolicy from "../../../crates/ade-core/src/pick/default-policy.json";
import {
  createModelOptions,
  effortLabel,
  heldModelOptions,
} from "../clients/ModelPicker";
import { entryName, modelEfforts, modelEntry } from "../clients/model-entry";
import { modelFamily, modelName } from "../clients/model-name";
import type { AccountActions } from "../data/projects-source";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { ChevronDown, TrashIcon } from "../shell/icons";
import type { Hold } from "../shell/press";
import { strings } from "../strings";

const text = strings.core.pickPolicy;
const kinds = schema.$defs.kind.enum as (keyof typeof text.kinds)[];
const clients = schema.$defs.client.enum as Common_AccountClient[];
const efforts = schema.$defs.effort.enum;
const minStrength = 1;
const maxStrength = 4;
const modelPattern = new RegExp(schema.$defs.model.pattern);
const manualOption = "manual";
const listedModel = (model: string) => `model:${model}`;
const modelKey = (client: string, model: string) =>
  JSON.stringify([client, model]);
const shippedTiers = modelTiers();

export type Policy = Record<string, unknown>;

export function isPolicyObject(value: unknown): value is Policy {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function sameValue(left: unknown, right: unknown): boolean {
  if (left === right) return true;
  if (Array.isArray(left) && Array.isArray(right))
    return (
      left.length === right.length &&
      left.every((value: unknown, index) => sameValue(value, right[index]))
    );
  if (!isPolicyObject(left) || !isPolicyObject(right)) return false;
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every(
      (key) => Object.hasOwn(right, key) && sameValue(left[key], right[key]),
    )
  );
}

export type RuleIssue = {
  kind: string;
  index?: number;
  field?: string;
  message: string;
};

type Catalogs = ReadonlyMap<
  Common_AccountClient,
  ReturnType<typeof createRuleSuggestions>
>;

function createRuleSuggestions(
  accounts: () => AccountActions | null,
  client: Common_AccountClient,
  hold: Hold,
) {
  const live = heldModelOptions(
    createModelOptions(accounts, () => ({ client })),
    hold,
  );
  const suggestions = createMemo(() => {
    const options = live.options();
    const catalog = options?.catalog;
    // Without a list there is still the reason why an organisation's account has none.
    const listed =
      !!catalog?.source &&
      catalog.source !== "ade_builtin" &&
      catalog.status !== "unavailable";
    if (!options || !catalog || !(listed || catalog.set_by_organization))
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
    const program = strings.accounts.clients[account.client];
    // These names are of no account.
    const label = catalog.set_by_organization
      ? strings.modelPicker.organization
      : catalog.source === "documented"
        ? strings.modelPicker.documented
        : catalog.status === "ready"
          ? text.defaultSuggestions(account.label, program)
          : text.lastKnownSuggestions(account.label, program);
    return { options, label };
  });
  let openMenus = 0;
  return {
    suggestions,
    watch() {
      if (++openMenus === 1) live.setOpen("model", true);
      return () => {
        if (--openMenus === 0) live.setOpen("model", false);
      };
    },
  };
}

function field(row: Policy, key: string) {
  const value = row[key];
  return typeof value === "string" ? value : "";
}

/** Antigravity has models with an effort built into the ID. */
function fixedEffort(client: string, model: string) {
  if (client === "antigravity") {
    return efforts.find((level) => model.endsWith("-" + level));
  }
}

function ruleFamily(client: string, model: string) {
  const level = fixedEffort(client, model);
  return modelFamily(level ? model.slice(0, -level.length - 1) : model);
}

function modelTiers() {
  const exact = new Map<string, number>();
  const family = new Map<string, number>();
  for (const rows of Object.values(defaultPolicy.kinds)) {
    for (const row of rows) {
      exact.set(modelKey(row.client, row.model), row.tier);
      const name = ruleFamily(row.client, row.model);
      if (!name) continue;
      const key = modelKey(row.client, name);
      // Where strength depends on an encoded effort, use the lowest tier for the base family.
      family.set(key, Math.min(family.get(key) ?? row.tier, row.tier));
      const level = fixedEffort(row.client, row.model);
      if (level) family.set(modelKey(row.client, name + "-" + level), row.tier);
    }
  }
  return { exact, family };
}

function knownTier(client: string, model: string) {
  const name = ruleFamily(client, model);
  const level = fixedEffort(client, model);
  return (
    shippedTiers.exact.get(modelKey(client, model)) ??
    (name && level
      ? shippedTiers.family.get(modelKey(client, name + "-" + level))
      : undefined) ??
    (name ? shippedTiers.family.get(modelKey(client, name)) : undefined)
  );
}

function strengthReference(client: string) {
  return client === "codex"
    ? { name: modelName("gpt-6.1-terra"), tier: 2 }
    : { name: modelName("sonnet"), tier: 3 };
}

/** Fill known strengths and reject new tiers outside the guided scale. */
export function prepareRuleStrengths(
  draft: Policy,
  previous: Policy | undefined,
) {
  const tables = draft.kinds;
  const saved = previous?.kinds;
  if (!isPolicyObject(tables)) return;
  for (const [kind, rows] of Object.entries(tables)) {
    if (!Array.isArray(rows)) continue;
    const oldRows = isPolicyObject(saved) ? saved[kind] : undefined;
    for (const row of rows as unknown[]) {
      if (!isPolicyObject(row)) continue;
      const client = field(row, "client");
      if (row.tier == null) {
        const tier = knownTier(client, field(row, "model"));
        if (tier !== undefined) row.tier = tier;
      }
      if (typeof row.tier !== "number") continue;
      if (
        Number.isInteger(row.tier) &&
        row.tier >= minStrength &&
        row.tier <= maxStrength
      )
        continue;
      if (
        Array.isArray(oldRows) &&
        oldRows.some(
          (old: unknown) =>
            isPolicyObject(old) &&
            old.client === row.client &&
            old.model === row.model &&
            old.tier === row.tier,
        )
      )
        continue;
      throw new Error(text.invalidStrength(strengthReference(client).name));
    }
  }
}

type ManualEditor = {
  activeId: () => string | undefined;
  open: (id: string) => boolean;
  close: (id: string) => void;
};

function RuleRow(props: {
  row: Policy;
  catalogs: Catalogs;
  index: number;
  count: number;
  disabled: boolean;
  manualEditor: ManualEditor;
  issue?: RuleIssue;
  onChange: (row: Policy) => void;
  onMove: (step: number) => void;
  onRemove: () => void;
}) {
  const id = createUniqueId();
  const manualHintId = id + "-manual-help";
  const editingManualModel = () =>
    props.manualEditor.activeId() === manualHintId;
  const controlsLocked = () =>
    props.disabled || !!props.manualEditor.activeId();
  const client = () => field(props.row, "client");
  const model = () => field(props.row, "model");
  const tier = () =>
    typeof props.row.tier === "number" ? props.row.tier : undefined;
  const effort = () => field(props.row, "effort");
  const catalog = () => props.catalogs.get(client() as Common_AccountClient);
  const suggestions = () => catalog()?.suggestions();
  const models = () => suggestions()?.options.models ?? [];
  const listed = () => models().find((entry) => entry.id === model());
  const encodedEffort = (modelId: string) => fixedEffort(client(), modelId);
  const tierFor = (modelId: string) =>
    knownTier(client(), modelEntry(models(), modelId)?.resolved_id ?? modelId);
  const availableEfforts = (modelId: string) => {
    if (!modelId || encodedEffort(modelId)) return [];
    const levels = modelEfforts(
      models(),
      modelId,
      suggestions()?.options.efforts,
      client() as Common_AccountClient,
    );
    return efforts.filter((level) => levels.includes(level));
  };
  const allowedEfforts = () => availableEfforts(model());
  const savedEffort = () =>
    allowedEfforts().includes(effort()) ? "" : effort();
  const canClearEffort = () => !!listed() && !!savedEffort();
  const [manualModel, setManualModel] = createSignal("");
  const [invalidModel, setInvalidModel] = createSignal(false);
  let modelInput: HTMLInputElement | undefined;
  let releaseModelMenu: (() => void) | undefined;
  const closeModelMenu = () => {
    releaseModelMenu?.();
    releaseModelMenu = undefined;
  };
  onCleanup(() => {
    closeModelMenu();
    props.manualEditor.close(manualHintId);
  });
  const endManualEdit = () => {
    props.manualEditor.close(manualHintId);
    onSettled(() => document.getElementById(id + "-model")?.focus());
  };
  const changeModel = (value: string, keepEffort = true) => {
    if (value === model()) return;
    props.onChange({
      ...props.row,
      model: value,
      effort:
        keepEffort && availableEfforts(value).includes(effort())
          ? effort()
          : null,
      tier: tierFor(value) ?? null,
    });
  };
  const applyManualModel = () => {
    const value = manualModel();
    if (!editingManualModel() || props.disabled) return;
    if (!modelPattern.test(value)) {
      setInvalidModel(true);
      modelInput?.focus();
      return;
    }
    endManualEdit();
    const knownModel =
      modelEntry(models(), value) || ruleFamily(client(), value);
    changeModel(value, Boolean(knownModel));
  };
  const needsTier = () => Boolean(model()) && tierFor(model()) === undefined;
  const reference = () => strengthReference(client());
  const comparison = () => text.strengthComparison(reference().name);
  const strengthOptions = () => {
    const { tier } = reference();
    return [
      { value: String(tier - 1), label: text.strengthWeaker },
      { value: String(tier), label: text.strengthSame },
      { value: String(tier + 1), label: text.strengthStronger },
    ];
  };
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
      value: listedModel(entry.id),
      label: entryName(entry),
      description: entry.id,
    })),
    ...(model() && !listed()
      ? [
          {
            value: listedModel(model()),
            label: modelName(model()),
            description: model(),
            disabled: true,
          },
        ]
      : []),
    { value: manualOption, label: text.enterModelId },
  ];
  const effortOptions = () => [
    {
      value: "",
      label: allowedEfforts().length
        ? text.chosenEffort
        : canClearEffort()
          ? text.clearEffort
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
          disabled={controlsLocked()}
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
        <Show when={catalog() ?? "no-client"} keyed>
          {(source) => (
            <Dropdown
              id={id + "-model"}
              label={strings.modelPicker.model}
              class={model() ? undefined : "pick-rule-placeholder"}
              value={model() ? listedModel(model()) : ""}
              options={modelOptions()}
              renderLabel={(option) =>
                option.value.startsWith("model:") ? (
                  <span class="model-label-name">{option.label}</span>
                ) : (
                  option.label
                )
              }
              disabled={controlsLocked() || source === "no-client"}
              describedBy={describe() ?? describeSuggestions()}
              onOpen={() => {
                if (typeof source !== "string")
                  releaseModelMenu = source.watch();
              }}
              onClose={closeModelMenu}
              onChange={(value) => {
                if (controlsLocked()) return;
                if (value === manualOption) {
                  setManualModel(model());
                  setInvalidModel(false);
                  if (!props.manualEditor.open(manualHintId)) return;
                  onSettled(() => modelInput?.focus());
                } else {
                  changeModel(value.slice("model:".length));
                }
              }}
            />
          )}
        </Show>
      </div>
      <div class="pick-rule-field">
        <label for={id + "-effort"}>{strings.modelPicker.effort}</label>
        <Dropdown
          id={id + "-effort"}
          label={strings.modelPicker.effort}
          class={effort() ? undefined : "pick-rule-placeholder"}
          value={effort()}
          options={effortOptions()}
          disabled={
            controlsLocked() || (!allowedEfforts().length && !canClearEffort())
          }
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
          disabled={controlsLocked() || props.index === 0}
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
          disabled={controlsLocked() || props.index === props.count - 1}
          onClick={() => props.onMove(1)}
        >
          <ChevronDown />
        </button>
        <button
          class="icon-button quiet"
          type="button"
          aria-label={text.removeRule}
          title={text.removeRule}
          disabled={controlsLocked() || props.count === 1}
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
      <Show when={model() && !listed() && modelName(model()) !== model()}>
        <p class="muted pick-rule-source">
          {text.savedModelId} <bdi title={model()}>{model()}</bdi>
        </p>
      </Show>
      <Show when={editingManualModel()}>
        <div class="pick-rule-model-input">
          <label for={id + "-manual-model"}>{strings.modelPicker.custom}</label>
          <input
            ref={(element) => (modelInput = element)}
            id={id + "-manual-model"}
            type="text"
            value={manualModel()}
            autocomplete="off"
            autocapitalize="off"
            spellcheck={false}
            translate="no"
            disabled={props.disabled}
            aria-invalid={invalidModel() ? "true" : undefined}
            aria-describedby={
              invalidModel()
                ? manualHintId + " " + id + "-invalid-model"
                : manualHintId
            }
            onInput={(event) => {
              setManualModel(event.currentTarget.value);
              setInvalidModel(false);
            }}
            onKeyDown={(event) => {
              if (event.key !== "Enter" && event.key !== "Escape") return;
              event.preventDefault();
              event.stopPropagation();
              if (event.key === "Escape") endManualEdit();
              else applyManualModel();
            }}
          />
          <button
            type="button"
            disabled={props.disabled}
            onClick={applyManualModel}
          >
            {text.useModelId}
          </button>
          <button type="button" onClick={endManualEdit}>
            {text.cancelModelId}
          </button>
          <p id={manualHintId} class="muted pick-rule-model-hint">
            {text.finishModelId}
          </p>
          <Show when={invalidModel()}>
            <p
              id={id + "-invalid-model"}
              class="core-error pick-rule-issue"
              role="alert"
            >
              {text.invalidModelId}
            </p>
          </Show>
        </div>
      </Show>
      <Show when={needsTier()}>
        <div class="pick-rule-tier-input">
          <label for={id + "-tier"}>{comparison()}</label>
          <Dropdown
            id={id + "-tier"}
            label={comparison()}
            value={String(tier() ?? "")}
            options={strengthOptions()}
            allowEmpty={text.chooseStrength}
            disabled={controlsLocked()}
            describedBy={describe()}
            onChange={(value) =>
              props.onChange({ ...props.row, tier: Number(value) })
            }
          />
        </div>
      </Show>
      <Show when={props.issue}>{issueNotice()}</Show>
    </div>
  );
}

function RuleKind(props: {
  kind: keyof typeof text.kinds;
  rows: unknown;
  /** The release's own list. Absent from an older core. */
  release: unknown;
  catalogs: Catalogs;
  disabled: boolean;
  manualEditor: ManualEditor;
  issue?: RuleIssue;
  onChange: (rows: unknown[]) => void;
}) {
  const controlsLocked = () =>
    props.disabled || !!props.manualEditor.activeId();
  const rows = (): unknown[] => (Array.isArray(props.rows) ? props.rows : []);
  const malformed = () =>
    props.rows !== undefined && !Array.isArray(props.rows);
  const releaseRows = () =>
    Array.isArray(props.release) &&
    Array.isArray(props.rows) &&
    !sameValue(props.rows, props.release)
      ? (props.release as unknown[])
      : undefined;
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
    if (controlsLocked()) return;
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
      <summary
        aria-disabled={props.manualEditor.activeId() ? "true" : undefined}
        onClick={(event) => {
          if (props.manualEditor.activeId()) event.preventDefault();
        }}
      >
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
                  manualEditor={props.manualEditor}
                  issue={rowIssue(index)}
                  onChange={(updated) =>
                    props.onChange(
                      rows().map((item, i) => (i === index ? updated : item)),
                    )
                  }
                  onMove={(step) => move(index, step)}
                  onRemove={() => {
                    if (controlsLocked()) return;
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
        disabled={controlsLocked() || malformed()}
        onClick={() => {
          if (controlsLocked()) return;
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
      <Show when={releaseRows()}>
        {(release) => (
          <div class="pick-rule-own">
            <p class="muted">{text.ownList}</p>
            <button
              class="quiet"
              type="button"
              disabled={controlsLocked()}
              onClick={() => {
                if (controlsLocked()) return;
                props.onChange(release());
                onSettled(() => add?.focus());
              }}
            >
              {text.releaseList}
            </button>
          </div>
        )}
      </Show>
      <span class="visually-hidden" role="status">
        {notice()}
      </span>
    </details>
  );
}

export function PickRuleForm(props: {
  policy: Policy;
  /** The tables of the running release. */
  release?: Policy;
  accounts: () => AccountActions | null;
  disabled: boolean;
  manualEditor: ManualEditor;
  issue?: RuleIssue;
  /** Keeps the rows as they are drawn while the form is pressed. */
  hold: Hold;
  onChange: (policy: Policy) => void;
}) {
  const catalogs = new Map(
    clients.map((client) => [
      client,
      createRuleSuggestions(props.accounts, client, props.hold),
    ]),
  );
  const tables = () =>
    isPolicyObject(props.policy.kinds) ? props.policy.kinds : undefined;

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
                release={props.release?.[kind]}
                catalogs={catalogs}
                disabled={props.disabled}
                manualEditor={props.manualEditor}
                issue={props.issue}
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
