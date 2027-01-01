// The section «Обзор»: everything that waits for the owner in all projects,
// by kind and oldest first within a kind. A list that could not be read says
// so where its rows would stand, and then the page never says that nothing
// waits.
import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createSignal,
  createUniqueId,
  onCleanup,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { ApprovalRows, KeptNotes } from "../core/ApprovalRows";
import { PersonStopButton } from "../core/PersonStopButton";
import { strings } from "../strings";
import { CodexStartRow } from "./CodexStartRow";
import {
  AgentRow,
  CiRow,
  ClaudeCopyRow,
  KeySignInRow,
  MergeRow,
  MoveRow,
  NotDoneRow,
  ProposalRow,
  QuestionRow,
  ReadFailed,
  RefusedRow,
  RowText,
  Rows,
  StrictnessRow,
  StoppedMailRow,
  UnreadRow,
  keepFocus,
  type WaitingOpeners,
} from "./WaitingRows";
import { waitingKinds, type Waiting, type WaitingKind } from "./waiting";
import "./waiting.css";

const text = strings.waiting;

export function WaitingOverview(props: {
  waiting: Waiting;
  open: WaitingOpeners;
  /** What the page says while nothing waits. */
  empty: JSX.Element;
}) {
  let page: HTMLDivElement | undefined;
  const [cancelled, setCancelled] = createSignal(false);
  const waiting = () => props.waiting;
  const nameOf = (projectId: string | null) =>
    (projectId && waiting().projectName(projectId)) ||
    strings.control.waiting.noProject;
  const rowsOf = (kind: WaitingKind): readonly { id: string }[] =>
    kind === "questions" ? waiting().questionRows() : waiting()[kind]().rows;
  const ids = () => [
    ...waiting()
      .stoppedMail()
      .map(({ terminal }) => terminal.id),
    ...waitingKinds.flatMap((kind) => rowsOf(kind).map(rowId)),
  ];
  const noteFocus = keepFocus(
    () => page,
    ids,
    () => document.getElementById("section-title"),
  );
  createEffect(
    () => waiting().arrival(ids()),
    (id) => {
      if (!id) return;
      waiting().arrived();
      // One tab can have two rows: a request and a refused move.
      const named = `[data-waiting="${CSS.escape(id)}"]`;
      const row =
        page?.querySelector(`${named}[data-from-notice]`) ??
        page?.querySelector(named);
      if (!row) return;
      row.querySelector("button")?.focus({ preventScroll: true });
      row.scrollIntoView({ block: "start" });
    },
  );
  onCleanup(() => props.waiting.unmark());
  const shown = () =>
    waitingKinds.filter(
      (kind) => rowsOf(kind).length > 0 || waiting()[kind]().failed.length > 0,
    );
  return (
    <div
      class="waiting-page"
      aria-busy={waiting().loading() ? "true" : undefined}
      ref={(element) => (page = element)}
      onFocusIn={noteFocus}
      // Safari gives a pressed button no focus.
      onClick={noteFocus}
    >
      <KeptNotes
        projectName={nameOf}
        onTerminal={(projectId, id) => props.open.terminal(projectId, id, true)}
      />
      <For each={waiting().stoppedMail()} keyed={(work) => work.terminal.id}>
        {(work) => (
          <StoppedMailRow
            terminal={work().terminal}
            task={work().task}
            project={nameOf(work().projectId)}
            role={waiting().partyName(work().projectId, {
              kind: "role",
              role_id: work().roleId,
            })}
            start={() =>
              props.open.terminal(work().projectId, work().terminal.id, true)
            }
          />
        )}
      </For>
      <For each={waiting().stoppedProjects()}>
        {(project) => (
          <div class="ov-row waiting-row waiting-stopped">
            <RowText
              title={strings.personStop.group(project.roles)}
              where={[nameOf(project.id)]}
              whole
            />
            <Show when={waiting().projectAgents}>
              {(run) => (
                <PersonStopButton
                  run={run()}
                  projectId={project.id}
                  action="start_all"
                />
              )}
            </Show>
          </div>
        )}
      </For>
      <Show when={cancelled()}>
        <p role="status">{text.codexStarts.cancelled}</p>
      </Show>
      <For each={shown()}>
        {(kind) => (
          <Kind
            kind={kind}
            waiting={waiting()}
            nameOf={nameOf}
            rows={rowsOf(kind).length > 0}
          >
            <Switch>
              <Match when={kind === "proposals"}>
                <Rows
                  rows={waiting().proposals().rows}
                  label={text.kinds.proposals}
                >
                  {(row) => (
                    <ProposalRow
                      proposal={row()}
                      waiting={waiting()}
                      project={nameOf(row().project_id)}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "questions"}>
                <Rows
                  rows={waiting().questionRows()}
                  label={text.kinds.questions}
                >
                  {(row) => (
                    <QuestionRow
                      mail={row()}
                      waiting={waiting()}
                      project={nameOf(row().project_id)}
                      open={props.open}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "unread"}>
                <Rows rows={waiting().unread().rows} label={text.kinds.unread}>
                  {(row) => (
                    <UnreadRow
                      row={row()}
                      waiting={waiting()}
                      project={nameOf(row().projectId)}
                      open={props.open}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "refused"}>
                <Rows
                  rows={waiting().refused().rows}
                  label={text.kinds.refused}
                >
                  {(row) => (
                    <RefusedRow
                      row={row()}
                      project={nameOf(row().projectId)}
                      open={props.open}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "permissions"}>
                <Rows
                  rows={waiting().permissions().rows}
                  label={text.kinds.permissions}
                >
                  {(row) => (
                    <Switch>
                      <Match when={row().account}>
                        {(account) => (
                          <KeySignInRow
                            account={account()}
                            terminal={row().terminal}
                          />
                        )}
                      </Match>
                      <Match when={row().wait}>
                        {(wait) => (
                          <AgentRow
                            terminal={row().terminal}
                            wait={wait()}
                            waiting={waiting()}
                            projectId={row().terminal.project_id ?? ""}
                            project={nameOf(row().terminal.project_id)}
                            accountWaits={row().accountWaits}
                            open={props.open}
                          />
                        )}
                      </Match>
                    </Switch>
                  )}
                </Rows>
              </Match>
              <Match when={kind === "approvals" && waiting().control()}>
                {(actions) => (
                  <ApprovalRows
                    actions={actions()}
                    approvals={waiting().approvals().rows}
                    // A row that a notice opened is never behind «Показать все».
                    initial={Math.max(
                      5,
                      ...waiting()
                        .approvals()
                        .rows.map(({ id }, index) =>
                          waiting().isOpen(id) ? index + 1 : 0,
                        ),
                    )}
                    panels={waiting()}
                    projectName={nameOf}
                  />
                )}
              </Match>
              <Match when={kind === "moves"}>
                <Rows rows={waiting().moves().rows} label={text.kinds.moves}>
                  {(row) => (
                    <MoveRow
                      terminal={row()}
                      waiting={waiting()}
                      projectId={row().project_id ?? ""}
                      project={nameOf(row().project_id)}
                      open={props.open}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "copyApproval"}>
                <Rows
                  rows={waiting().copyApproval().rows}
                  label={text.kinds.copyApproval}
                >
                  {(row) => (
                    <ClaudeCopyRow
                      row={row()}
                      waiting={waiting()}
                      project={nameOf(row().projectId)}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "codexStarts"}>
                <Rows
                  rows={waiting().codexStarts().rows}
                  label={text.kinds.codexStarts}
                >
                  {(row) => (
                    <CodexStartRow
                      start={row()}
                      waiting={waiting()}
                      project={nameOf(row().project_id)}
                      open={props.open}
                      onCancel={() => setCancelled(true)}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "strictness"}>
                <Rows
                  rows={waiting().strictness().rows}
                  label={text.kinds.strictness}
                >
                  {(row) => (
                    <StrictnessRow
                      row={row()}
                      waiting={waiting()}
                      project={nameOf(row().id)}
                      open={props.open}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "notDone"}>
                <Rows
                  rows={waiting().notDone().rows}
                  label={text.kinds.notDone}
                >
                  {(row) => (
                    <NotDoneRow
                      task={row()}
                      waiting={waiting()}
                      project={nameOf(row().project_id)}
                      open={props.open}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "merges"}>
                <Rows rows={waiting().merges().rows} label={text.kinds.merges}>
                  {(row) => (
                    <MergeRow
                      task={row()}
                      project={nameOf(row().project_id)}
                      open={props.open}
                    />
                  )}
                </Rows>
              </Match>
              <Match when={kind === "ci"}>
                <Rows rows={waiting().ci().rows} label={text.kinds.ci}>
                  {(row) => (
                    <CiRow
                      task={row()}
                      project={nameOf(row().project_id)}
                      open={props.open}
                    />
                  )}
                </Rows>
              </Match>
            </Switch>
          </Kind>
        )}
      </For>
      <Switch>
        <Match when={waiting().state() === "away"}>
          <p class="muted" role="status">
            {text.away}
          </p>
        </Match>
        <Match when={waiting().state() === "loading"}>
          <p class="muted" role="status">
            {text.loading}
          </p>
        </Match>
        <Match
          when={
            waiting().state() === "ready" &&
            shown().length === 0 &&
            waiting().stoppedProjects().length === 0 &&
            waiting().stoppedMail().length === 0
          }
        >
          {props.empty}
        </Match>
      </Switch>
    </div>
  );
}

const rowId = (row: { id: string }) => row.id;

function Kind(props: {
  kind: WaitingKind;
  waiting: Waiting;
  nameOf: (projectId: string | null) => string;
  /** Whether it has rows, also ones that wait for nobody any more. */
  rows: boolean;
  children: JSX.Element;
}) {
  const heading = createUniqueId();
  const list = () => props.waiting[props.kind]();
  return (
    <section
      class="waiting-kind"
      data-kind={props.kind}
      aria-labelledby={heading}
    >
      <h3 id={heading}>
        <span>{text.kinds[props.kind]}</span>{" "}
        <Show when={list().rows.length > 0}>
          <span class="count">{strings.number(list().rows.length)}</span>
        </Show>
      </h3>
      <For each={list().failed}>
        {(projectId) =>
          props.kind === "ci" || props.kind === "refused" ? null : (
            <ReadFailed
              said={text.failed[props.kind](props.nameOf(projectId))}
              onRetry={() => {
                if (props.kind === "codexStarts")
                  void props.waiting.refreshCodexStarts();
                else props.waiting.retry(projectId);
              }}
            />
          )
        }
      </For>
      <Show when={props.rows}>{props.children}</Show>
    </section>
  );
}
