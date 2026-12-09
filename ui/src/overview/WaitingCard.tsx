// «Ждёт вас»: the team's tasks waiting for the owner's decision, newest first.
// The card shows three at most, so it never grows with the tasks; the count
// says how many there are and the arrow opens «Задачи», where all of them are.
import { For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import {
  ArrowRight,
  InboxIcon,
  QuestionIcon,
  ReviewIcon,
  ShieldIcon,
} from "../shell/icons";
import { strings } from "../strings";
import type { TeamSession } from "../team/session";
import type { WaitingItem, WaitingKind } from "./overview-source";
import { Card, NoData, PlaceLink } from "./parts";
import { waitingItems } from "./team-view";

const text = strings.overview.waiting;

/** Rows the card shows; the rest are behind the arrow. */
const waitingShown = 3;

const kindIcon: Record<WaitingKind, () => JSX.Element> = {
  plan: InboxIcon,
  question: QuestionIcon,
  review: ReviewIcon,
  permission: ShieldIcon,
};

function WaitingRow(props: {
  item: WaitingItem;
  onOpen: (taskId: string) => void;
}) {
  const KindIcon = kindIcon[props.item.kind];
  const label = () => `${text.kind[props.item.kind]}: ${props.item.title}`;
  return (
    <li>
      <button
        type="button"
        class="ov-row ov-waiting-row"
        data-opens={props.item.id}
        title={label()}
        onClick={() => props.onOpen(props.item.id)}
      >
        <KindIcon />
        <span class="ov-row-main">{label()}</span>
        <span class="ov-row-meta">
          {strings.overview.ago(props.item.minutes)}
        </span>
      </button>
    </li>
  );
}

export function WaitingCard(props: {
  session: TeamSession | null;
  allHref: string;
  onAll: () => void;
  onOpen: (taskId: string) => void;
}) {
  const items = () => (props.session ? waitingItems(props.session.team) : []);
  return (
    <Card
      area="waiting"
      title={text.title}
      count={props.session ? items().length : undefined}
      head={
        <Show when={props.session}>
          <PlaceLink
            class="icon-button"
            href={props.allHref}
            onOpen={props.onAll}
            label={text.all}
          >
            <ArrowRight />
          </PlaceLink>
        </Show>
      }
    >
      <Show
        when={props.session}
        fallback={
          <NoData title={strings.page.teamWork.empty} text={text.noTeam} />
        }
      >
        <Show
          when={items().length > 0}
          fallback={<NoData title={text.empty} text={text.emptyText} />}
        >
          <ul class="ov-rows">
            <For each={items().slice(0, waitingShown)}>
              {(item) => <WaitingRow item={item} onOpen={props.onOpen} />}
            </For>
          </ul>
        </Show>
      </Show>
    </Card>
  );
}
