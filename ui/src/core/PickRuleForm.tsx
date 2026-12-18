import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import schema from "../../../contracts/core-ipc/pick-policy.schema.json";
import { createModelOptions, effortLabel } from "../clients/ModelPicker";
import { modelName } from "../clients/model-name";
import type { AccountActions } from "../data/projects-source";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";

const text = strings.core.pickPolicy;
const kinds = schema.$defs.kind.enum as (keyof typeof text.kinds)[];
const clients = schema.$defs.client.enum as Common_AccountClient[];
const efforts = schema.$defs.effort.enum;

export type Policy = Record<string, unknown>;

export function isPolicyObject(value: unknown): value is Policy {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export type RuleIssue = { kind: string; index?: number; message: string };

type Catalogs = ReadonlyMap<
  Common_AccountClient,
  ReturnType<typeof createModelOptions>
>;

function field(row: Policy, key: string) {
  const value = row[key];
  return typeof value === "string" ? value : "";
}

function RuleRow(props: {
  row: Policy;
  catalogs: Catalogs;
  index: number;
  count: number;
  disabled: boolean;
  issue?: string;
  onChange: (row: Policy) => void;
  onMove: (step: number) => void;
  onRemove: () => void;
}) {
  const id = createUniqueId();
  const client = () => field(props.row, "client");
  const model = () => field(props.row, "model");
  const effort = () => field(props.row, "effort");
  const catalog = () => props.catalogs.get(client() as Common_AccountClient);
  const models = () => catalog()?.options()?.models ?? [];
  const availableEfforts = (modelId: string) =>
    models().find((entry) => entry.id === modelId)?.efforts ??
    catalog()?.options()?.efforts ??
    efforts;
  const describe = () => (props.issue ? id + "-issue" : undefined);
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
        catalog()?.options() && !models().length
          ? text.noModels
          : text.chooseModel,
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
    { value: "", label: text.fixedEffort },
    ...efforts
      .filter(
        (value) =>
          value === effort() || availableEfforts(model()).includes(value),
      )
      .map((value) => ({ value, label: effortLabel(value) })),
    ...(effort() && !efforts.includes(effort())
      ? [{ value: effort(), label: effortLabel(effort()), disabled: true }]
      : []),
  ];

  return (
    <div
      class="pick-rule-row"
      role="group"
      aria-label={text.row(props.index + 1)}
    >
      <div class="pick-rule-fields">
        <div>
          <label for={id + "-client"}>{text.client}</label>
          <Dropdown
            id={id + "-client"}
            label={text.client}
            value={client()}
            options={clientOptions()}
            disabled={props.disabled}
            describedBy={describe()}
            onChange={(value) =>
              props.onChange({
                ...props.row,
                client: value,
                model: "",
                effort: null,
              })
            }
          />
        </div>
        <div>
          <label for={id + "-model"}>{strings.modelPicker.model}</label>
          <Dropdown
            id={id + "-model"}
            label={strings.modelPicker.model}
            value={model()}
            options={modelOptions()}
            disabled={props.disabled || !catalog()}
            describedBy={describe()}
            onOpen={() => catalog()?.open()}
            onChange={(value) =>
              props.onChange({
                ...props.row,
                model: value,
                effort: availableEfforts(value).includes(effort())
                  ? effort()
                  : null,
              })
            }
          />
        </div>
        <div>
          <label for={id + "-effort"}>{strings.modelPicker.effort}</label>
          <Dropdown
            id={id + "-effort"}
            label={strings.modelPicker.effort}
            value={effort()}
            options={effortOptions()}
            disabled={props.disabled || !model()}
            describedBy={describe()}
            onChange={(value) =>
              props.onChange({ ...props.row, effort: value || null })
            }
          />
        </div>
      </div>
      <div class="pick-rule-actions">
        <button
          class="quiet"
          type="button"
          data-move="-1"
          disabled={props.disabled || props.index === 0}
          onClick={() => props.onMove(-1)}
        >
          {text.moveUp}
        </button>
        <button
          class="quiet"
          type="button"
          data-move="1"
          disabled={props.disabled || props.index === props.count - 1}
          onClick={() => props.onMove(1)}
        >
          {text.moveDown}
        </button>
        <button
          class="quiet"
          type="button"
          disabled={props.disabled || props.count === 1}
          onClick={props.onRemove}
        >
          {text.removeRule}
        </button>
      </div>
      <Show when={props.issue}>
        <p
          class="core-error pick-rule-issue"
          id={id + "-issue"}
          role="alert"
          tabindex={-1}
        >
          {props.issue}
        </p>
      </Show>
    </div>
  );
}

function RuleKind(props: {
  kind: keyof typeof text.kinds;
  rows: unknown;
  catalogs: Catalogs;
  disabled: boolean;
  issue?: RuleIssue;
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
    issue()?.index === index ? issue()?.message : undefined;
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
                    {rowIssue(index) ?? text.editJson}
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
            { client: "", model: "", effort: null, tier: 0 },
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
      createModelOptions(props.accounts, () => ({ client })),
    ]),
  );
  const tables = () =>
    isPolicyObject(props.policy.kinds) ? props.policy.kinds : undefined;

  return (
    <div class="pick-rule-form">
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
      <p class="muted">{text.jsonOnly}</p>
    </div>
  );
}
