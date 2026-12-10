// «Деплой (сервер)»: a row that opens in place, shown only for a project with
// a deploy set up. «Скрыть блок» removes it from the overview; the switch in
// «Настройки» brings it back (docs/product.md: the deploy block can be hidden).
import { ServerIcon } from "../shell/icons";
import { strings } from "../strings";
import type { DeployTarget } from "./overview-source";
import { RowBlock } from "./parts";

const text = strings.overview.deploy;

export function DeployRow(props: {
  target: DeployTarget;
  expanded: boolean;
  onToggle: () => void;
  onHide: () => void;
}) {
  return (
    <RowBlock
      area="deploy"
      icon={<ServerIcon />}
      title={text.title}
      qualifier={text.qualifier}
      summary={props.target.server}
      literal
      expanded={props.expanded}
      onToggle={props.onToggle}
    >
      <div class="ov-deploy-panel">
        <p class="muted">{text.text}</p>
        <button
          type="button"
          class="ov-button quiet"
          aria-label={text.hideLabel}
          onClick={() => props.onHide()}
        >
          {text.hide}
        </button>
      </div>
    </RowBlock>
  );
}
