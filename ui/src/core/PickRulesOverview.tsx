import { For, Show, createMemo } from "solid-js";
import type { AccountActions } from "../data/projects-source";
import { effortLabel } from "../clients/ModelPicker";
import { entryName, modelEntry } from "../clients/model-entry";
import { modelName } from "../clients/model-name";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  isPolicyObject,
  ruleGroups,
  type Policy,
  type RuleCatalogs,
  type RuleKindId,
} from "./PickRuleForm";

const text = strings.core.pickPolicy;

export function PickRulesOverview(props: {
  tables: Policy;
  catalogs: RuleCatalogs;
  accounts: () => AccountActions | null;
  onSetModel: (kind: RuleKindId) => void;
}) {
  const connected = createMemo(
    () =>
      new Set(
        props
          .accounts()
          ?.list()
          .filter(
            ({ sign_in }) =>
              sign_in.state !== "signed_out" && sign_in.state !== "expired",
          )
          .map(({ client }) => client),
      ),
  );
  const rows = (kind: RuleKindId) => {
    const list = props.tables[kind];
    if (!Array.isArray(list)) return [];
    return (list as unknown[])
      .flatMap((row) => {
        if (!isPolicyObject(row) || typeof row.model !== "string") return [];
        const client = row.client as Common_AccountClient;
        if (!connected().has(client)) return [];
        const options = props.catalogs.get(client)?.suggestions()?.options;
        const entry = modelEntry(options?.models ?? [], row.model);
        const model = entry ? entryName(entry) : modelName(row.model);
        const effort =
          typeof row.effort === "string" ? effortLabel(row.effort) : undefined;
        return [{ model, program: strings.accounts.clients[client], effort }];
      })
      .slice(0, 2);
  };

  const missingRule = (kind: RuleKindId) => (
    <div class="pick-overview-missing">
      <span>{text.noConnectedRule}</span>
      <button
        class="quiet"
        type="button"
        onClick={() => props.onSetModel(kind)}
      >
        {text.setModel}
      </button>
    </div>
  );

  return (
    <div class="pick-rules-overview">
      <p class="muted">{text.automaticHelp}</p>
      <For each={Object.keys(ruleGroups) as (keyof typeof ruleGroups)[]}>
        {(group) => {
          const firstKind = ruleGroups[group][0];
          const firstModel = () => rows(firstKind)[0]?.model;
          return (
            <div class="pick-rule-group">
              <details class="pick-overview-disclosure">
                <summary>
                  <span>
                    <strong>{text.groups[group].label}</strong>
                    <small class="muted">{text.groups[group].help}</small>
                  </span>
                  <Show when={firstModel()}>
                    {(model) => (
                      <span class="pick-overview-model">
                        <bdi>{model()}</bdi>
                      </span>
                    )}
                  </Show>
                  <span class="muted">{strings.modelPicker.details}</span>
                </summary>
                <div class="pick-overview-kinds">
                  <For each={ruleGroups[group]}>
                    {(kind) => (
                      <section>
                        <h5>{text.kinds[kind]}</h5>
                        <p class="muted">{text.kindHelp[kind]}</p>
                        <Show
                          when={rows(kind).length}
                          fallback={missingRule(kind)}
                        >
                          <dl class="pick-overview-order">
                            <For each={rows(kind)}>
                              {(row, index) => (
                                <>
                                  <dt>
                                    {index() === 0
                                      ? text.firstInRules
                                      : text.nextInRules}
                                  </dt>
                                  <dd>
                                    <bdi>{row.model}</bdi>
                                    <span class="muted"> · {row.program}</span>
                                    <Show when={row.effort}>
                                      {(effort) => (
                                        <span class="muted"> · {effort()}</span>
                                      )}
                                    </Show>
                                  </dd>
                                </>
                              )}
                            </For>
                          </dl>
                        </Show>
                      </section>
                    )}
                  </For>
                </div>
              </details>
              <Show when={!firstModel()}>{missingRule(firstKind)}</Show>
            </div>
          );
        }}
      </For>
    </div>
  );
}
