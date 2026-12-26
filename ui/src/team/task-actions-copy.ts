import type { Common_Error } from "../ipc/wire.generated";
import { language } from "../strings";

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
  return `${errorText(error)} ${taskActionCopy().retryDispatch}`;
}
