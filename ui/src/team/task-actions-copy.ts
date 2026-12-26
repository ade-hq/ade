import type { Common_Error } from "../ipc/wire.generated";
import { language, strings } from "../strings";

const en = {
  dispatch: "Dispatch an agent",
  purpose: "Assignment",
  purposes: {
    lead: "Lead the task",
    work: "Work on the task",
    review: "Review the result",
  },
  loadAgents: "Find eligible agents",
  role: "Agent",
  chooseRole: "Choose an agent",
  returning: "returning from an assignment",
  noAgents:
    "No eligible agents. Check the task holder and the project’s Agents tab, then look again.",
  send: "Dispatch",
  dispatchDenied: "This connection cannot dispatch agents.",
  phoneDispatchDenied:
    "This phone cannot dispatch agents. Open this task on the desktop.",
  mergeDenied: "This connection cannot approve a merge.",
  phoneMergeDenied:
    "This phone cannot approve a merge. Open this task on the desktop.",
  disconnected:
    "Waiting for the core connection. Refresh the action once it reconnects.",
  denied:
    "The current grant does not cover this action for the selected tasks.",
  changed:
    "The task or its evidence changed. Refresh and review the current state.",
  unavailable:
    "The core could not provide current evidence. Refresh when it is available.",
  checking: "Reading current state…",
  sending: "Waiting for the core’s response…",
  lookup: "Look up result",
  unknown:
    "The outcome is unknown. Look up the existing request before sending another.",
  notAdmitted:
    "The core did not admit the request. Refresh the task before trying again.",
  refused: "Refused by the core",
  retryDispatch:
    "Check the task and refresh eligible agents before trying again.",
  dispatchUnknown:
    "The agent could not take the task. Check its tab and dispatch the task again.",
  dispatchDraft:
    "There may be unsent text in the agent’s terminal. Send or clear it, then dispatch the task again.",
  dispatchQuestion:
    "The agent is waiting for a response. Respond in its tab, then dispatch the task again.",
  dispatchBackground:
    "The agent is still running background work. Wait for it to finish, then dispatch the task again.",
  dispatchUnwoken: (restart: string) =>
    `The agent has finished its turn and will not wake up by itself. Press ‘${restart}’ in its tab, then dispatch the task again.`,
  dispatchOther:
    "The agent has finished its turn and will not wake up by itself. Choose another agent for this task.",
  dispatchLimit:
    "The account has reached its limit. Wait for the limit to reset or choose another agent.",
  dispatchReset: (time: string) => `Reset at ${time}.`,
  retryMerge: "Refresh the merge check and inspect the changes again.",
  assignment: "Assignment accepted",
  queued: "Dispatch queued",
  author_running: "Waiting for the previous turn to finish.",
  approval_pending: "Waiting for the owner’s approval. Check Approvals.",
  admitted: "Queued dispatch admitted",
  withdrawn: "Dispatch withdrawn",
  superseded: "Dispatch superseded",
  receipt: "Receipt",
  merge: "Merge approval",
  check: "Refresh merge check",
  inspectUnavailable: "Change inspection is unavailable on this connection.",
  needsInspection: "Inspect the changes for every member to enable approval.",
  blocked: "The merge check has blockers.",
  targetHead: "Target revision",
  integrationHead: "Integration revision",
  unknownRevision: "Unavailable",
  base: "Base",
  head: "Head",
  approve: "Approve this revision",
  approved: "Merge approved",
  approvedAt: "Approved at",
};

