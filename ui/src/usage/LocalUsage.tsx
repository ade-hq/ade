import { For, Show } from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import type { Common_UsageLocalRow } from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.usage.local;

export function LocalUsage(props: {
  rows: readonly Common_UsageLocalRow[] | undefined;
  showUnknown?: boolean;
}) {
  return (
    <Show when={props.rows?.length}>
      <section class="usage-under" data-local-usage aria-label={text.title}>
        <h3>{text.title}</h3>
        <p class="muted">{text.noCharge}</p>
        <ul class="usage-local-rows">
          <For each={props.rows}>
            {(row) => (
              <li class="usage-part">
                <span class="usage-key">
                  <ClientMark client={row.client} />
                  <span class="usage-local-name" translate="no">
                    {row.model}
                  </span>
                </span>
                <span class="usage-count">
                  {strings.overview.spend.tokens(row.counted_tokens)}
                </span>
                <span class="usage-sub muted usage-local-name" translate="no">
                  {row.engine}
                </span>
              </li>
            )}
          </For>
        </ul>
        <Show when={props.showUnknown}>
          <p class="muted">{text.otherLocation}</p>
        </Show>
      </section>
    </Show>
  );
}
