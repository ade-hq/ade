// «Ждёт вас»: what the project's agents wait with, the oldest first
// (docs/contracts/waiting.md), the approvals agents need (control.md section
// 10), the questions agents put to the owner and those nobody else answered
// (tasks.md 9.2), who does not read what happened to its tasks, then the
// team's tasks waiting for the owner's decision, each newest first. The card
// previews three of each. A question opens in place with its answer field;
// the arrow opens «Задачи».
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
import { ReadWaitingMailButton } from "../core/ReadWaitingMail";
import {
  ApprovalRows,
  KeptNotes,
  keptNotes,
  useControlActions,
} from "../core/ApprovalRows";
import { strings } from "../strings";
import type { Common_Terminal } from "../ipc/wire.generated";
import type { TeamSession } from "../team/session";
import { KeyText } from "../team/parts";
import { moveBlockedText } from "../core/moves";
import {
  agentWait,
  rowReason,
  unreadOpensLetters,
  waitSentence,
} from "../waiting/agent-wait";
import { StoppedMailRow, unreadAction } from "../waiting/WaitingRows";
import {
  answeredInDialogue,
  groupAccountWaits,
  oldestFirst,
  useWaiting,
  waitsSince,
} from "../waiting/waiting";
import type { WaitingItem, WaitingKind } from "./overview-source";
import { Card, Empty, ListPreview, PlaceLink } from "./parts";
import { QuestionRows, createQuestionRows } from "./QuestionRows";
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
  active?: boolean;
  hasRoster?: boolean;
  terminals?: readonly Common_Terminal[];
  onTerminal?: (id: string) => void;
  onLetters?: (terminal: Common_Terminal) => void;
  allHref: string;
  onAll: () => void;
  onOpen: (taskId: string) => void;
}) {
  const waits = () =>
    groupAccountWaits(
      oldestFirst(
        (props.terminals ?? []).filter((terminal) => agentWait(terminal)),
        waitsSince.permissions,
      ),
    );
  const questions = () => props.session?.team.questions ?? [];
  const waiting = useWaiting();
  const questionRows = createQuestionRows(() => props.projectId, questions);
  let mailCard: HTMLElement | null;
  let mailOpener: HTMLElement | null | undefined;
  const rememberMailRow = (event: FocusEvent) => {
    const target = event.target as HTMLElement;
    mailCard = target.closest<HTMLElement>(".ov-card");
    mailOpener = target
      .closest("li")
      ?.querySelector<HTMLElement>(".ov-agent-wait");
  };
  const focusMailRow = () => {
    const target = mailOpener?.isConnected
      ? mailOpener
      : mailCard?.querySelector<HTMLElement>(".ov-agent-wait, h3");
    if (target) {
      if (target.tabIndex < 0) target.tabIndex = -1;
      target.focus({ preventScroll: true });
    }
  };
  const stoppedMail = () =>
    props.onTerminal
      ? (waiting
          ?.stoppedMail()
          .filter(({ projectId }) => projectId === props.projectId) ?? [])
      : [];
  const unread = () =>
    waiting?.unread().rows.filter((row) => row.projectId === props.projectId) ??
    [];
  const blocked = () =>
    props.terminals?.filter((terminal) => terminal.account_move_blocked) ?? [];
  // A task with an open question shows as that question.
  const items = () =>
    props.session
      ? waitingItems(props.session.team).filter(
          (item) =>
            !questions().some((question) => question.taskId === item.id),
        )
      : [];
  const control = useControlActions();
  const approvals = createMemo(() => {
    const actions = control();
    return actions
      ? pendingApprovals(actions.approvals(), props.projectId)
      : [];
  });
  // A project without a team says «Пока пусто» until an approval of role
  // control waits in it or a consent is kept for it; then the card shows them.
  const count = () =>
    items().length +
    approvals().length +
    questions().length +
    unread().length +
    blocked().length +
    stoppedMail().length +
    waits().length;
  const hasConsents = () => keptNotes(props.projectId).length > 0;
  const shown = () =>
    Boolean(props.session) || props.hasRoster || count() > 0 || hasConsents();
  const hasRows = () =>
    count() > 0 || questionRows().length > 0 || hasConsents();
  return (
    <Card
      area="waiting"
      title={text.title}
      count={shown() ? count() : undefined}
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
      <Show when={!shown()}>
        <Empty title={strings.page.teamWork.empty} text={text.noTeam} />
      </Show>
      <Show when={shown() && !hasRows()}>
        <Empty title={text.empty} text={text.emptyText} />
      </Show>
      <Show when={blocked().length}>
        <ul class="ov-rows">
          <For each={blocked()}>
            {(terminal) => (
              <li>
                <button
                  type="button"
                  class="ov-row ov-waiting-row"
                  onClick={() => props.onTerminal?.(terminal.id)}
                >
                  <QuestionIcon />
                  <span class="ov-row-main">{moveBlockedText(terminal)}</span>
                  <span class="ov-row-meta">{text.openTerminal}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={waits().length}>
        <ul class="ov-rows" onFocusIn={rememberMailRow}>
          <For each={waits()} keyed={(row) => row.id}>
            {(row) => (
              <Show when={agentWait(row())}>
                {(wait) => (
                  <li data-waiting={row().id}>
                    <button
                      type="button"
                      class="ov-row ov-waiting-row ov-agent-wait"
                      data-account-wait={
                        row().accountWaits === undefined ? undefined : ""
                      }
                      onClick={() => {
                        if (unreadOpensLetters(wait()))
                          props.onLetters?.(row());
                        else props.onTerminal?.(row().id);
                      }}
                    >
                      <QuestionIcon />
                      <span class="ov-row-main">
                        <Show
                          when={row().accountWaits}
                          fallback={
                            <KeyText text={waitSentence(row(), wait())} />
                          }
                        >
                          {(count) => (
                            <>
                              <strong>
                                {count() > 1
                                  ? strings.waiting.undatedLimit.many(count())
                                  : row().title}
                              </strong>
                              <br />
                              <span>{rowReason(row(), wait())}</span>
                            </>
                          )}
                        </Show>
                      </span>
                      <span class="ov-row-meta">
                        {unreadOpensLetters(wait())
                          ? strings.waiting.openLetters
                          : wait().reason === "unread" &&
                              answeredInDialogue(row())
                            ? strings.waiting.openDialogue
                            : text.openTerminal}
                      </span>
                    </button>
                    <ReadWaitingMailButton
                      terminal={wait().reason === "unread" ? row() : undefined}
                      onGone={focusMailRow}
                    />
                  </li>
                )}
              </Show>
            )}
          </For>
        </ul>
      </Show>
      <For each={stoppedMail()} keyed={(work) => work.terminal.id}>
        {(work) => (
          <StoppedMailRow
            terminal={work().terminal}
            task={work().task}
            role={
              waiting?.partyName(props.projectId, {
                kind: "role",
                role_id: work().roleId,
              }) ?? work().terminal.title
            }
            start={() => props.onTerminal?.(work().terminal.id)}
          />
        )}
      </For>
      <Show when={shown() && hasRows()}>
        <KeptNotes
          projectId={props.projectId}
          onTerminal={(_, id) => props.onTerminal?.(id)}
        />
      </Show>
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
      <QuestionRows
        session={props.session}
        questions={questions}
        rows={questionRows()}
        preview={waitingShown}
        active={props.active}
        onOpen={props.onOpen}
      />
      <Show when={unread().length > 0}>
        <ul
          class="ov-rows"
          aria-label={strings.waiting.kinds.unread}
          onFocusIn={rememberMailRow}
        >
          <For each={unread()} keyed={(row) => row.id}>
            {(row) => {
              const tab = () => waiting?.readerTab(row());
              return (
                <li>
                  <button
                    type="button"
                    class="ov-row ov-waiting-row ov-agent-wait"
                    data-unread={row().id}
                    onClick={() => {
                      const terminal = tab();
                      if (terminal && props.onLetters) {
                        props.onLetters(terminal);
                        return;
                      }
                      const { projectId, taskId } = row();
                      const key = waiting?.taskKey(projectId, taskId);
                      if (key) props.onOpen(key);
                      else props.onAll();
                    }}
                  >
                    <InboxIcon />
                    <span class="ov-row-main">
                      <KeyText
                        text={strings.waiting.doesNotRead(
                          waiting?.reader(row()) ?? "",
                          row().count,
                        )}
                      />
                    </span>
                    <span class="ov-row-meta">
                      {unreadAction(props.onLetters ? tab() : undefined)}
                    </span>
                  </button>
                  <ReadWaitingMailButton
                    terminal={tab()}
                    onGone={focusMailRow}
                  />
                </li>
              );
            }}
          </For>
        </ul>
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
    </Card>
  );
}
