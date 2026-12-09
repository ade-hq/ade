// «Деплой (сервер)»: a row that opens in place, shown only for a project with
// a deploy set up. «Скрыть блок» removes it from the overview; the switch in
// «Настройки» brings it back (docs/product.md: the deploy block can be hidden).
import { Show, createUniqueId } from "solid-js";
import { ChevronDown, ServerIcon } from "../shell/icons";
import { strings } from "../strings";
import type { DeployTarget } from "./overview-source";

const text = strings.overview.deploy;

export function DeployRow(props: {
  target: DeployTarget;
  expanded: boolean;
  onToggle: () => void;
  onHide: () => void;
}) {
  const titleId = createUniqueId();
  const summaryId = createUniqueId();
  const panelId = createUniqueId();
  return (
    <section
      class="ov-card ov-deploy ov-disclosure"
      aria-labelledby={titleId}
      data-expanded={props.expanded ? "" : undefined}
    >
      <button
        type="button"
        class="ov-disclosure-hit"
        aria-expanded={props.expanded ? "true" : "false"}
        aria-controls={panelId}
        aria-labelledby={titleId}
        aria-describedby={summaryId}
        onClick={() => props.onToggle()}
      />
      <div class="ov-deploy-row">
        <ServerIcon />
        <h3 id={titleId} class="ov-deploy-title">
          {text.title} <span class="qualifier">{text.qualifier}</span>
        </h3>
        <span
          id={summaryId}
          class="ov-deploy-summary"
          translate="no"
          title={props.target.server}
        >
          {props.target.server}
        </span>
        <span class="chevron">
          <ChevronDown />
        </span>
      </div>
      <div id={panelId} class="ov-deploy-panel" hidden={!props.expanded}>
        <Show when={props.expanded}>
          <p class="muted">{text.text}</p>
          <button
            type="button"
            class="ov-button quiet"
            aria-label={text.hideLabel}
            onClick={() => props.onHide()}
          >
            {text.hide}
          </button>
        </Show>
      </div>
    </section>
  );
}
