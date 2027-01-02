import { reasonText } from "../core/errors";
import type {
  Common_Error,
  Common_TaskUnreadDispatch,
} from "../ipc/wire.generated";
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
  dispatchNotIdle:
    "The agent could not take the task. Check its tab and dispatch the task again.",
  dispatchUnread: (name: string) =>
    `Task assigned, but ${name} will not read it on its own.`,
  dispatchRestart: (restart: string) =>
    `In the agent’s tab, press ‘${restart}’ to start the task.`,
  dispatchInspect: "Check the agent’s tab before restarting.",
  dispatchKept: {
    key: "Its work may be billed to an API key, not to the subscription. Decide in the agent’s tab whether it goes on.",
    unknown:
      "It is not known who pays for its work. Decide in the agent’s tab whether it goes on.",
    asking: "It waits: adehq is asking who pays for the agent’s work.",
  },
  openAgentTab: "Open agent’s tab",
  dispatchExisting: (restart: string) =>
    `The agent already has a task it has not read. Press ‘${restart}’ in its tab to start that task.`,
  dispatchOwner: "Ask the owner to restart the agent in the same session.",
  dispatchLimit:
    "The account has reached its limit. Wait for the limit to reset or choose another agent.",
  dispatchReset: (time: string) => `Reset at ${time}.`,
  retryMerge: "Refresh the merge check and inspect the changes again.",
  assignment: "Assignment accepted",
  queued: "Dispatch queued",
  author_running: "Waiting for the previous turn to finish.",
  approval_pending: "Waiting for the owner’s approval. Check Approvals.",
  stopped_by_person: "Waiting because a person stopped the agent.",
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
  dispatchNotIdle:
    "Агент не смог принять задачу. Проверьте его вкладку и передайте задачу снова.",
  dispatchUnread: (name) =>
    `Задача назначена, но агент ${name} сам её не прочитает.`,
  dispatchRestart: (restart) =>
    `Во вкладке агента нажмите «${restart}», чтобы он начал задачу.`,
  dispatchInspect: "Проверьте вкладку агента перед перезапуском.",
  dispatchKept: {
    key: "Его работа может оплачиваться по ключу API, а не по подписке. Решите во вкладке агента, продолжать ли ему.",
    unknown:
      "Неизвестно, кто оплачивает его работу. Решите во вкладке агента, продолжать ли ему.",
    asking: "Задача ждёт: adehq выясняет, кто оплачивает работу агента.",
  },
  openAgentTab: "Открыть вкладку агента",
  dispatchExisting: (restart) =>
    `У агента уже есть непрочитанная задача. Нажмите «${restart}» в его вкладке, чтобы он начал её выполнять.`,
  dispatchOwner: "Попросите владельца перезапустить агента в той же сессии.",
  dispatchLimit:
    "Аккаунт достиг лимита. Дождитесь его сброса или выберите другого агента.",
  dispatchReset: (time) => `Сброс в ${time}.`,
  retryMerge: "Обновите проверку слияния и просмотрите изменения снова.",
  assignment: "Агенту назначена задача",
  queued: "Передача в очереди",
  author_running: "Ожидается завершение предыдущего хода агента.",
  approval_pending: "Ожидается решение владельца. Откройте раздел «Одобрения».",
  stopped_by_person: "Работа ждёт: человек остановил агента.",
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
  if (error.code === "not_idle") return words.dispatchNotIdle;
  const reason = error.details.reason;
  if (
    error.code === "account_unusable" &&
    typeof reason === "string" &&
    reason.startsWith("key_")
  ) {
    const explanation = reasonText(error.code, error.details);
    if (explanation) return explanation;
  }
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
  if (error.code === "role_busy" && error.details.resume_only === true) {
    if (typeof error.details.resume_role === "string")
      return words.dispatchExisting(strings.terminal.role.restartSession);
    if (error.details.resume_by_owner === true) return words.dispatchOwner;
  }
  return `${errorText(error)} ${words.retryDispatch}`;
}

export function dispatchUnread(unread: Common_TaskUnreadDispatch): string {
  const words = taskActionCopy();
  // It still goes by itself where the plan pays.
  if (unread.kept === "asking") return words.dispatchKept.asking;
  const next =
    unread.kept === "key_sign_in"
      ? words.dispatchInspect
      : unread.kept
        ? words.dispatchKept[unread.kept]
        : unread.resume
          ? words.dispatchRestart(strings.terminal.role.restartSession)
          : unread.resume_by_owner
            ? words.dispatchOwner
            : words.dispatchInspect;
  return `${words.dispatchUnread(unread.title)} ${next}`;
}
