// «Ждёт вас»: the approvals agents need (control.md section 10), then the
// team's tasks waiting for the owner's decision, each newest first. The card
// previews three of each. The arrow opens «Задачи».
import { For, Show, createMemo } from "solid-js";
import type { JSX } from "@solidjs/web";
import {
  ArrowRight,
  InboxIcon,
  QuestionIcon,
  ReviewIcon,
  ShieldIcon,
} from "../shell/icons";
import { pendingApprovals } from "../core/approvals";
import {
  ApprovalRows,
  KeptConsents,
  keptConsents,
  useControlActions,
} from "../core/ApprovalRows";
import { strings } from "../strings";
import type { TeamSession } from "../team/session";
import type { WaitingItem, WaitingKind } from "./overview-source";
import { Card, ListPreview, NoData, PlaceLink } from "./parts";
import { waitingItems } from "./team-view";

const text = strings.overview.waiting;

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
  projectId: string;
  session: TeamSession | null;
  allHref: string;
  onAll: () => void;
  onOpen: (taskId: string) => void;
}) {
  const items = () => (props.session ? waitingItems(props.session.team) : []);
  const control = useControlActions();
  const approvals = createMemo(() => {
    const actions = control();
    return actions
      ? pendingApprovals(actions.approvals(), props.projectId)
      : [];
  });
  // A project without a team says «Пока пусто» until an approval of role
  // control waits in it or a consent is kept for it; then the card shows them.
  const shown = () =>
    Boolean(props.session) ||
    approvals().length > 0 ||
    keptConsents(props.projectId).length > 0;
  return (
    <Card
      area="waiting"
      title={text.title}
      count={shown() ? items().length + approvals().length : undefined}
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
        when={shown()}
        fallback={
          <NoData title={strings.page.teamWork.empty} text={text.noTeam} />
        }
      >
        <Show
          when={
            items().length +
              approvals().length +
              keptConsents(props.projectId).length >
            0
          }
          fallback={<NoData title={text.empty} text={text.emptyText} />}
        >
          <KeptConsents projectId={props.projectId} />
          <Show when={control()}>
            {(actions) => (
              <Show when={approvals().length > 0}>
                {/* Three lines at most: three rows, or two and «Показать
                    все», so the overview stays in view at 1440 × 900. */}
                <ApprovalRows
                  approvals={approvals()}
                  actions={actions()}
                  initial={approvals().length > 3 ? 2 : 3}
                />
              </Show>
            )}
          </Show>
          <Show when={items().length > 0}>
            <ListPreview count={items().length} initial={waitingShown}>
              {(limit, id) => (
                <ul class="ov-rows" id={id}>
                  <For each={items().slice(0, limit())}>
                    {(item) => <WaitingRow item={item} onOpen={props.onOpen} />}
                  </For>
                </ul>
              )}
            </ListPreview>
          </Show>
        </Show>
      </Show>
    </Card>
  );
}