const ru: typeof en = {
  dispatch: "Передать задачу агенту",
  purpose: "Назначение",
  purposes: {
    lead: "Руководить задачей",
    work: "Выполнить задачу",
    review: "Проверить результат",
  },
  loadAgents: "Найти подходящих агентов",
  role: "Агент",
  chooseRole: "Выберите агента",
  returning: "возвращается после задания",
  noAgents:
    "Нет подходящих агентов. Проверьте, у кого задача, и откройте вкладку «Агенты». Затем повторите поиск.",
  send: "Передать задачу",
  dispatchDenied: "У этого подключения нет права передавать задачи агентам.",
  phoneDispatchDenied:
    "С этого телефона нельзя передать задачу агенту. Откройте задачу на компьютере.",
  mergeDenied: "У этого подключения нет права одобрять слияние.",
  phoneMergeDenied:
    "С этого телефона нельзя одобрить слияние. Откройте задачу на компьютере.",
  disconnected:
    "Нет связи с ядром. Обновите данные после восстановления связи.",
  denied: "У этого подключения нет прав на действие для выбранных задач.",
  changed:
    "Задача или результаты проверок изменились. Обновите данные и просмотрите их снова.",
  unavailable:
    "Ядро не смогло получить актуальные данные. Обновите их, когда они будут доступны.",
  checking: "Читаем актуальные данные…",
  sending: "Ждём ответа ядра…",
  lookup: "Узнать результат",
  unknown:
    "Результат неизвестен. Узнайте, что произошло с этим запросом, прежде чем отправлять новый.",
  notAdmitted: "Ядро не приняло запрос. Перед повтором обновите данные задачи.",
  refused: "Ядро отклонило запрос",
  retryDispatch: "Проверьте задачу и обновите список подходящих агентов.",
  dispatchUnknown:
    "Агент не смог принять задачу. Проверьте его вкладку и передайте задачу снова.",
  dispatchDraft:
    "В терминале агента может быть неотправленный текст. Отправьте или сотрите его, затем передайте задачу снова.",
  dispatchQuestion:
    "Агент ждёт ответа. Ответьте в его вкладке, затем передайте задачу снова.",
  dispatchBackground:
    "Агент ещё выполняет фоновую работу. Дождитесь её завершения, затем передайте задачу снова.",
  dispatchUnwoken: (restart) =>
    `Агент закончил ход и сам не проснётся. Нажмите «${restart}» в его вкладке, затем передайте задачу снова.`,
  dispatchOther:
    "Агент закончил ход и сам не проснётся. Выберите для этой задачи другого агента.",
  dispatchLimit:
    "Аккаунт достиг лимита. Дождитесь его сброса или выберите другого агента.",
  dispatchReset: (time) => `Сброс в ${time}.`,
  retryMerge: "Обновите проверку слияния и просмотрите изменения снова.",
  assignment: "Агенту назначена задача",
  queued: "Передача в очереди",
  author_running: "Ожидается завершение предыдущего хода агента.",
  approval_pending: "Ожидается решение владельца. Откройте раздел «Одобрения».",
  admitted: "Задача передана из очереди",
  withdrawn: "Передача отозвана",
  superseded: "Передача заменена",
  receipt: "Квитанция",
  merge: "Одобрение слияния",
  check: "Обновить проверку слияния",
  inspectUnavailable: "Просмотр изменений недоступен в этом подключении.",
  needsInspection: "Для одобрения просмотрите изменения каждой задачи.",
  blocked: "Проверка выявила препятствия для слияния.",
  targetHead: "Ревизия целевой ветки",
  integrationHead: "Ревизия для слияния",
  unknownRevision: "Недоступна",
  base: "База",
  head: "Ревизия",
  approve: "Одобрить эту ревизию",
  approved: "Слияние одобрено",
  approvedAt: "Одобрено",
};

export const taskActionCopy = () => (language() === "ru" ? ru : en);

export function errorText(error: Common_Error): string {
  const reason = error.details.reason;
  const code =
    typeof reason === "string" && reason !== error.code
      ? `${error.code}, ${reason}`
      : error.code;
  return `${taskActionCopy().refused} (${code}). ${error.message}`;
}

export function dispatchError(error: Common_Error): string {
  const words = taskActionCopy();
  const reason = error.details.reason;
  if (
    error.code === "account_unusable" &&
    (reason === "at_limit" ||
      reason === "restore_limit" ||
      reason === "vendor_limit_reached" ||
      reason === "ceiling_reached" ||
      reason === "share_reached" ||
      reason === "overflow_maximum_exceeded")
  ) {
    const at = error.details.retry_at ?? error.details.resets_at;
    const reset = typeof at === "string" ? new Date(at) : undefined;
    return reset && Number.isFinite(reset.getTime())
      ? `${words.dispatchLimit} ${words.dispatchReset(reset.toLocaleString())}`
      : words.dispatchLimit;
  }
  if (error.code !== "not_idle")
    return `${errorText(error)} ${words.retryDispatch}`;
  switch (reason) {
    case "draft_possible":
      return words.dispatchDraft;
    case "needs_owner":
      return words.dispatchQuestion;
    case "background_work":
      return words.dispatchBackground;
    case "dispatch_unwoken":
      return typeof error.details.resume_role === "string"
        ? words.dispatchUnwoken(strings.terminal.role.restartSession)
        : words.dispatchOther;
    default:
      return words.dispatchUnknown;
  }
}
