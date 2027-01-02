import { appName } from "./app-name";
import type { ProjectState, WorktreeState } from "../data/projects-source";
import type {
  AgentRole,
  AgentState,
  RoleArea,
  StandingReason,
  CheckRefusal,
  TaskCheckStatus,
  ClientId,
  CloseField,
  Delivery,
  FindingAction,
  FindingSeverity,
  HandoffKind,
  Independence,
  Maker,
  MergeItemName,
  MergeMethod,
  MergePolicy,
  MergeStatus,
  MessageKind,
  ReplaceCause,
  ReviewVerdict,
  Task,
  TaskOutcome,
  TaskStatus,
  TaskStep,
} from "../team/team-source";
import type {
  Common_AccountClient,
  Common_AdapterHandoverInstructionFile,
  Common_AdapterHandoverNoteReason,
  Common_AdapterHandoverPart,
  Common_AdapterHandoverPhase,
  Common_AdapterHandoverResumeReason,
  Common_AdapterHandoverTaskSource,
  Common_AdapterHandoverUnavailable,
  Common_AdapterHandoverWorktreeDetail,
  Common_AccountLimitSource,
  Common_UsageLimitsAccount,
  Common_UsageNoneWhy,
  Common_ControlApprovalReason,
  Common_PaidElsewhere,
  Common_ControlSet,
  Common_StrictnessStep,
  Common_OwnSkillsVersion,
} from "../ipc/wire.generated";
import type { CiStatus, WaitingKind } from "../overview/overview-source";
import type { Dimension, Period, ResourcePart } from "../usage/address";
import type { UsageProblem } from "../usage/usage-source";

import { createFormatters } from "./formatters";
import { createQuotaText, quotaRemaining } from "./quota";
import { introductions } from "./introductions/en";
import type { RestoreCounts } from "../core/RestoreSummary";
import type { en } from "./en";

const locale = "ru-RU";
const utcMonth = new Intl.DateTimeFormat(locale, {
  month: "long",
  year: "numeric",
  timeZone: "UTC",
});
const localHour = new Intl.DateTimeFormat(locale, {
  month: "short",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});
const plural = new Intl.PluralRules(locale);
const averageLoad = new Intl.NumberFormat(locale, {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
});
const longDay = new Intl.DateTimeFormat(locale, {
  day: "numeric",
  month: "long",
  year: "numeric",
});
const {
  numbers,
  compact,
  gigabytes,
  gibibytes,
  dollars,
  percentOf,
  money,
  moneyShort,
  portion,
  calendarDay,
  calendarMinute,
  isToday,
  pluralRules,
  clock,
  moment,
  datedMoment,
  longDate,
  longMoment,
  wholeDay,
  ago,
  when,
  counted,
  capitalized,
} = createFormatters(locale, "только что");

const tokenCount = (count: number) =>
  counted(count, {
    one: "токен",
    few: "токена",
    many: "токенов",
    other: "токена",
  });

/** «в 14:00» today, «12 дек., 14:00» on another day. */
const at = (iso: string, space = " ") =>
  isToday(iso) ? `в${space}${moment(iso)}` : moment(iso);
const quota = createQuotaText(percentOf, {
  left: (amount) => `осталось ${amount}`,
  used: (amount) => `израсходовано ${amount}`,
  lessThan: (amount) => `меньше ${amount}`,
  reached: "Лимит исчерпан",
});
const projectUsed = (
  value: number,
  cap: number | null,
  period: string | null,
  outside = true,
) => {
  if (cap === null || cap === 0) return null;
  const week = period?.match(/^неделя(?:, (.+)| \((.+)\))?$/iu);
  const group = week?.[1] ?? week?.[2];
  const label = period?.replace(/^5 часов(?=$|[ ,(])/iu, "5 ч");
  const detail = week ? group : label;
  const scope = detail ? ` (${detail})` : "";
  const used = `Занято ${percentOf(value)} ${week ? "недели" : "лимита"}${scope} из ${percentOf(cap)}, отведённых проекту.`;
  return outside ? `${used} Работа вне adehq тоже считается.` : used;
};
const accountQuotaLeft = (remaining: number, period: string) =>
  remaining > 0
    ? `У аккаунта ${quota.left(remaining)} (${period})`
    : `Лимит аккаунта исчерпан (${period})`;
const weeklyQuotaLeft = (remaining: number) => {
  const amount = quota.amount(remaining);
  return amount === null ? "Лимит исчерпан" : `осталось ${amount} недели`;
};

const roleQuotaUsage = (fiveHour: number, week: number) => {
  const short = quota.amount(quotaRemaining(fiveHour));
  const weekly = quota.amount(quotaRemaining(week));
  if (short !== null && weekly !== null)
    return `Осталось: 5 ч ${short}, неделя ${weekly}`;
  return `5 ч: ${quota.left(quotaRemaining(fiveHour))} · неделя: ${quota.left(quotaRemaining(week))}`;
};

/** The same of a `moment` that is ready. */
const atReady = (time: string) =>
  /^\d{2}:\d{2}$/.test(time) ? `в ${time}` : time;

const accountLimitReset = (iso: string, now: number) => {
  const time = moment(iso, new Date(now)).replace(/,? (\d{2}:\d{2})$/, " в $1");
  return `сброс ${atReady(time).replace(/в (?=\d{2}:\d{2}$)/, "в\u00a0")}`;
};

/** Behind the reason of a blocked move, or alone where that stands above. */
const noMoveTarget = "Нет подходящего аккаунта для автоматического переноса.";

/** When a start is worth another try, where that is known. */
const again = (until?: string) =>
  until ? ` Попробуйте снова ${at(until)}.` : "";

const skillsAndRules = (skills: number, rules: number) =>
  `${counted(skills, { one: "навык", few: "навыка", many: "навыков", other: "навыка" })}, ${counted(rules, { one: "правило", few: "правила", many: "правил", other: "правила" })}`;

/** «А», «Б» и «В»; of four and more the first three. */
const namedAccounts = (accounts: readonly string[]) => {
  const quoted = accounts.map((name) => `«${name}»`);
  if (quoted.length > 3)
    return `${quoted.slice(0, 3).join(", ")} и ещё ${numbers.format(quoted.length - 3)}`;
  return [quoted.slice(0, -1).join(", "), ...quoted.slice(-1)]
    .filter(Boolean)
    .join(" и ");
};

/** Names in the order in which they are used. */
const orderedAccounts = (accounts: readonly string[]) =>
  accounts.length > 3
    ? namedAccounts(accounts)
    : accounts.map((name) => `«${name}»`).join(", ");

/** Up to three names, then how many more. */
const firstNames = (names: readonly string[]) =>
  names.length > 3
    ? `${names.slice(0, 3).join(", ")} и ещё ${numbers.format(names.length - 3)}`
    : names.join(", ");

/** ADE-946: only the person starts an agent on an account that can charge extra. */
const leftToPerson = (accounts: readonly string[]) =>
  accounts.length === 1
    ? `На аккаунте ${namedAccounts(accounts)} возможна доплата сверх подписки, поэтому adehq не выбирает его сам`
    : `На аккаунтах ${namedAccounts(accounts)} возможна доплата сверх подписки, поэтому adehq не выбирает их сам`;

/** ADE-946: the client of the account is signed in with a token. */
const onToken = (accounts: readonly string[]) =>
  accounts.length === 1
    ? `Аккаунт ${namedAccounts(accounts)} подключён по токену, и adehq не видит, чья это подписка`
    : `Аккаунты ${namedAccounts(accounts)} подключены по токену, и adehq не видит, чьи это подписки`;
/** ADE-946: a program that never shows who pays. One account of it can be connected. */
const antigravityProof = {
  missing: "Не удалось подтвердить подписку Antigravity.",
  checkSignIn: "Откройте Antigravity и проверьте вход.",
  retry: "adehq попробует снова сам.",
};
const unseenPayer = (program: string) =>
  program === "Antigravity"
    ? antigravityProof.missing
    : `Аккаунт ${program} adehq сам не берёт: программа не показывает, кто платит за работу.`;
/** So only the person starts an agent there. */
const leftByToken = (accounts: readonly string[]) =>
  `${onToken(accounts)}, поэтому не выбирает ${accounts.length === 1 ? "его" : "их"} сам`;

/** ADE-519: when a start is possible after a slowdown near a limit. */
const startable = (until?: string) =>
  until ? ` Запустить можно будет после ${moment(until)}.` : "";

/** The role's earlier agent works on. `replacing`: «Заменить» was refused, not a restart. */
const worksOn = (replacing?: boolean) =>
  `Агент не ${replacing ? "заменён" : "перезапущен"} и работает как раньше`;

/** ADE-631: how a line about a refused start or restart begins. */
const refusedStart = (running: boolean, replacing?: boolean) =>
  running ? worksOn(replacing) : "Агент не запущен";

/** A person's own version: when they confirmed it, and what it holds. */
const ownVersion = (version: Common_OwnSkillsVersion) => {
  const day = new Date(version.approved_at);
  return `${longDay.format(day)} в ${clock.format(day)}: ${skillsAndRules(version.skills, version.rules)}`;
};

/** The phases the core records for worktree operations (core-ipc.md 4.4.4, 4.4.5). */
const phaseNames: Partial<Record<string, string>> = {
  prepared: "подготовка",
  adding: "git создаёт папку",
  verified: "проверка результата",
  checked: "проверки пройдены",
  removing_tree: "git удаляет папку",
  tree_removed: "папка удалена",
  deleting_branch: "удаление ветки",
};

/** ADE-545: коммиты папки завершённой задачи, которых здесь нет в основной ветке. */
const notInMain = (mergeRecorded: boolean): string =>
  mergeRecorded
    ? "Слияние ещё не видно на этом компьютере. Обновите основную ветку проекта."
    : "Этих изменений ещё нет в основной ветке на этом компьютере. Если их уже влили, обновите её.";

const paidWork = {
  title: "Платная работа после лимита",
  explanation:
    "Когда лимит подписки кончается, агент может продолжить за отдельные деньги, если в аккаунте включена такая оплата.",
  revokeHint:
    "Запретить её можно в настройках проекта, «Платная работа после лимита».",
  none: "Доплата после лимита выключена",
  possible: "Возможна доплата после лимита",
  unknown: "adehq не знает, включена ли оплата",
  accountSettings: "Настройки аккаунта",
};

/** «А», «Б» и «В» */
const quoted = (names: readonly string[]): string =>
  new Intl.ListFormat("ru").format(names.map((name) => `«${name}»`));

const subscriptionUnconfirmed =
  "Не удалось подтвердить, что работа спишется с подписки.";

/** The payer explanation when a file or variable can be named. */
function payerDetails({ kind, path, variable }: Common_PaidElsewhere) {
  const so = "adehq не знает, кто оплачивает работу";
  const place = path
    ? `В файле настроек ${path}`
    : variable && `В окружении компьютера (${variable})`;
  if (!place) return;
  if (kind === "unreadable")
    return `Файл настроек ${path} не читается, поэтому ${so}`;
  const other = kind === "address" ? "адрес сервиса" : "способ оплаты";
  return `${place} указан другой ${other}, поэтому ${so}`;
}

export const ru: typeof en = {
  desktopPickers: {
    chooseFolder: "Выбрать…",
    chooseProgram: "Выбрать приложение…",
    projectsFolder: "Папка проектов",
    projectFolder: "Папка проекта",
  },
  startAtLoginOtherBuild:
    "Ядро от другой сборки. Нажмите «Перезапустить ядро» вверху окна.",
  locale,
  appName,
  documentTitle: (project: string | null) =>
    project ? `${project} | adehq` : "Проекты | adehq",
  skipToPage: "К странице проекта",
  skipToList: "К списку проектов",
  number: (value: number) => numbers.format(value),
  percentOf,
  quota: {
    ...quota,
    projectUsed,
    overflowUsed: (value: number, cap: number, period: string) =>
      `Запасной аккаунт (${period.toLowerCase()}): ${quota.used(value)} при пороге ${percentOf(cap)}`,
    ceiling: (limit: number) => `Потолок ${percentOf(limit)}`,
  },
  money,
  moneyShort,
  portion,
  calendarDay,
  editor: {
    choose: "Выберите редактор",
    unset: "Редактор не выбран",
    unavailable: "Редактор недоступен",
    detecting: "Поиск редакторов…",
    system: (app: string) =>
      `По умолчанию в системе (${app === "File Explorer" ? "Проводник" : app})`,
    other: "Другой",
    command: "Команда",
    commandHint:
      "Введите имя исполняемого файла или абсолютный путь. Заключайте пути и аргументы с пробелами в двойные кавычки.",
    save: "Сохранить",
    detectFailed: "Не удалось найти установленные редакторы.",
    saveFailed: "Не удалось сохранить редактор.",
    openFailed:
      "Не удалось открыть папку. Проверьте редактор в общих настройках.",
    folder: "Папка",
    projectFolder: "Папка проекта",
  },
  windowClose: {
    stopWithoutReturn: "Остановить без возврата агентов",
    title: "При закрытии окна",
    choices: {
      keep: "Оставить агентов работать",
      stop: "Остановить всех агентов",
      ask: "Спрашивать каждый раз",
    },
    phone: {
      keep: "Телефон останется на связи.",
      stop: `Телефон снова подключится, когда вы откроете ${appName} на компьютере.`,
      ask: "Телефон останется на связи, если оставить агентов работать.",
    },
    remember: "Запомнить выбор",
    cancelClose: "Отменить закрытие окна",
    saveFailed: "Не удалось сохранить выбор.",
    stopping: (count: number) =>
      `Останавливаем ${numbers.format(count)} ${count % 10 === 1 && count % 100 !== 11 ? "агента" : "агентов"}…`,
    couldNotStop: "Эти агенты не остановлены.",
    unsentText: "Возможно, неотправленный текст в терминале",
    interruptSent: "Отправлена команда прервать работу",
    stopFailed: "Не удалось остановить ядро.",
    restoring: "Восстанавливаем остановленных агентов…",
    leaveWorking: "Оставить работать",
    attention: "Ждёт вас",
    notifications: "Уведомления",
    summary: `Агенты после открытия ${appName}`,
    summaryCount: ({
      continued,
      interrupted,
      waiting_limit,
      started_new,
      skipped,
      limit_unknown = 0,
    }: RestoreCounts) => {
      const total = continued + interrupted + waiting_limit + started_new;
      const form = plural.select(total);
      const noun =
        form === "one" ? "агент" : form === "few" ? "агента" : "агентов";
      const parts = [
        continued &&
          `${numbers.format(continued)} ${plural.select(continued) === "one" ? "продолжает" : "продолжают"}`,
        interrupted &&
          `${numbers.format(interrupted)} ${plural.select(interrupted) === "one" ? "прерван" : "прерваны"}`,
        waiting_limit &&
          `${numbers.format(waiting_limit)} ${plural.select(waiting_limit) === "one" ? "ждёт" : "ждут"} сброса лимита`,
        started_new &&
          `${numbers.format(started_new)} ${plural.select(started_new) === "one" ? "начал" : "начали"} заново`,
        skipped && `пропущено ${numbers.format(skipped)}`,
        limit_unknown &&
          `${numbers.format(limit_unknown)} ${plural.select(limit_unknown) === "one" ? "не запущен" : "не запущены"}: лимит неизвестен`,
      ].filter(Boolean);
      return `${form === "one" ? "Восстановлен" : "Восстановлено"} ${numbers.format(total)} ${noun}${parts.length ? `: ${parts.join(", ")}` : ""}`;
    },
    continued: "Сессия продолжена",
    interrupted: "Был остановлен посреди работы. Продолжите, когда нужно.",
    resetUnknown: "Аккаунт исчерпан, время сброса неизвестно",
    waiting: (
      account: string | null,
      reset: string | null,
      personStarts = false,
    ) =>
      [account, reset ? `Лимит сбросится ${reset}` : "Ждёт сброса лимита"]
        .filter(Boolean)
        .join(" · ") +
      (personStarts ? ". После сброса нажмите «Запустить»" : ""),
    limitUnknown: (account: string | null, personStarts = true) =>
      `Не удалось узнать лимит${account ? ` (${account})` : ""}${personStarts ? ". Нажмите «Запустить», чтобы попробовать ещё раз" : ""}`,
    nextCheck: (at: string) => `adehq проверит лимит снова, ${at}`,
    startedNew: (client: string) =>
      `Начата новая сессия: ${appName} не поддерживает возобновление с этой версией ${client}`,
    removed: "Роль или проект удалены",
    unavailable: "Не удалось восстановить сессию",
    dismissSummary: "Скрыть сводку",
    dismissDialog: "Закрыть",
    closeAnyway: "Закрыть всё равно",
    agentsRunning: "Не удалось остановить агентов. Они продолжают работать.",
    closeLeavingAgents: "Закрыть, не останавливая агентов",
    keepOpen: "Не закрывать окно",
  },
  personStop: {
    waiting: (task: string) => `Остановлен вами. Ждёт работа: ${task}`,
    group: (roles: readonly string[]) =>
      roles.length === 1
        ? `Вы остановили: ${roles[0]}. Агента ждёт работа.`
        : `Вы остановили: ${roles.join(", ")}. Их ждёт работа.`,
    question:
      "Остановить всех агентов проекта? Кто сейчас работает, прервётся.",
    yes: "Да, остановить всех",
    startAll: "Запустить всех",
    stopAll: "Остановить всех",
    failed: "Не удалось выполнить действие для всех агентов.",
  },

  demo: {
    real: "Мои проекты",
    label: "Демо-данные",
    datasets: {
      demo: "Демо",
      worst: "Худший случай",
      one: "Один",
      empty: "Пусто",
    },
  },

  /** The desktop window's real source: the core's connection, actions and errors. */
  answerLanguage: {
    label: "Язык общения с вами",
    inInterface: {
      ru: "Русский, как в интерфейсе",
      en: "Английский, как в интерфейсе",
    },
    names: { ru: "Русский", en: "Английский" },
    nextStart: "Применится при следующем запуске",
    notApplied: (program: string) =>
      `При этом запуске язык ответов не задан. Агент отвечает на языке из настроек ${program}.`,
    willBe: (language: string) => `Язык общения с вами: ${language}`,
  },
  documentLanguage: {
    inherit: (language: string) =>
      `Как у всех проектов (${language.toLocaleLowerCase("ru")})`,
    delivery: {
      not_sent:
        "Не передан. Напишите агенту сами, на каком языке вести документы",
    },
  },
  rolePermission: {
    fullNoteGeneric:
      "Программа агента будет выполнять команды и менять файлы без вопросов. Без песочницы рабочей копии программе доступны все файлы, к которым у вас есть доступ на этом компьютере.",
    label: "Доступ к компьютеру",
    asClient: "Как у агента",
    full: "Полный доступ",
    nextStart: "Применится при следующем запуске",
    clientDoesNotAsk: (program: string) =>
      `${program} не будет спрашивать разрешений: так заданы его настройки.`,
    clientReviews: (program: string) =>
      `${program} решает, когда спрашивать разрешение. Действия проверяет его модель.`,
    clientUnknown: (program: string) =>
      `adehq пока не знает, будет ли ${program} спрашивать разрешение.`,
    fullNote: (program: string) =>
      `${program} будет выполнять команды и менять файлы без вопросов. Без песочницы рабочей копии программе доступны все файлы, к которым у вас есть доступ на этом компьютере.`,
    codexNote:
      "Полный доступ в Codex отключает и его собственную песочницу: команды выполняются без ограничений и без запросов.",
    qwenTrust:
      "Qwen Code будет спрашивать разрешение, пока не доверяет этой папке.",
    blocked:
      "Настройки Claude Code на этом компьютере запрещают режим без запросов. Измените их или выберите «Как у агента».",
    launcher:
      "Полный доступ не работает с такой установкой Codex: рядом с файлом codex.cmd нет пакета npm. Установите Codex через npm или выберите «Как у агента».",
    resumeUnread:
      "adehq не удалось узнать права из настроек Codex, поэтому сессия не продолжена: в ней могли остаться прежние права. Попробуйте ещё раз или начните новую сессию.",
    willBe: (permission: string) => `Права: ${permission}`,
    chipAsClient: "Права как у агента",
    newRoles: {
      apply: "Применить к существующим ролям",
      count: (roles: number, permission: string) =>
        `Права изменятся на «${permission}» у ${counted(roles, { one: "роли", few: "ролей", many: "ролей", other: "роли" })}.`,
      nextStart: "Вступит в силу при следующем запуске каждой роли.",
      confirm: "Применить",
      notNow: "Не сейчас",
      changed: (roles: number) =>
        `Права изменены у ${counted(roles, { one: "роли", few: "ролей", many: "ролей", other: "роли" })}.`,
      none: "Ролей, которым нужно изменить права, нет.",
    },
  },
  worktreeSandbox: {
    label: "Песочница рабочей копии",
    off: "Выключено",
    worktree: "Включено",
    mark: "В песочнице",
    unavailable: "Песочница рабочей копии требует новой версии ядра.",
    platform: "Песочница рабочей копии недоступна на этой платформе.",
    linux: "Запуск в песочнице рабочей копии пока недоступен на Linux.",
    windows: "Песочница рабочей копии пока недоступна на Windows.",
    macos: "Песочница рабочей копии пока недоступна на macOS.",
    linked:
      "Песочница работает только в отдельном worktree. Выберите его в поле «Рабочая папка агента».",
    sessionCheckout:
      "У этой сессии нет готовой связанной рабочей копии. Для продолжения выберите «Выключено».",
    bubblewrap:
      "Для запуска в песочнице нужен Bubblewrap (bwrap). Установите Bubblewrap или выключите песочницу.",
    setupFailed:
      "Песочница не запускается на этом компьютере. Чаще всего система не разрешает bwrap создавать «user namespaces». Найдите в справке системы, как это разрешить, или попросите администратора. Песочницу можно и выключить.",
    launchFailed:
      "Песочница не запустилась. Устраните причину, указанную ниже, и запустите агента снова или выключите песочницу.",
    codexStorage: {
      title: "Codex не запущен: песочница не открывает нужную ему папку",
      missing: (folder: string) =>
        `Папки «${folder}», на которую ссылается аккаунт, нет на диске.`,
      other_place: (folder: string) =>
        `Папка «${folder}» этого аккаунта лежит вне ~/.codex, туда песочница не пускает.`,
      not_writable: (folder: string) => `В папку «${folder}» нельзя писать.`,
      setting: (key: string) =>
        `База Codex лежит в другом месте (настройка ${key}), туда песочница не пускает.`,
      remedy: "Запустите агента без песочницы или на другом аккаунте.",
    },
  },
  core: {
    branches: {
      search: "Поиск ветки",
      cut: "Показаны не все ветки. Найдите нужную поиском.",
      remoteCut: (remote: string) => `${remote}: получены не все ветки`,
      notFound: "Ветка не найдена",
      chooseBranch: "Выберите ветку",
      fetchOnPick: "Загрузится при выборе",
      fetching: (branch: string, remote: string) =>
        `Загружаем ветку ${branch} с ${remote}…`,
      listAt: (remote: string, time: string) => `${remote}: список на ${time}`,
      remoteRefused: (remote: string) =>
        `${remote} не ответил, показаны ветки с этого компьютера`,
      gone: (remote: string) => `На ${remote} этой ветки больше нет`,
      fetchFailed: (branch: string, reason: string) =>
        `Ветка ${branch} не загружена: ${reason}`,
      fetchReason: (reason: string, remote: string) => {
        switch (reason) {
          case "timeout":
            return `${remote} не ответил вовремя`;
          case "offline":
            return `нет связи с ${remote}`;
          case "sign_in_required":
            return `${remote} требует вход`;
          case "gone":
            return `на ${remote} её больше нет`;
          default:
            return "Git не смог её загрузить";
        }
      },
    },
    connecting: "Подключаемся к ядру adehq…",
    waitingForPreviousCore: "Ждём, пока закроется прежний adehq…",
    /** One browser holds one connection: another window has it (ADE-748). */
    elsewhere: {
      line: "adehq открыт в другом окне. Здесь данные не обновляются.",
      take: "Продолжить здесь",
    },
    nextTry: (seconds: number) =>
      `Следующая попытка через ${numbers.format(seconds)} с.`,
    trying: "Пробуем ещё раз…",
    retry: "Повторить сейчас",
    noCore: {
      desktop: {
        program_missing: [
          "Файл ядра adehq не найден.",
          "Установите adehq ещё раз. Если файл снова пропадёт, посмотрите в карантине антивируса.",
        ],
        exited: [
          "Ядро adehq запустилось и сразу закрылось.",
          "adehq пробует снова. Если не проходит, перезагрузите компьютер.",
        ],
        confined: [
          "Windows не дала запустить ядро adehq отдельно от этого окна.",
          "Откройте adehq из меню «Пуск» под своей учётной записью: не через «Запуск от имени другого пользователя» и не из другой программы.",
        ],
        pending: [
          "Предыдущий запуск ядра adehq ещё не закончился.",
          "Подождите немного: adehq продолжит без вас.",
        ],
        previous_core: [
          "Прежнее ядро adehq ещё закрывается.",
          "Подождите минуту. Если не проходит, перезагрузите компьютер.",
        ],
        no_answer: [
          "Ядро adehq не отвечает.",
          "adehq пробует снова. Если не проходит, закройте adehq и откройте ещё раз. Не помогло: перезагрузите компьютер.",
        ],
        start_timeout: [
          "Ядро adehq не успело запуститься.",
          "adehq пробует снова. Если компьютер занят обновлением или проверкой антивируса, дайте ему закончить.",
        ],
        denied: [
          "Система не дала запустить ядро adehq или открыть его файлы.",
          "Проверьте, не заблокировал ли adehq антивирус и есть ли у вашей учётной записи доступ к папкам adehq.",
        ],
        disk_full: [
          "На диске нет места, и ядро adehq не может записать свои файлы.",
          "Освободите место. После этого adehq продолжит без вас.",
        ],
        session: [
          "Не удалось подготовить папки adehq.",
          "Закройте adehq и откройте ещё раз. Если не поможет, выйдите из системы и войдите снова.",
        ],
        stopped: ["Ядро adehq остановлено.", "adehq запускает его снова."],
        still_starting: [
          "Ядро adehq запускается больше 10 минут.",
          "После обновления оно сначала готовит данные, поэтому пока не выключайте компьютер. Если запуск так и не закончится, перезагрузите компьютер.",
        ],
        lost: [
          "Связь с ядром adehq прервалась.",
          "adehq восстанавливает её. Если связь рвётся снова и снова, перезагрузите компьютер.",
        ],
        other_version: [
          "Ядро adehq другой версии, чем это окно.",
          "Перезагрузите компьютер: после этого adehq запустит ядро своей версии.",
        ],
        unknown: [
          "Ядро adehq не запустилось или не отвечает.",
          "adehq пробует снова. Если не проходит, перезагрузите компьютер и приложите строку ниже к сообщению об ошибке.",
        ],
      },
      browser: {
        no_answer: [
          "adehq на компьютере не отвечает.",
          "Проверьте, что компьютер включён и не спит, а adehq на нём запущен.",
        ],
        stopped: [
          "adehq на компьютере остановлен.",
          "Откройте adehq на компьютере. После этого страница подключится без вас.",
        ],
        still_starting: [
          "adehq на компьютере запускается больше 10 минут.",
          "После обновления adehq сначала готовит данные, поэтому не выключайте компьютер. Посмотрите на его экран.",
        ],
        lost: [
          "Связь с adehq на компьютере прервалась.",
          "Страница восстанавливает её. Если связь рвётся снова и снова, проверьте сеть здесь и на компьютере.",
        ],
        other_version: [
          "Эта страница и adehq на компьютере разных версий.",
          "Обновите страницу.",
        ],
        unknown: [
          "Нет связи с adehq на компьютере.",
          "Проверьте, что компьютер включён и не спит, adehq на нём запущен, а у этого устройства есть сеть.",
        ],
      },
    },
    errorCode: (code: string) => `Код ответа: ${code}`,
    working: (what: string, phase: string | null) =>
      phase ? `${what}, этап: ${phaseNames[phase] ?? phase}…` : `${what}…`,
    firstRun: {
      title: "Репозитории в папке проектов",
      text: (root: string) =>
        `Git-репозитории, найденные прямо в ${root}. Добавьте нужные в список adehq.`,
      settings: "Папку проектов можно изменить в «Настройках».",
      loading: "Ищем репозитории…",
      none: (root: string) =>
        `В ${root} нет Git-репозиториев. Укажите путь через «Добавить существующий».`,
      /** S5a: the path dialog is a choice of «Новый проект» (projects.md 11). */
      noneWizard: (root: string) =>
        `В ${root} нет Git-репозиториев. Создайте проект или укажите папку через «Новый проект».`,
      allAdded: "Все найденные репозитории уже добавлены.",
      readFailed: (root: string) =>
        `Не удалось прочитать папку проектов ${root}.`,
      openSettings: "Открыть настройки",
      add: "Добавить",
      addLabel: (name: string) => `Добавить ${name} в adehq`,
      adding: "Добавляем",
      hide: "Скрыть",
    },
    pickPolicy: {
      keepEffort: "Оставить усилие в каждой строке",
      automaticTitle: "adehq подбирает сам",
      automaticHelp:
        "Это правила adehq для подключённых программ. Что запустится, зависит от аккаунтов и лимитов проекта.",
      automaticWithOwnHelp:
        "Это ваши общие правила. Что запустится, зависит от правил, аккаунтов и лимитов проекта.",
      accountModelVersion: "Версия зависит от аккаунта",
      automaticBack: "К автоматическому выбору",
      ownTitle: "Свои правила",
      ownHelp:
        "Для каждого вида работы можно изменить модель и усилие. Подключение программы сохраняет ваши правила.",
      firstInRules: "Первая по правилам",
      nextInRules: "Следующая по правилам",
      noConnectedRule: "Нет правила для подключённой программы",
      setModel: "Задать модель",
      groups: {
        people: {
          label: "Команда и общение",
          help: "Агенты, которые постоянно работают в команде или общаются с людьми.",
        },
        daily: {
          label: "Повседневная работа",
          help: "Мелкие поручения и повторяющаяся работа.",
        },
        build: {
          label: "Подготовка и реализация",
          help: "Найти ответ, написать код или продумать экран.",
        },
        review: {
          label: "Проверка и риски",
          help: "Проверка работы и изменения, связанные с деньгами, безопасностью или данными.",
        },
      },
      kindHelp: {
        standing:
          "Агенты, которые постоянно работают в команде, например PM и лид.",
        client: "Агент переписывается с людьми от имени команды.",
        helper:
          "Мелкие поручения. Например, найти файл или кратко пересказать заметку.",
        routine:
          "Повторяющаяся работа. Например, собрать проект, запустить тесты или сделать правку по образцу.",
        research:
          "Прочитать код, логи или источники и объяснить, что произошло.",
        implementation: "Написать код по описанию задачи.",
        review: "Проверить работу другого агента.",
        critical: "Работа с деньгами, безопасностью или переносом данных.",
        design: "Продумать внешний вид экранов и как ими пользоваться.",
      },
      oneProgram: "Всё на одной программе",
      oneProgramHelp:
        "В каждом списке останутся правила для этой программы. Если их нет, добавится выбранная модель.",
      replaceEverywhere: "Заменить модель везде",
      replaceEverywhereHelp: "Меняет эту модель сразу во всех правилах.",
      bulkProjectOverrides: "Правила отдельных проектов останутся прежними.",
      modelToReplace: "Какую модель заменить",
      applyToDraft: "Применить к черновику",
      bulkChanges: (count: number) => `Правила, которые изменятся (${count})`,
      bulkGeneral: "Общие правила",
      bulkManualModel:
        "Список моделей аккаунта недоступен. Введите ID из программы. Усилие в правилах не будет задано.",
      bulkUnavailable:
        "Выберите доступную модель и усилие, чтобы строки в списках не повторялись.",
      undoChanges: "Вернуть как было",
      updateModel: (model: string) => `Обновить строку до ${model}`,
      kinds: {
        standing: "Постоянные роли",
        client: "Диалоги с клиентами",
        helper: "Помощь",
        routine: "Рутинные задачи",
        research: "Исследование",
        implementation: "Реализация",
        review: "Ревью",
        critical: "Критические задачи",
        design: "Дизайн",
      },
      client: "Программа агента",
      chooseClient: "Выберите",
      chooseModel: "Выберите модель",
      noModels: "В каталоге нет моделей",
      defaultSuggestions: (account: string, program: string) =>
        `Варианты из аккаунта ${program} по умолчанию (${account}).`,
      lastKnownSuggestions: (account: string, program: string) =>
        `Последние известные варианты из аккаунта ${program} по умолчанию (${account}).`,
      suggestionsUnavailable: "Нет вариантов из аккаунта по умолчанию.",
      enterModelId: "Ввести ID модели…",
      useModelId: "Использовать ID",
      cancelModelId: "Отмена",
      finishModelId: "Примените ID модели или отмените ввод.",
      invalidModelId: "Введите корректный ID модели без пробелов.",
      savedModelId: "Сохранённый ID модели",
      clearEffort: "Сбросить усилие",
      fixedEffort: "Задано моделью",
      chosenEffort: "Выбирает adehq",
      noEffortOptions: "Нет вариантов усилия",
      strengthComparison: (model: string) =>
        `Сильнее или слабее, чем ${model}?`,
      chooseStrength: "Выберите сравнение",
      strengthWeaker: "Слабее",
      strengthSame: "Примерно так же",
      strengthStronger: "Сильнее",
      invalidStrength: (model: string) =>
        `Недопустимая сила модели. Выберите сравнение с ${model}.`,
      addRule: "Добавить правило",
      ownList: "Ваш список. Новые модели adehq сюда сам не добавит.",
      releaseList: "Вернуть список adehq",
      removeRule: "Удалить",
      moveUp: "Выше",
      moveDown: "Ниже",
      moved: (from: number, to: number) =>
        `Правило ${from} теперь на позиции ${to}.`,
      row: (number: number) => `Правило ${number}`,
      editJson: "Исправьте черновик в JSON, чтобы редактировать правила здесь.",
      accountPlan: "adehq выбирает из аккаунтов проекта.",
      ruleOrder:
        "Правила в каждом разделе проверяются сверху вниз. adehq берёт первое, по которому можно запустить агента.",
      returnToForm: "Закройте JSON, чтобы вернуться к форме.",
      jsonOnly:
        "В JSON можно переопределить уровни известных моделей и изменить риск, недельный темп, ограничения владельца, запасной тип задач, паузы моделей, правила аккаунтов, резерв Claude и настройки проектов.",
      untilFormat: "ДД.ММ.ГГГГ ЧЧ:ММ",
      untilInvalid:
        "Введите действительные местные дату и время в указанном формате.",
      advanced: "Правила в JSON, для опытных",
      document: "Правила в JSON",
      invalidJson: "Исправьте синтаксис JSON.",
      objectRequired: "Правила должны быть объектом JSON.",
      duplicateKey: (key: string) =>
        `Поле «${key}» встречается дважды в одном объекте.`,
      tooLarge: "Размер правил превышает 256 КиБ.",
      diagnostic: (pointer: string, reason: string) => `${pointer} · ${reason}`,
      invalidValue: "Ядро отклонило это значение.",
      reasons: {
        missing_field: "Не заполнено обязательное поле.",
        unknown_field: "Это поле не поддерживается.",
        unknown_version: "Эта версия правил не поддерживается.",
        unknown_value: "Выберите допустимое значение.",
        invalid_type: "Значение имеет неверный тип.",
        invalid_format: "Значение имеет неверный формат.",
        invalid_range: "Значение вне допустимого диапазона.",
        invalid_value: "Недопустимое значение.",
        malformed_json:
          "Ошибка в записи JSON: лишняя или пропущенная запятая, кавычка или скобка.",
        duplicate_key: "Поле встречается больше одного раза.",
        duplicate_value: "Значение встречается больше одного раза.",
        duplicate_option: "Модель с таким усилием уже есть в списке.",
        invalid_time: "Укажите корректную дату и время.",
        unknown_reference:
          "Аккаунт или проект, на который ссылается правило, не найден.",
        references_unavailable: "Ядро не смогло проверить аккаунты и проекты.",
        too_large: "Размер правил превышает 256 КиБ.",
        unreadable: "Ядро не смогло прочитать файл правил.",
        required: "Это поле обязательно.",
        hold_expiry_range: "Укажите время в пределах ближайших 30 дней.",
        stale_hold: "Эту паузу заменили. Обновите список и попробуйте снова.",
        copy_failed:
          "Не удалось сохранить копию повреждённого файла, поэтому он не заменён. Проверьте место на диске и доступ к папке.",
      },
      damaged:
        "Файл правил повреждён. Ниже его текст. Исправьте ошибку и сохраните: паузы и запреты из файла останутся.",
      damagedHidden:
        "Файл правил повреждён, и показать его нельзя: он больше 256 КиБ или это не текст. Исправьте его в другой программе или возьмите правила adehq.",
      damagedDraft:
        "Файл правил повреждён. В редакторе ваш черновик, а не текст файла. Если сохранить черновик, он заменит файл.",
      damagedText: "Текст повреждённого файла",
      file: (path: string) => `Файл: ${path}`,
      place: (line: number, column: number) =>
        `Строка ${String(line)}, символ ${String(column)}:`,
      damagedStarts:
        "Пока файл не исправлен, adehq сам агентов не запускает. Вы можете запустить агента вручную, если сами выберете аккаунт.",
      copyNote: "Перед заменой adehq сохранит копию файла рядом с ним.",
      savedWithCopy: (path: string) =>
        `Правила сохранены. Копия повреждённого файла: ${path}`,
      takeRelease: "Взять правила adehq",
      losses: "Ваши правила из файла пропадут:",
      loss: {
        pauses: (names: string) =>
          `Паузы проектов: ${names}. adehq снова будет запускать там агентов.`,
        models: (names: string) => `Запреты моделей: ${names}`,
        limits: "Пределы усилия и правило для Fable",
        accounts: (names: string) => `Правила аккаунтов: ${names}`,
        reserve: "Резерв Claude",
        fallback: "Запасной тип задач",
        kinds: (names: string) => `Ваши списки моделей: ${names}`,
        projects: (names: string) => `Другие правила проектов: ${names}`,
      },
      lossesUnknown:
        "Все ваши правила из файла пропадут: паузы проектов, запреты моделей, пределы усилия, правила аккаунтов и ваши списки моделей. В проектах, стоявших на паузе, adehq снова будет запускать агентов.",
      unreadable: {
        no_access: "У adehq нет доступа к файлу.",
        is_folder: "На месте файла папка.",
        system: (cause: string) => `Система не дала прочитать файл: ${cause}.`,
      },
      correctFile: "Исправьте это и загрузите правила заново.",
      repair: "Сохранить исправление",
      conflict:
        "Сохранённые правила изменились, пока вы их редактировали. Ваш черновик сохранён в редакторе.",
      currentPolicy: "Текущие сохранённые правила",
      currentInvalid: "В текущем файле правил есть ошибка.",
      loadFailed: "Не удалось загрузить правила выбора моделей.",
      loadLatest: "Загрузить текущие правила для сравнения",
      rebase: "Перенести правки",
      rebaseHelp:
        "Ваши правки будут перенесены в текущие правила. Если одно поле изменилось в обеих версиях, его можно проверить перед сохранением.",
      rebaseRepair:
        "Ваш черновик останется в редакторе. При сохранении он заменит текущий файл с ошибкой.",
      reviewOverlap:
        "Эти поля изменились в обеих версиях. В черновике остались ваши значения. Сравните их с сохранёнными правилами перед записью.",
      reload: "Загрузить правила заново",
      discard: "Сбросить черновик и загрузить правила",
      discardPrompt:
        "Сбросить несохранённые правки и загрузить правила с диска?",
      confirmDiscard: "Сбросить правки",
      keepDraft: "Продолжить редактирование",
      save: "Проверить и сохранить",
      unchanged: "Чтобы сохранить правила, внесите изменения.",
      saved: "Правила сохранены.",
      working: "Ждём ответа ядра…",
      disconnected:
        "Подключитесь к ядру как владелец, чтобы изменить настройки.",
      requestFailed: "Запрос к ядру завершился ошибкой.",
      holds: "Аккаунты на паузе",
      noHolds: "Сейчас ни один аккаунт не на паузе.",
      expires: (date: string) => `До ${date}`,
      add: "Поставить на паузу",
      refresh: "Обновить паузы",
      lift: "Снять паузу",
      liftScope: (account: string) =>
        `Выберите проект, в котором будет записано снятие паузы с аккаунта «${account}».`,
      confirmLift: "Подтвердить снятие паузы",
      chooseProject: "Выберите проект",
      project: "Проект",
      account: "Аккаунт",
      chooseAccount: "Выберите аккаунт",
      until: "До (местное время)",
      reason: "Причина",
      holdScope:
        "Аккаунт будет на паузе во всех проектах до 30 дней. Запись о паузе появится в истории выбранного проекта.",
      set: "Включить паузу",
      cancel: "Отмена",
      impact: "Подтвердите паузу последней подписки",
      confirmScope: (account: string, date: string) =>
        `Аккаунт «${account}» будет на паузе до ${date}.`,
      affectedProjects: "Проекты без подписки:",
      otherProjects: (count: number) => `Других затронутых проектов: ${count}`,
      noImpact:
        "Последствия изменились. Теперь ни один проект не потеряет последнюю доступную подписку. Подтвердите паузу.",
      confirm: "Подтвердить паузу",
      backToHold: "Вернуться к настройке паузы",
    },
    projectsRoot: {
      title: "Папка проектов",
      change: "Изменить папку",
      path: "Абсолютный путь к папке",
      save: "Сохранить папку",
      saving: "Сохраняем папку",
      saved: "Папка проектов изменена.",
      cancel: "Отмена",
      found: "Найденные репозитории",
    },
    /** core-ipc 4.4.9: «Уборка рабочих папок задач». */
    cleanup: {
      modes: {
        off: "Не убирать",
        suggest: "Предлагать",
        automatic: "Убирать автоматически",
      },
      inherit: (mode: string) => `Как на компьютере: ${mode}`,
      suggestHint: "Список будет на вкладке «Worktree» проекта.",
      automaticHint:
        "adehq сам удаляет такие папки, когда пройдёт указанный срок. Проверяет после закрытия задачи и раз в сутки. Папки с несохранённой работой, открытым терминалом или запущенной программой и закреплённые остаются.",
      daysPlace: "Срок задаётся в «Настройках» → «Папка проектов».",
      onComputer: (value: string) => `${value}. Меняется на компьютере.`,
      inheritOnComputer: (mode: string) =>
        `Как на компьютере: ${mode}. Меняется там же.`,
    },
    newProject: {
      title: "Добавить существующий",
      path: "Путь к папке проекта",
      hint: (root: string) =>
        `Git-репозиторий внутри ${root}, кроме папки .worktrees.`,
      submit: "Добавить",
      cancel: "Отмена",
      adding: "Добавляем проект",
    },
    worktrees: {
      remove: "Удалить",
      removeLabel: (folder: string) => `Удалить worktree ${folder}`,
      confirm: (path: string) => `Удалить папку ${path}?`,
      external: "Эта папка находится вне папки проектов.",
      deleteBranch: (branch: string) => `Удалить также ветку ${branch}`,
      ignored: (count: number) =>
        `Вместе с папкой будут удалены игнорируемые файлы (${count}).`,
      ignoredTruncated: "В списке показаны первые 100 позиций.",
      confirmRemove: "Да, удалить",
      cancel: "Отмена",
      removing: "Удаляем worktree",
      /** ADE-935: что сделать до удаления, после «Удалить» в строке папки. */
      first: {
        terminals: (names: readonly string[]) =>
          names.length > 1
            ? `Сначала завершите работу в терминалах ${quoted(names)}.`
            : `Сначала завершите работу в терминале${names.length === 1 ? ` ${quoted(names)}` : ""}.`,
        files: "Сначала сохраните файлы коммитом или удалите их.",
      },
      /** ADE-935: программы самого человека удалению не мешают. */
      confirmPrograms: (names: readonly string[]) =>
        names.length > 1
          ? `В папке работают программы ${quoted(names)}, их несохранённая работа может пропасть. Всё равно удалить?`
          : `В папке работает программа${names.length === 1 ? ` ${quoted(names)}` : ""}, её несохранённая работа может пропасть. Всё равно удалить?`,
      checkChanges: "Проверьте, что изменилось, потом удалите папку.",
      /** ADE-685: the folder is gone, and the core kept its branch. */
      branchKept: {
        not_merged: (branch: string) =>
          `Папка удалена, а ветка ${branch} осталась: её коммитов нет в основной ветке.`,
        moved: (branch: string) =>
          `Папка удалена, а ветка ${branch} осталась: она изменилась, пока шло удаление.`,
        checked_out: (branch: string) =>
          `Папка удалена, а ветка ${branch} осталась: она открыта в другом worktree.`,
        git_failed: (branch: string) =>
          `Папка удалена, а ветка ${branch} осталась: Git вернул ошибку.`,
        other: (branch: string) =>
          `Папка удалена, а ветка ${branch} осталась: удалить её не удалось.`,
      },
      reconciling: "Сверяем список с Git",
      createTitle: "Новый worktree",
      task: "Папка задачи",
      taskHint:
        "Строчные латинские буквы, цифры и дефис, до 64 символов. Папка появится в .worktrees рядом с проектом.",
      branch: "Новая ветка",
      branchHint: (task: string) =>
        task ? `Пусто: ветка ${task}.` : "Пусто: как папка задачи.",
      base: "От ветки",
      create: "Создать",
      creating: "Создаём worktree",
      created: (folder: string) => `Worktree ${folder} создан.`,
      /** ADE-486: who is in a folder, who was there last, and its tasks. */
      people: {
        now: "Сейчас здесь",
        elsewhere: (title: string) => `${title}, терминал не из этого проекта`,
        nobody: "Сейчас здесь никого нет",
        offline: `Нет связи с ${appName}. Кто сейчас в папке, неизвестно.`,
        unconfirmed: `Здесь могли остаться запущенные программы: ${appName} не смог проверить, что они завершились.`,
        last: "Работал последним",
        lastFailed: "Не удалось узнать, кто работал здесь раньше",
        task: "Задача",
        more: (count: number) => `Ещё ${numbers.format(count)}`,
        noTask: "Без задачи",
        tasksFailed: "Не удалось загрузить задачи",
      },
      /** ADE-935: одна строка на папку. */
      table: {
        columns: {
          task: "Задача",
          branch: "Ветка",
          who: "Кто здесь",
          unsaved: "Не сохранено в Git",
        },
        main: "Основная",
        nobody: "никого",
        offline: "неизвестно, нет связи",
        last: (title: string, at: string) => `последним был ${title}, ${at}`,
        more: (count: number) => `и ещё ${numbers.format(count)}`,
        unknown: "изменения не прочитаны",
      },
      /** ADE-545: уборка папок завершённых задач (core-ipc.md 4.4.9). */
      cleanup: {
        title: "Уборка",
        summary: (ready: number, stay: number) =>
          `Можно убрать: ${numbers.format(ready)}. Останутся: ${numbers.format(stay)}.`,
        nothing: "Убирать пока нечего",
        choose: "Убрать…",
        byItself: `${appName} сам проверяет папки раз в сутки и после закрытия задачи.`,
        lastCheck: (iso: string) => `Последняя проверка: ${moment(iso)}`,
        checking: (done: number, total: number) =>
          `Проверяем папки: ${numbers.format(done)} из ${numbers.format(total)}`,
        ready: "Можно убрать",
        readyNote: (tasks: number) =>
          `${tasks > 1 ? "Задачи закрыты" : "Задача закрыта"}, изменения уже в основной ветке.`,
        byHand: "Можно убрать вручную",
        stays: "Останутся",
        remove: (count: number) =>
          `Убрать выбранные (${numbers.format(count)})`,
        confirm: "Удалить эти папки? Ветки останутся.",
        removing: (done: number, total: number) =>
          `Убираем: ${numbers.format(done)} из ${numbers.format(total)}`,
        removed: (count: number, size: string | null) =>
          `Убрано: ${numbers.format(count)}.${size ? ` Освободилось ${size}.` : ""}`,
        kept: (count: number) =>
          `Не убрано: ${numbers.format(count)}. ${count === 1 ? "Причина указана в её строке." : "Причина указана у каждой папки."}`,
        notRemoved: "Не удалось убрать.",
        finish: "Закончить удаление",
        off: "Уборка выключена в настройках",
        pin: "Не убирать эту папку",
        pinned: "Закреплена",
        history: "Что убрано за 30 дней",
        historyEmpty: "За 30 дней ничего не убрано",
        historyMore: "Показать ещё",
        removedAt: (iso: string) => moment(iso),
        /** After the title of a folder that has another one's. */
        madeAt: (iso: string) => `создана ${moment(iso)}`,
        sizeUnknown: "размер неизвестен",
        by: {
          automatic: "автоматически",
          owner: "вами",
          phone: "с телефона",
          role: "агентом",
          cli: "из командной строки",
        },
        leftover: (path: string) =>
          `Папка удалена не полностью, остаток: ${path}`,
        failed: (error: string) => `Удалить не получилось: ${error}`,
        files: (names: string, more: number, count: number) =>
          `${names}${more ? ` и ещё ${numbers.format(more)}` : ""}, всего файлов: ${numbers.format(count)}`,
        closed: (iso: string) => `Задача закрыта ${at(iso)}.`,
        cutOff:
          "Удаление прервалось на середине, часть файлов уже удалена. Ветка цела, удаление можно закончить.",
        cutOffLine: "Удаление прервалось на середине:",
        cutOffNew: (count: number) =>
          `Удаление прервалось на середине, а в папке есть новые файлы: ${numbers.format(count)}. Перенесите их в другое место, потом закончите удаление.`,
        reasons: {
          pinned: () =>
            "Закреплена вами. Снимите отметку «Не убирать эту папку», если она больше не нужна.",
          external: () => "Лежит вне папки проектов. Удалить её можно здесь.",
          busy: () => "Папка сейчас создаётся или удаляется.",
          missing: () =>
            "Папки нет на месте. Подключите диск или верните папку.",
          in_use: (names: readonly string[]) =>
            names.length === 0
              ? "Останется: здесь открыт терминал."
              : names.length === 1
                ? `Останется: здесь открыт терминал ${quoted(names)}.`
                : `Останется: здесь открыты терминалы ${quoted(names)}.`,
          may_be_in_use: () =>
            `Здесь могли остаться запущенные программы. После перезагрузки компьютера ${appName} проверит ещё раз.`,
          outside_program: (programs: readonly string[]) =>
            programs.length > 1
              ? `Останется: в папке работают программы ${quoted(programs)}.`
              : `Останется: в папке работает программа${programs.length === 1 ? ` ${quoted(programs)}` : ""}.`,
          will_resume: (name: string | undefined) =>
            `Агент ${name ? `${name} ` : ""}должен продолжить здесь работу. Дайте ему продолжить или остановите его.`,
          task_open: (keys: readonly string[]) =>
            keys.length === 0
              ? "Задача ещё открыта."
              : keys.length === 1
                ? `Задача ${keys.join()} ещё открыта.`
                : `Задачи ${keys.join(", ")} ещё открыты.`,
          run_folder: () =>
            "В этой папке запускается проект. Выберите для запуска другую папку.",
          locked: (reason: string | null) =>
            `Папка заблокирована в Git${reason ? `: ${reason}` : ""}. Снимите блокировку: git worktree unlock.`,
          submodules: () =>
            `В папке есть подмодули Git, такие папки ${appName} не удаляет. Удалите её в терминале.`,
          uncommitted: (count: number) =>
            `Останется: есть файлы, не сохранённые в Git (${numbers.format(count)}).`,
          changed_since_close: () =>
            "Останется: папка изменилась после закрытия задачи.",
          not_in_main: (recorded: boolean) => notInMain(recorded),
          pushed_only: (recorded: boolean) => notInMain(recorded),
          ignored_files: (names: string) =>
            `Есть файлы, которых нет в Git: ${names}. Проверьте их и удалите папку здесь.`,
          not_by_ade: () => `Папку создал не ${appName}, сам он её не удалит.`,
          no_closed_task: () => "У папки нет задачи.",
          removal_failed: (error: string) =>
            `В прошлый раз удалить не получилось: ${error}. ${appName} попробует ещё раз.`,
          waiting: (until: string) =>
            `Можно будет убрать автоматически ${at(until)}.`,
          not_checked: (onlyPrograms: boolean): string =>
            onlyPrograms
              ? `На этой системе ${appName} не видит, какие программы открыты в папке, поэтому только предлагает.`
              : "Не удалось проверить папку, поэтому она остаётся. Откройте вкладку ещё раз или проверьте папку в терминале.",
          changed_since_plan: () =>
            "Пока список был открыт, папка изменилась. Она осталась.",
        },
      },
    },
    sandbox: {
      create: "Создать песочницу",
      creating: "Создаём песочницу",
      remove: "Удалить песочницу",
      confirm: (path: string) =>
        `Остановить роли и удалить папку ${path} вместе с её рабочими копиями?`,
      confirmRemove: "Да, удалить песочницу",
      removing: "Удаляем песочницу",
      inspectPaths: (paths: string) =>
        `${appName} не смог подтвердить, что эти пути принадлежат песочнице. Проверьте ${paths}.`,
      roles: "Роли песочницы",
      client: "ade-replay",
    },
    settings: {
      remove: "Убрать из adehq",
      confirm: (name: string) =>
        `Убрать ${name} из списка adehq? Папка, ветки и worktree на диске останутся, добавить проект можно снова.`,
      confirmRemove: "Да, убрать",
      cancel: "Отмена",
      removing: "Убираем проект",
    },
    /** ADE-10r: the window and the running core come from different builds. */
    build: {
      other: "Ядро adehq осталось от другой сборки.",
      builds: (own: string, core: string | null) =>
        `Окно: ${own}, ядро: ${core ?? "без номера сборки"}.`,
      restart: "Перезапустить ядро",
      counting: "Спрашиваем ядро, сколько терминалов работает…",
      confirm: (running: number) =>
        `${
          running === 0
            ? "Сейчас в ядре нет работающих терминалов."
            : `Сейчас в ядре ${counted(running, {
                one: "терминал работает",
                few: "терминала работают",
                many: "терминалов работают",
                other: "терминала работают",
              })}.`
        } Перезапуск закроет все терминалы, и те, что откроются до него.`,
      confirmRestart: "Да, перезапустить",
      cancel: "Отмена",
      restarting: "Перезапускаем ядро и ждём новое…",
      waitingForSignIn: (client: string) =>
        `Агенты остановлены. Ждём, пока ${client} закончит проверку входа, это до 35 секунд.`,
      waitingForExit: "Агенты остановлены. Ждём, пока закроется ядро…",
      development:
        "Это окно из сборки для разработки и работает с установленным ядром. Перезапускать ядро отсюда не нужно.",
      reopen:
        "Рядом с этим окном нет ядра его сборки. Закройте окно и откройте установленный adehq заново, ядро остаётся работать.",
      replaced:
        "Файлы adehq обновились, а ядро работает из прежней сборки, и новый агент не смог бы сообщать, что он делает. Нажмите «Перезапустить ядро» вверху окна adehq на компьютере. Если кнопки нет, закройте окно и откройте adehq заново.",
      failed: "Ядро не перезапустилось.",
      reconnect: "Подключиться снова",
      incomplete: (reason: "timeout" | "other_build", build: string | null) =>
        reason === "timeout"
          ? "Новое ядро не подключилось за минуту."
          : `Новое ядро из другой сборки: ${build ?? "без номера сборки"}.`,
    },
    system: {
      connecting: "Ядро: подключаемся",
      elsewhere: "Ядро: подключено в другом окне",
      failed: "Ядро: недоступно",
      starting: "Ядро: запускается",
      ready: "Ядро: работает",
      degraded: "Ядро: работает с ограничениями",
      stopping: "Ядро: останавливается",
    },
    /** A saved conversation goes on in one place only; the terminal is named as its tab is. */
    conversationOpen: (terminal: string) =>
      `Этот разговор открыт в терминале «${terminal}». Завершите его там, потом продолжите здесь.`,
    /** Without the last sentence a person whose conversation is at work would press in circles. */
    conversationChanged: `Разговор изменился, пока ${appName} его копировал. Запустите ещё раз. Если он открыт где-то ещё, сначала остановите его там.`,
    /** An older Antigravity takes the person's own settings, which lead off the subscription. */
    antigravityRoute: {
      warning:
        "Включён вход через Google Cloud: работа может списываться там, а не с подписки.",
      provider: (version: string) =>
        `Агент не запущен: в этой версии Antigravity ваша настройка modelProvider перевела бы его с подписки на оплату по ключу API. Обновите Antigravity до ${version} или новее либо уберите modelProvider.`,
      cloud: (version: string) =>
        `Агент не запущен: в этой версии Antigravity вход через Google Cloud (настройка enableAdc) перевёл бы его с подписки на оплату через Google Cloud. Обновите Antigravity до ${version} или новее либо выключите enableAdc.`,
      both: (version: string) =>
        `Агент не запущен: в этой версии Antigravity ваши настройки modelProvider и enableAdc (вход через Google Cloud) перевели бы его с подписки на оплату по ключу API или через Google Cloud. Обновите Antigravity до ${version} или новее либо уберите обе настройки.`,
    },
    /** OpenCode does not start without a model the person chose or set. */
    openCodeModel: {
      notChosen:
        "Выберите модель: adehq не нашёл её в настройках OpenCode. Без неё OpenCode может отправить ваш текст своей бесплатной модели.",
      notFound: (model: string) =>
        `OpenCode не нашёл модель${model && ` ${model}`}. Проверьте вход и настройки OpenCode или выберите другую модель.`,
      notConfirmed: (model: string) =>
        `OpenCode не подтвердил модель${model && ` ${model}`}. Агент не запущен, текст не отправлен. Попробуйте ещё раз.`,
      contentUnreadable:
        "adehq не запустил OpenCode: не удалось прочитать его настройки в переменной окружения OPENCODE_CONFIG_CONTENT. Исправьте её значение или уберите переменную, затем перезапустите ядро adehq.",
      wentOnPicked: (model: string, before: string) =>
        `Агент продолжил на модели ${model}, выбранной в adehq. До перезапуска работала ${before}.`,
      wentOnSet: (model: string, before: string) =>
        `Агент продолжил на модели ${model} из настроек OpenCode. До перезапуска работала ${before}.`,
    },
    limitAdvice: {
      reached: (reset) =>
        reset
          ? `Выберите другой аккаунт или дождитесь сброса: ${moment(reset)}.`
          : "Выберите другой аккаунт или дождитесь сброса.",
      unknown: "Выберите другой аккаунт или попробуйте позже.",
    },
    /** Why an account cannot start, by the core's `reason` (accounts.md 6.4). */
    unusableKeyRoute: (path, vendor, host) =>
      host
        ? `В ${path} указан другой адрес сервиса: ${host}. Ключ ушёл бы туда, а не в ${vendor}, поэтому агент не запущен. Уберите этот адрес или выберите другой аккаунт.`
        : `Из-за настроек в ${path} ключ может уйти не в ${vendor}, поэтому агент не запущен. Уберите их или выберите другой аккаунт.`,
    keyRouteRefusal: (path: string, vendor: string, host?: string) =>
      host
        ? `В ${path} указан другой адрес сервиса: ${host}. Ключ не передан. Уберите этот адрес или выберите другой аккаунт.`
        : `Из-за настроек в ${path} ключ может уйти не в ${vendor}. Ключ не передан. Проверьте настройки или выберите другой аккаунт.`,
    unusable: {
      antigravity_version:
        "Для автозапуска обновите Antigravity до версии 1.5.32 или новее.",
      antigravity_settings: "Не удалось прочитать настройки Antigravity.",
      antigravity_adc:
        "Для запуска по подписке выключите вход через Google Cloud в настройках Antigravity (enableAdc).",
      antigravity_subscription_unverified: `${antigravityProof.missing} ${antigravityProof.checkSignIn}`,
      home_missing:
        "Папки аккаунта нет: её удалили, переместили или это не папка",
      home_changed:
        "На месте папки аккаунта теперь другая папка. Подтвердите, что это тот же аккаунт: «Настройки» → «Аккаунты».",
      own_home:
        "adehq не запускает роли в вашей собственной папке OpenCode. Добавьте для них отдельный аккаунт OpenCode: «Настройки» → «Аккаунты».",
      client_not_installed:
        "Программа для этого аккаунта не установлена на компьютере",
      signed_out: "В аккаунте не выполнен вход",
      expired: "Вход в аккаунт истёк",
      key_missing: "На этом устройстве нет ключа.",
      key_sign_in: "Не удалось войти по ключу API.",
      key_locked: "Ключ не прочитан: хранилище ключей закрыто.",
      key_removing: "Дождитесь удаления ключа.",
      key_rejected: "Поставщик отклонил этот ключ.",
      key_spending_off:
        "adehq пока не запускает агентов на этом ключе. Выберите другой аккаунт.",
      key_spending_replaced: "Траты выключены: ключ заменён.",
      key_spending_restored:
        "Траты выключены: данные adehq восстановлены из копии.",
      key_route: "Настройки клиента мешают запуску с ключом у его поставщика.",
      // ADE-183: a start the ceiling or the project's share holds (accounts.md 4.4).
      ceiling_reached:
        "Аккаунт дошёл до потолка, заданного для подписки: новые сессии на нём не запускаются до сброса лимита",
      ceiling_unknown:
        "Расход аккаунта неизвестен, поэтому потолок подписки не проверить: новые сессии на нём не запускаются",
      share_reached:
        "Проект дошёл до своего предела на этой подписке: новые сессии на ней не запускаются до сброса лимита",
      share_unknown:
        "Расход аккаунта неизвестен, поэтому предел проекта не проверить: новые сессии на нём не запускаются",
      overflow_maximum_exceeded:
        "Аккаунт превысил порог для резервного списка.",
      overflow_maximum_unknown:
        "Расход аккаунта за выбранный период неизвестен.",
      vendor_limit_reached: "Аккаунт исчерпал лимит подписки.",
      vendor_limit_unknown: "Текущий лимит подписки неизвестен.",
      account_held: "Аккаунт на паузе",
    } as Partial<Record<string, string>>,
    limitLeft: {
      week: "неделя",
      fiveHours: "5 часов",
      day: "день",
      month: "месяц",
      left: (windows: string) => `Осталось: ${windows}`,
      reached: "Лимит исчерпан",
      reachedWindow: (window: string) => `Лимит исчерпан (${window})`,
      reset: accountLimitReset,
      unknown: "Лимит неизвестен",
      awaitingReading: "Лимит сбросился, ждём новых данных",
      asOf: (line: string, iso: string, now: number) =>
        `${line} · на ${moment(iso, new Date(now))}`,
      apiKey: "Оплата по ключу",
      now: (account: string, line: string) => `Сейчас: ${account}, ${line}`,
      weekLeft: weeklyQuotaLeft,
    },
    /** ADE-485: the account a role starts on in a project with a plan (accounts.md 3.4). */
    launchAccount: {
      checkingCharges: "Проверяем доплату…",
      byPlan: (account: string) => `Автоматически: «${account}»`,
      byPlanNone: "Автоматически: сейчас нет аккаунта с запасом",
      byPlanChargeCheck: "Автоматически: доплату проверим при запуске",
      byPlanNoneUntil: (until: string) =>
        `В проекте сейчас нет аккаунта с запасом.${startable(until)}`,
      /** ADE-620: the person picked the client, and the plan cannot start it. */
      byPlanNoAccountOf: (client: string) =>
        `Автоматически: нет аккаунта ${client}`,
      byPlanNoModelFor: (client: string) =>
        `Автоматически: нет модели для ${client}`,
      byPlanOverloaded: "Автоматически: модель сейчас перегружена у поставщика",
      byPlanOverloadedLine: (until?: string) =>
        `Модель сейчас перегружена у поставщика.${again(until)}`,
      byPlanSlowed: (until?: string) =>
        `Лимит подходящего аккаунта на исходе.${startable(until)}`,
      planPick: (client: string, model: string) =>
        `adehq запустит агента в ${client} с моделью ${model}.`,
      /** ADE-582: the core names nobody, and the plan can give any client. */
      planPicks: "Выберет adehq",
      /** ADE-605: the same on a card of the common list, which has no column names. */
      planPicksAll: "Программу, модель и аккаунт выберет adehq",
      planPicksAccount: "Аккаунт выберет adehq",
      newPair: (pair: string) => `Программа и модель: ${pair}.`,
      paidStart: "Аккаунт платный: работа тратит деньги.",
      maybePaidStart: "Аккаунт может быть платным.",
      overageStart: "Сверх подписки возможна доплата.",
      noPlanLimits: (until?: string) =>
        `Сейчас ни на одном подходящем аккаунте не хватает лимита для запуска.${startable(until)}`,
      chooseFullAccount: "Выбрать аккаунт и запустить",
      chooseFullAccountHint:
        "Выберите аккаунт сами, чтобы всё равно запустить.",
      fullLimit: {
        used: (name: string, percent: number) =>
          `Аккаунт «${name}» использовал ${percent} % лимита.`,
        unknown: (name: string) => `Лимиты аккаунта «${name}» неизвестны.`,
        full: (name?: string) =>
          name
            ? `По последним данным лимит аккаунта «${name}» исчерпан.`
            : "По последним данным лимит аккаунта исчерпан.",
        fresh: (name?: string) =>
          name
            ? `Лимит аккаунта «${name}» исчерпан.`
            : "Лимит аккаунта исчерпан.",
        stale: (readAt: string) => {
          const date = new Date(readAt);
          const time = clock.format(date);
          return isToday(readAt)
            ? `В ${time} лимит был исчерпан, новее данных нет.`
            : `${longDate(date)} в ${time} лимит был исчерпан, новее данных нет.`;
        },
        resetMoment: (time: string) => longMoment(time),
        reset: (time: string) => `Ожидаемый сброс: ${time}.`,
        noReset: "Время сброса неизвестно.",
        startQuestion: "Всё равно запустить?",
        resumeQuestion: "Всё равно продолжить?",
        start: "Запустить",
        resume: "Продолжить",
        cancel: "Отмена",
      },
      overageUnknown: (account: string) =>
        `Не проверено, берёт ли «${account}» деньги, когда лимит подписки кончится.`,
      overagePossible: (account: string) =>
        `Когда лимит подписки кончится, «${account}» может тратить деньги сверх неё.`,
      moveNeedsChargeCheck: (account: string, quota: string) =>
        `На аккаунте «${account}» осталось ${quota}, но adehq туда не перейдёт, пока вы не подтвердите, что там нет доплаты.`,
      moveChecksProgram: (account: string, quota: string) =>
        `На аккаунте «${account}» осталось ${quota}. Перед переходом adehq проверит доплату.`,
      moveChargesPossible: (account: string, quota: string) =>
        `На «${account}» осталось ${quota}, но возможна доплата.`,
      currentLimitNearlyUsed: (account: string) =>
        `Лимит «${account}» почти кончился.`,
      /** In a replacement the person picks the client. */
      planModel: (model: string) => `Модель выберет adehq: ${model}.`,
      newByPlan: (account: string) =>
        `Начнётся на «${account}», этот аккаунт выбрал adehq`,
      newChosen: (account: string) =>
        `Начнётся на «${account}», этот аккаунт выбрали вы`,
      chosenBlocked: (account: string, reason: string) =>
        `Вы выбрали «${account}», но ${reason}. Нажмите, чтобы отдать выбор adehq или сменить аккаунт.`,
      same: (account: string) => `Продолжится на «${account}»`,
      sameMoved: (account: string) =>
        `Продолжится на «${account}»: на прежнем аккаунте нет места`,
      sameChosen: (account: string) =>
        `Продолжится на «${account}», этот аккаунт выбрали вы`,
      roleAccount: "это аккаунт агента",
      projectAccount: "это аккаунт проекта",
      defaultAccount: "это аккаунт по умолчанию",
      startsOn: (account: string, source: string) =>
        `Начнётся на «${account}», ${source}`,
      continuesOn: (account: string, source: string) =>
        `Продолжится на «${account}», ${source}`,
      resolvedChanged: (from: string, to: string) =>
        `Аккаунт изменился: теперь «${to}» вместо «${from}». Нажмите ещё раз.`,
      sameNotCarried: (account: string, chosen: string) =>
        `Продолжится на «${account}»: этот разговор нельзя перенести на «${chosen}». Ваш выбор подействует в новой сессии.`,
      refused: (account: string, reason: string) =>
        `Агент не запущен. Вы выбрали для него «${account}», но ${reason}.`,
      refusedRunning: (account: string, reason: string, replacing?: boolean) =>
        `${worksOn(replacing)}. Вы выбрали для него «${account}», но ${reason}.`,
      reasons: {
        limitUntil: (until: string) =>
          `лимит подписки исчерпан до ${moment(until)}`,
        limit: "лимит подписки исчерпан",
        ceiling: "он дошёл до потолка, заданного для подписки",
        share: "проект исчерпал свой предел на этой подписке",
        reserve: "он дошёл до порога для резервного списка",
        unread: "не удалось узнать, сколько лимита на нём осталось",
        held: (until: string) => `он на паузе до ${moment(until)}`,
        signedOut: "в нём не выполнен вход",
        unavailable: "сейчас он недоступен",
      },
      startByPlan: (account: string) => `Начать на «${account}»`,
      startByPlanNote:
        "Ваш выбор аккаунта снимется, дальше аккаунт будет выбирать adehq.",
      planNoRoom: "Другого аккаунта с запасом сейчас тоже нет.",
      planOverloaded: (until?: string) =>
        `adehq сейчас тоже не сможет запустить агента: модель перегружена у поставщика.${again(until)}`,
      /** ADE-620: a start on the chosen client that the plan refuses. */
      chosenClient: {
        noRoom: (client: string, until?: string) =>
          `В проекте сейчас нет аккаунта ${client} с запасом.${again(until)}`,
        held: (client: string, until: string) =>
          `В проекте нет свободного аккаунта ${client}: подходящий на паузе до ${moment(until)}.`,
        noAccount: (client: string) =>
          `В проекте нет аккаунта ${client}. Выберите аккаунт или другую программу агента.`,
        noModel: (client: string) =>
          `В правилах выбора нет модели для ${client}. Выберите модель или аккаунт.`,
        /** Where the plan sets the model and the form locks it. */
        noModelLocked: (client: string) =>
          `В правилах выбора нет модели для ${client}. Выберите аккаунт.`,
      },
      chooseAnother: "Выбрать другой аккаунт",
      limitOfferChanged:
        "Ничего не запущено: за это время изменился аккаунт или его лимит. Нажмите ещё раз.",
      changed: (from: string, to: string) =>
        `Агент не запущен: пока форма была открыта, аккаунт сменился с «${from}» на «${to}». Нажмите ещё раз, чтобы начать на «${to}».`,
      changedRunning: (from: string, to: string, replacing?: boolean) =>
        `${worksOn(replacing)}: пока форма была открыта, аккаунт сменился с «${from}» на «${to}». Нажмите ещё раз, чтобы начать на «${to}».`,
    },
    /** ADE-489: a start that an account's hold refused. */
    held: {
      account: (until: string) =>
        `Аккаунт на паузе до ${moment(until)}. Снимите паузу или выберите другой аккаунт.`,
      afterChoice: (until: string) =>
        `Пока агент запускался, его аккаунт поставили на паузу до ${moment(until)}. Запустите агента ещё раз: ${appName} выберет другой аккаунт.`,
      noneFree: (until: string) =>
        `Свободного аккаунта нет: подходящий аккаунт на паузе до ${moment(until)}.`,
    },
    /** ADE-560: the provider has no capacity for the model (docs/contracts/pick.md). */
    overloaded: {
      noneFree: (model: string, until?: string) =>
        `Агент не запущен: модель ${model} сейчас перегружена у поставщика, другой подходящей нет.${again(until)}`,
      noneFreeRunning: (model: string, until?: string, replacing?: boolean) =>
        `${worksOn(replacing)}: модель ${model} сейчас перегружена у поставщика, другой подходящей нет.${again(until)}`,
      named: (model: string) =>
        `Модель ${model} сейчас перегружена у поставщика: первый ответ может не прийти.`,
    },
    /** ADE-519: only slowing down near a limit keeps the plan's accounts from a start. */
    slowed: {
      noneFree: (until?: string) =>
        `Агент не запущен: лимит подходящего аккаунта на исходе.${startable(until)}`,
      noneFreeRunning: (until?: string, replacing?: boolean) =>
        `${worksOn(replacing)}: лимит подходящего аккаунта на исходе.${startable(until)}`,
    },
    /** ADE-631: the project's plan started nothing. `running`: the role's earlier agent works on. */
    planRefused: {
      limits: (running: boolean, until?: string, replacing?: boolean) =>
        `${refusedStart(running, replacing)}: в проекте сейчас нет аккаунта с запасом лимита.${startable(until)}`,
      unread: (running: boolean, until?: string, replacing?: boolean) =>
        `${refusedStart(running, replacing)}: не удалось узнать, сколько лимита осталось на аккаунтах проекта. Обновите данные на странице «Лимиты».${startable(until)}`,
      signIn: (running: boolean, replacing?: boolean) =>
        `${refusedStart(running, replacing)}: в аккаунтах проекта не выполнен вход. Войдите в «Настройках», в разделе «Аккаунты».`,
      other: (running: boolean, until?: string, replacing?: boolean) =>
        `${refusedStart(running, replacing)}: adehq не смог выбрать аккаунт.${startable(until)}`,
    },
    /** ADE-946: after a refusal of the plan, the account that only the person starts on. */
    startByHand: (account: string) =>
      `Агента можно запустить на «${account}», если выбрать этот аккаунт вручную.`,
    /** ADE-631: without a plan, the client has accounts and none is the default. */
    noDefaultAccount:
      "Аккаунт по умолчанию не выбран. Выберите аккаунт для запуска или назначьте аккаунт по умолчанию в «Настройках» → «Аккаунты».",
    /** ADE-565: a project on pause, where only the person starts an agent. */
    paused: {
      refused:
        "Проект на паузе. Снять её можно на компьютере владельца: «Настройки» → «Выбор моделей».",
      starts: (line: string) => `Проект на паузе. ${line}`,
      noPlan:
        "Проект на паузе, сам adehq агента не запустит. Чтобы запустить его всё равно, выберите аккаунт.",
      /** Where no list of accounts is at hand. */
      noPlanHere: "Проект на паузе, сам adehq агента не запустит.",
      planItem: "Автоматически: проект на паузе",
    },
    /** The refusal of a restart after a limit whose wait is over (ADE-484). */
    waitOver: "Агент уже не ждёт, перезапуск не нужен.",
    /** Другая программа держит базу, и ядро больше не повторяет нажатие (core-ipc.md 2.9). */
    storeHeld:
      "База данных adehq сейчас занята. Ничего не изменилось. Нажмите ещё раз.",
    /** Ответ агенту, остановка которого не закончилась вовремя (core-ipc.md 2.9). */
    answerUnheard:
      "Агент ещё останавливается и не получил ваш ответ. Нажмите ещё раз позже.",
    /** Переключатель, пока ядро сохраняет выбранное. */
    saving: "Сохраняем…",
    unusableFix: {
      install: "Как установить программу",
      missing: (path: string) => `Папки нет по пути ${path}`,
      moved:
        "Если вы перенесли папку, добавьте её на новом месте, а эту запись уберите.",
      addHome: "Добавить папку",
      removeEntry: "Убрать эту запись",
    },
    errors: {
      core_unreachable: "Ядро adehq не запустилось или не отвечает",
      connection_closed: "Связь с ядром adehq прервалась",
      not_connected: "Нет связи с ядром adehq",
      request_cut:
        "Связь прервалась. Неизвестно, успела ли adehq это выполнить: проверьте, прежде чем повторять.",
      unsupported: "Ядро пока не умеет это делать",
      not_ready: "Ядро ещё запускается",
      store_unavailable: "Хранилище ядра недоступно",
      shutting_down: "Ядро останавливается",
      invalid_argument: "Ядро не приняло введённые данные",
      not_found: "Такого объекта уже нет",
      already_exists: "Этот проект уже в списке",
      conflict: "Состояние изменилось, повторите действие",
      timeout: "Ядро не уложилось во время",
      unavailable: "Нужная программа недоступна",
      internal: "Внутренняя ошибка ядра",
      os_error: "Ошибка операционной системы",
      too_many_requests: "Слишком много запросов сразу",
      op_in_progress: "Эта операция ещё выполняется",
      interrupted: "Операцию прервал перезапуск ядра",
      role_running: "Агент этой роли уже работает",
      single_agent_project: "В этом проекте может быть только одна роль",
      not_idle: "Агент не подтвердил, что ждёт ввода, и продолжает работу",
      not_resumable: "Эту сессию сейчас нельзя продолжить",
      session_busy: "Эта сессия уже занята другим агентом",
      role_tab: "Управляйте этой вкладкой через действия роли",
      no_account: "Для этой программы агента нет зарегистрированного аккаунта",
      account_unusable: "Аккаунт сейчас недоступен",
      key_unusable: "Не удалось использовать ключ. Повторите попытку.",
      move_in_progress: "Эта роль уже переносится на другой аккаунт",
      no_move_target: "Этот аккаунт сейчас не подходит для переноса",
      metered_target: "Работа на этом аккаунте может стоить денег",
      move_not_supported: "Эту сессию сейчас нельзя перенести",
      client_not_installed: "Программа агента не установлена",
      path_not_found: "Папка не найдена",
      projects_root_not_writable: "Нет доступа на чтение и запись в эту папку",
      projects_root_inside_project: "Выберите папку за пределами репозитория",
      path_outside_root: "Папка вне папки проектов",
      path_unsupported: "Такой путь adehq не поддерживает",
      path_too_long: "Слишком длинный путь",
      not_a_repository: "Это не Git-репозиторий",
      not_main_worktree: "Это worktree, а не основная папка репозитория",
      project_key_taken: "Ключ проекта уже занят другим проектом",
      project_has_live_terminals: "У проекта работают терминалы",
      repository_identity_mismatch: "По этому пути теперь другой репозиторий",
      worktree_identity_mismatch: "Папку worktree подменили",
      base_not_found: "Ветка, от которой создаётся worktree, не найдена",
      base_moved: "Ветка, от которой создаётся worktree, сдвинулась",
      branch_exists: "Такая ветка уже есть. Укажите другое имя ветки.",
      branch_not_found: "Такой ветки нет",
      branch_checked_out: "Эта ветка уже открыта в другом worktree",
      invalid_branch_name: "Git не принимает такое имя ветки",
      worktree_path_taken: "Папка для этого worktree уже занята",
      worktree_is_main: "Основную папку проекта удалить нельзя",
      worktree_locked: "Worktree заблокирован в Git",
      worktree_dirty: "В worktree есть изменения или новые файлы",
      worktree_has_ignored:
        "В worktree есть игнорируемые файлы, удаление сотрёт их",
      worktree_has_holders: "В worktree работают терминалы",
      worktree_has_survivors: "В worktree могли остаться запущенные процессы",
      branch_not_merged_or_pushed:
        "Ветка не слита и не отправлена: удаление потеряет коммиты",
      branch_not_merged: "Ветка не слита в основную",
      external_needs_confirm:
        "Worktree вне папки проектов, нужно подтверждение",
      git_failed: "Git завершился с ошибкой",
      scan_failed: "Не удалось прочитать папку",
      pairing_code_invalid: "Код не подошёл",
      capability_revoked: "Это устройство отключили в настройках adehq",
      unauthenticated: "Ядро adehq не узнало это устройство",
      permission_denied: "Это действие доступно только на компьютере с adehq",
      folder_not_empty: "Папка не пуста",
      folder_taken: "На месте папки лежит файл или ссылка",
      registered_before: "Эта папка уже была проектом в adehq",
      creation_in_progress: "Эту папку уже создаёт другой новый проект",
      plan_changed: "План изменился, нужно подтвердить его снова",
      creation_cancelled: "Создание отменено",
      creation_finished: "Проект уже создан",
      creation_running: "Создание ещё идёт",
    } as Partial<Record<string, string>>,
    /** A step that needs models of two makers, in a project with one (strictness.md 2). */
    oneMaker: {
      refused:
        "Нужен аккаунт другого поставщика: код проверяет не та модель, что его писала",
      add: "Добавить аккаунт",
    },
    unknownError: (code: string) => `Ядро ответило ошибкой ${code}`,
    unexpected: "Неожиданная ошибка",
  },

  handover: {
    program: {
      otherClient: (source: string, target: string) =>
        `Сессию ${source} нельзя продолжить в ${target}. Новый агент получит контекст файлом.`,
      clientMismatch: (program: string) =>
        `Этот аккаунт относится к ${program}.`,
      cannotConfirmIdle: (program: string) =>
        `${program} не сообщает, что агент на паузе`,
      unsupported: (program: string) =>
        `adehq пока не умеет читать данные ${program}`,
      notInstalled: (program: string) => `программа ${program} не установлена`,
      noAccount: (program: string) => `у ${program} нет аккаунта`,
    },
    menu: "Заменить агента, модель или аккаунт…",
    menuWithoutAccount: "Заменить агента или модель…",
    menuSandbox: "Заменить агента…",
    newSessionNote: "Новая сессия получит контекст прежней.",
    title: "Заменить агента",
    busy: "Идёт передача агента. Дождитесь её конца или остановите агента.",
    disconnected: `Нет связи с ${appName}: дождитесь, пока она вернётся.`,
    asking: "Ответьте на вопрос ниже.",
    inputHeld: "Идёт передача: ввод временно закрыт",
    client: "Программа агента",
    now: "сейчас",
    clientReasons: {
      notInstalled: "не установлен",
      none: "нет аккаунта",
      unusable: (label: string) => `аккаунт «${label}» недоступен`,
      allUnusable: "аккаунты недоступны",
      unknown: "не удалось проверить",
    },
    account: "Аккаунт",
    profile: {
      title: "Восстановление профиля",
      changed: "Папка профиля изменилась",
      changedNext:
        "Проверьте папку и связанные настройки, прежде чем решать, регистрировать ли её.",
      missing: "Папка профиля отсутствует",
      missingNext:
        "Восстановите папку на компьютере или выберите другой аккаунт.",
      notDirectory: "По пути профиля находится не папка",
      notDirectoryNext:
        "Восстановите папку по этому пути на компьютере или выберите другой аккаунт.",
      unreadable: "Нет доступа к папке профиля",
      unreadableNext:
        "Проверьте права на папку на компьютере или выберите другой аккаунт.",
      unsupported: "Список моделей для этого аккаунта недоступен",
      unsupportedNext:
        "Используйте модель по умолчанию или введите идентификатор модели вручную.",
      auth: "Требуется вход в аккаунт",
      authNext:
        "Проверьте вход в разделе «Аккаунты» или выберите другой аккаунт.",
      denied: "Нет доступа к списку моделей",
      deniedNext:
        "Проверьте доступ в разделе «Аккаунты» или выберите другой аккаунт.",
      desktop:
        "Откройте adehq на компьютере, где зарегистрирован профиль, чтобы проверить его.",
      upgrade:
        "Обновите adehq и ядро на компьютере до версии с проверкой профиля или выберите другой аккаунт.",
      review: "Проверить профиль",
      reviewing: "Проверяем профиль и связанные настройки…",
      identity:
        "adehq не может подтвердить, что папка принадлежит прежнему аккаунту.",
      future:
        "Регистрация папки создаст отдельный аккаунт для будущих сессий. Текущие сессии, история, лимиты и права останутся у прежнего аккаунта. Настройки по умолчанию, проекты и роли сохранят прежний выбор, пока вы его не измените.",
      default: "Аккаунт Codex по умолчанию",
      defaultAffected:
        "По умолчанию по-прежнему выбран прежний аккаунт. Проверьте эту настройку.",
      projects: "Связанные проекты",
      roles: "Связанные роли",
      none: "Нет",
      cancel: "Отменить проверку",
      register: "Зарегистрировать для будущих сессий",
      registering: "Регистрируем папку…",
      expired: "Срок проверки истёк. Проверьте профиль снова.",
      reviewAgain:
        "Профиль или связанные настройки могли измениться. Проверьте профиль снова.",
      reviewFailed:
        "Не удалось проверить профиль. Попробуйте снова или выберите другой аккаунт.",
      uncertain:
        "Не удалось подтвердить результат. Проверьте раздел «Аккаунты», прежде чем повторять регистрацию.",
      success: "Профиль зарегистрирован",
      select: "Выбрать новый аккаунт",
      waitingForAccount: "Ждём появления нового аккаунта в списке…",
      freshSession:
        "Этот аккаунт зарегистрирован для будущих сессий. Чтобы использовать его, начните новую сессию.",
      chooseAccount: "Выберите доступный аккаунт для замены.",
      tryAccountOrRestoreFolder:
        "Попробуйте другой аккаунт или восстановите исходную папку профиля на компьютере.",
      restoreFolder:
        "Восстановите исходную папку профиля на компьютере, где зарегистрирован аккаунт.",
      attention: "Требует внимания",
      chooseRegistration: "Выберите новую регистрацию в поле «Аккаунт».",
      reviewFor: (label: string) => `Прежняя регистрация «${label}».`,
      registered: (label: string) =>
        `Аккаунт «${label}» можно выбрать в этой форме.`,
    },
    pickAccount: "Выберите аккаунт",
    defaultAccount: (label: string | null) =>
      label ? `По умолчанию · ${label}` : "По умолчанию",
    context: "Контекст",
    resume: "Продолжить эту сессию",
    fresh: "Новая сессия с передачей контекста",
    when: "Когда",
    wait: "Дождаться паузы",
    waitLimit: "до 10 минут",
    stopNow: "Остановить и применить сейчас",
    note: "Записка агента",
    askNote: "Попросить агента написать записку перед остановкой",
    noteWaiting: `${appName} ещё проверяет, можно ли попросить записку.`,
    noteFailed:
      "Не удалось проверить, можно ли попросить записку: нажмите «Повторить запрос».",
    confirmFirst: "Показать перед запуском, что получит новый агент",
    ownerNote: "Что передать дополнительно",
    ownerCount: (count: number, max: number) =>
      `${numbers.format(count)} из ${numbers.format(max)}`,
    receives: "Что получит новый агент",
    estimate: "Примерно: собрано до остановки и без записки",
    stays: "Контекст остаётся в сессии",
    loading: "Собираем…",
    estimating: `${appName} ещё собирает, что получит новый агент.`,
    previewFailed:
      "Не удалось собрать, что получит новый агент. Повторите запрос.",
    estimateFailed: `Заменить нельзя, пока ${appName} не соберёт, что получит новый агент: повторите запрос.`,
    retryEstimate: "Повторить запрос",
    show: "Показать",
    back: "Назад",
    packTitle: "Файлы для нового агента",
    packUnreadable: "Не удалось прочитать файлы.",
    packGone: `Эти файлы уже удалены: ${appName} хранит три последние передачи роли.`,
    submit: "Заменить",
    lines: {
      cache: "Первый ответ на новой модели перечитает весь разговор без кэша",
      unchecked: (client: string) =>
        `Смена модели при продолжении сессии для ${client} не проверена`,
      move: "Сессия переедет на другой аккаунт, как при переносе",
      moveChecked:
        "Аккаунт проверен по сохранённым данным, проверка повторится перед переносом",
      interrupts: "Текущий шаг агента прервётся",
      noteCost: "Займёт один ответ агента на текущем аккаунте, до 5 минут",
      noteOff: "Без записки новый агент получит конец разговора.",
      thin: "Новый агент получит только ветку и инструкции: задачи и истории разговора нет. Опишите задачу в поле ниже.",
    },
    resumeReasons: {
      pending: "Агент ещё не подтвердил сессию.",
      unverified: "Сессия не подтверждена.",
      missing: "Файл сессии недоступен.",
      lease_held: `Продолжить этот разговор пока нельзя: он открыт в терминале, или ${appName} ещё не убедился, что прежний процесс агента завершён.`,
      other_client:
        "Сессию другой программы нельзя продолжить. Новый агент получит контекст файлом.",
      not_found: "Аккаунт не найден.",
      client_mismatch: "Этот аккаунт относится к другой программе агента.",
      same_account: "Это тот же аккаунт.",
      plain_home:
        "Текущий или выбранный аккаунт хранит сессии в своей папке: перенести сессию нельзя.",
      client_not_yet:
        "Продолжить сессию на другом аккаунте можно только из вкладки агента и при исчерпанном лимите.",
      move_in_progress: "Уже идёт перенос этой сессии.",
      history_conflict:
        "В выбранном аккаунте уже есть сессия с тем же идентификатором.",
      one_account: "У Antigravity один аккаунт.",
      home: "Папка выбранного аккаунта недоступна.",
      signed_out: "В выбранном аккаунте не выполнен вход.",
      left_on_limit:
        "Роль уже ушла с этого аккаунта на лимите, и лимит ещё не сбросился.",
      metered: "Работа на этом аккаунте может стоить денег.",
      reading_full: "У выбранного аккаунта нет запаса по лимиту.",
      ceiling_reached: "Выбранный аккаунт дошёл до своего потолка.",
      share_reached: "Проект исчерпал свой предел на этом аккаунте.",
      overflow_maximum_exceeded:
        "Выбранный аккаунт превысил порог для резервного списка.",
      account_held: "Выбранный аккаунт на паузе.",
      unknown: "Продолжить сессию сейчас нельзя.",
    } satisfies Record<Common_AdapterHandoverResumeReason | "unknown", string>,
    noteReasons: {
      no_note_transport: "агент не может получить запрос на записку",
      not_requested: "вы её не просили",
      not_running: "агент не запущен",
      unverified: "сессия не подтверждена",
      client_cannot_confirm_idle:
        "программа агента не сообщает, что агент на паузе",
      not_idle: "агент сейчас работает",
      draft_possible: "в терминале может быть недописанный ответ",
      not_submitted: "запрос не дошёл до агента",
      tool_requested: "агент запросил действие",
      error: "агент ответил ошибкой",
      exited: "агент завершился",
      no_marker: "ответ пришёл без метки записки",
      too_long: "записка слишком длинная",
      empty: "записка пустая",
      timeout: "агент не прислал её за 5 минут",
      not_kept: "записку не удалось сохранить",
      unknown: "причина неизвестна",
    } satisfies Record<Common_AdapterHandoverNoteReason | "unknown", string>,
    unavailable: {
      session_pending: "сессия ещё не подтверждена",
      session_unverified: "сессия не подтверждена",
      unsupported_client: "adehq пока не умеет читать данные программы агента",
      file_missing: "файла сессии нет",
      file_unreadable: "файл сессии не читается",
      no_mailbox: "почты ролей пока нет",
      git_failed: "Git не ответил",
      timeout: "не успели прочитать",
      unreadable: "не читается",
      unknown: "нет данных",
    } satisfies Record<Common_AdapterHandoverUnavailable | "unknown", string>,
    rows: {
      task: "Задача",
      taskSource: {
        task_record: "из задачи роли",
        role_brief: "из описания роли",
        previous_pack: "из прошлой передачи",
        first_message: "из первого сообщения сессии",
      } satisfies Record<Common_AdapterHandoverTaskSource, string>,
      taskMissing: "не найдена: новый агент спросит вас",
      cut: "обрезана",
      worktree: "Состояние ветки",
      branch: (detail: Common_AdapterHandoverWorktreeDetail) => {
        const operations = {
          merge: "слияние",
          rebase: "rebase",
          cherry_pick: "cherry-pick",
        };
        const changes = [
          detail.staged ? `в индексе ${numbers.format(detail.staged)}` : "",
          detail.unstaged ? `изменено ${numbers.format(detail.unstaged)}` : "",
          detail.conflicted
            ? `конфликтов ${numbers.format(detail.conflicted)}`
            : "",
          detail.untracked ? `новых ${numbers.format(detail.untracked)}` : "",
        ].filter(Boolean);
        return [
          detail.branch ?? "ветка не определена",
          detail.ahead_of_default
            ? `${counted(detail.ahead_of_default, {
                one: "коммит",
                few: "коммита",
                many: "коммитов",
                other: "коммита",
              })} впереди ${detail.default_branch}`
            : `нет коммитов впереди ${detail.default_branch}`,
          changes.length ? changes.join(", ") : "без незакоммиченных изменений",
          detail.operation ? `идёт ${operations[detail.operation]}` : "",
        ]
          .filter(Boolean)
          .join(" · ");
      },
      unavailable: (reason: string) => `недоступно: ${reason}`,
      note: "Записка агента",
      noteRequested: "будет запрошена",
      noNote: (reason: string) => `не будет: ${reason}.`,
      excerpt: (turns: number) =>
        `Конец разговора: ${counted(turns, {
          one: "ход",
          few: "хода",
          many: "ходов",
          other: "хода",
        })}`,
      noExcerpt: (reason: string) => `Конца разговора нет: ${reason}.`,
      emptyExcerpt: "разговор пуст",
      instructions: "Инструкции проекта",
      files: (count: number) =>
        counted(count, {
          one: "файл",
          few: "файла",
          many: "файлов",
          other: "файла",
        }),
      none: "нет",
      fileState: {
        copied: "копируется",
        cut: "копируется с обрезкой",
      },
      listed: {
        personal: "личный файл, не передаётся",
        untracked: "не в Git",
        ignored: "Git его игнорирует",
        link: "ссылка",
        outside_repository: "вне репозитория",
        subfolder: "во вложенной папке, только упомянут",
        over_limit: "не поместился, только упомянут",
        unknown: "только упомянут",
      } satisfies Record<
        | NonNullable<Common_AdapterHandoverInstructionFile["reason"]>
        | "unknown",
        string
      >,
      messages: "Сообщения роли",
      noMailbox: "почты ролей пока нет",
      messageCount: (count: number) =>
        count
          ? counted(count, {
              one: "сообщение",
              few: "сообщения",
              many: "сообщений",
              other: "сообщения",
            })
          : "нет",
      sessions: "Прежние сессии",
    },
    step: {
      waiting: "Ждём паузы агента…",
      left: (time: string) => `осталось ${time}`,
      note: "Агент пишет записку…",
      of: (elapsed: string, total: string) => `${elapsed} из ${total}`,
      stopping: "Останавливаем агента…",
      building: "Собираем контекст…",
      starting: (client: string) => `Запускаем ${client}…`,
    },
    phases: {
      waiting_idle: "ожидание паузы",
      requesting_note: "записка агента",
      stopping: "остановка агента",
      building: "сборка контекста",
      confirming: "проверка перед запуском",
      starting: "запуск нового агента",
      done: "готово",
      failed: "ошибка",
      cancelled: "отмена",
    } satisfies Record<Common_AdapterHandoverPhase, string>,
    confirm: {
      ready: (size: string, client: string) =>
        `Собрано, что получит новый агент: ${size}. Проверьте перед запуском ${client}.`,
      review: "Проверить и запустить",
      title: (client: string) => `Файлы для ${client}`,
      goesTo: (vendor: string) =>
        `Уйдёт в ${vendor} вместе с первым сообщением нового агента`,
      goesToServer: (address: string, model: string) =>
        `Уйдёт на ваш сервер ${address}, модель ${model}, вместе с первым сообщением нового агента`,
      start: (client: string) => `Запустить ${client}`,
      cancel: "Отменить передачу",
      rebuild: "Собрать заново",
      changed:
        "Файлы изменились после сборки. Соберите их заново и проверьте ещё раз.",
      rebuilt: `Файлы изменились, ${appName} собрал их заново. Проверьте ещё раз.`,
    },
    result: {
      done: (names: readonly string[], more: number, size: string) => {
        const listed =
          more > 0
            ? `${names.join(", ")} и ещё ${numbers.format(more)}`
            : names.length > 1
              ? `${names.slice(0, -1).join(", ")} и ${names.at(-1)}`
              : (names[0] ?? "");
        return listed ? `Передано: ${listed} (${size})` : `Передано: ${size}`;
      },
      parts: {
        task: "задача",
        worktree: "состояние ветки",
        note: "записка агента",
        transcript: "конец разговора",
        instructions: "инструкции проекта",
        messages: "сообщения роли",
        sessions: "прежние сессии",
        owner_note: "ваш текст",
        role: "описание роли",
        header: "сведения о передаче",
      } satisfies Record<Common_AdapterHandoverPart["kind"], string>,
      accepted: "Новый агент принял передачу",
      noNote: (reason: string, excerpt: boolean) =>
        excerpt
          ? `Записки нет: ${reason}, передан конец разговора`
          : `Записки нет: ${reason}`,
      passed: "Что передано",
      dismiss: "Скрыть итог передачи",
      notIdle:
        "Агент не освободился за 10 минут и продолжает работать. Ничего не изменено.",
      failed: (phase: string, reason: string) =>
        `Передача не удалась на шаге «${phase}»: ${reason}.`,
      failedUnknown: "Передача не удалась.",
      stoppedNone: "Агент остановлен, новый не запущен",
      outgoingRuns: "Прежний агент продолжает работать.",
      incomingRuns: "Новый агент работает.",
      cancelled: "Передача отменена: агент остановлен, новый не запущен",
    },
    failure: {
      stopTimeout: "агент не остановился вовремя",
      buildTimeout: "контекст не собрался вовремя",
      timeout: "время вышло",
      codes: {
        interrupted: "передачу прервали",
        not_idle: "агент не освободился вовремя",
        internal: `внутренняя ошибка ${appName}`,
        conflict: "состояние роли изменилось",
        client_not_installed: "программа агента не установлена",
        no_account: "у программы агента нет аккаунта",
        account_unusable: "аккаунт нельзя использовать",
        spawn_failed: "новый агент не запустился",
        core_unreachable: `${appName} не ответил`,
        connection_closed: `связь с ${appName} прервалась`,
        not_connected: `не было связи с ${appName}`,
        unsupported: `эта версия ${appName} так не умеет`,
        not_ready: `${appName} ещё запускался`,
        store_unavailable: `данные ${appName} были недоступны`,
        shutting_down: `${appName} перезапускался`,
        invalid_argument: `${appName} не принял данные передачи`,
        unauthenticated: `${appName} не узнал это устройство`,
      } as Partial<Record<string, string>>,
      unknown: (code: string) => `${appName} ответил ошибкой ${code}`,
    },
    vendors: {
      claude_code: "Anthropic",
      codex: "OpenAI",
      qwen_code: "Alibaba Cloud",
      antigravity: "Google",
      open_code2: "OpenCode",
    } satisfies Record<Common_AccountClient, string>,
    errors: {
      handingOver: "Идёт передача агента: дождитесь её конца.",
      notIgnored:
        "Git этого репозитория не игнорирует папку .adehq, и файлы для нового агента могли бы попасть в коммит. Передача не начата.",
      notConfirming: "Передача уже не ждёт проверки.",
      shared: {
        core_unreachable: `${appName} не отвечает. Повторите через минуту.`,
        connection_closed: `Связь с ${appName} прервалась. Повторите, когда она вернётся.`,
        not_connected: `Нет связи с ${appName}. Повторите, когда она вернётся.`,
        unsupported: `Эта версия ${appName} так не умеет.`,
        not_ready: `${appName} ещё запускается. Повторите через минуту.`,
        store_unavailable: `Данные ${appName} сейчас недоступны. Повторите позже.`,
        shutting_down: `${appName} перезапускается. Повторите через минуту.`,
        invalid_argument: `${appName} не принял эти данные.`,
        timeout: `${appName} не успел ответить. Повторите.`,
        internal: `Внутренняя ошибка ${appName}.`,
        interrupted: `Перезапуск ${appName} прервал действие. Повторите.`,
        unauthenticated: `${appName} не узнал это устройство.`,
      } as Partial<Record<string, string>>,
      unknown: (code: string) => `${appName} ответил ошибкой ${code}.`,
    },
    size: (bytes: number) =>
      bytes < 1024
        ? `${numbers.format(bytes)} Б`
        : bytes < 1024 ** 2
          ? `${gigabytes.format(bytes / 1024)} КБ`
          : `${gigabytes.format(bytes / 1024 ** 2)} МБ`,
  },

  modelPicker: {
    savedListUnavailable:
      "Если эта модель больше не работает на аккаунте, выберите другую.",
    details: "Подробнее",
    search: "Название или версия",
    noMatches: "Модели не найдены",
    latestVersion: (family: string, model: string) =>
      `${family}, всегда новейшая (сейчас ${model})`,
    earlierVersions: "Прежние версии",
    hideEarlier: "Свернуть прежние версии",
    opusHint: "Сильнее, быстрее тратит лимит.",
    effortHint: "Выше усилие: дольше думает, тратит больше.",
    ultracodeHint: "Режим Claude Code с очень высоким усилием.",
    signIn: "Войдите в аккаунт, чтобы увидеть список моделей.",
    accessDenied:
      "У аккаунта нет доступа к списку моделей. Выберите другой аккаунт.",
    refreshFailedFrom: (time: string) =>
      `Не удалось обновить список моделей, показан от ${time}`,
    model: "Модель",
    effort: "Усилие",
    default: "По умолчанию",
    namedDefault: (model: string) => `По умолчанию · ${model}`,
    defaultFromAccount: (account: string) => `из настроек аккаунта ${account}`,
    defaultFromProject: "из настроек проекта",
    defaultFromEnvironment: "из среды запуска",
    defaultAccountSentence: (model: string, account: string) =>
      `${model}, из настроек аккаунта «${account}».`,
    defaultProjectSentence: (model: string) => `${model}, из настроек проекта.`,
    launchOrderDefault:
      "На другом аккаунте модель по умолчанию может отличаться.",
    defaultModelAndEffort: "Модель и усилие по умолчанию",
    other: "Другая модель…",
    notListed:
      "Модели нет в списке этого аккаунта. Выберите другую модель или аккаунт.",
    custom: "Идентификатор модели",
    /** The line under an identifier typed where no list exists (ADE-817). */
    identifierForm:
      "Поставщик и модель через косую черту, например anthropic/claude-sonnet-5-6.",
    samePrice: "Та же цена",
    free: "Бесплатно",
    paid: "Платно, модель по умолчанию бесплатна",
    priceDifference: (higher: boolean, factor: number) => {
      const difference = higher ? "дороже" : "дешевле";
      if (factor < 1.5) return `Чуть ${difference}`;
      const whole = Math.round(factor);
      return `В ${whole} ${pluralRules.select(whole) === "few" ? "раза" : "раз"} ${difference}`;
    },
    outputRate: (usd: number) =>
      `${usd.toLocaleString("ru-RU", { maximumFractionDigits: 6 })} $ за 1 млн токенов вывода`,
    configured: (program: string | undefined) =>
      `Из настроек ${program ?? "программы"}`,
    cached: (program: string | undefined) =>
      `Из кеша ${program ?? "программы"}`,
    provider: "От поставщика моделей",
    client: (program: string | undefined) =>
      `От ${program ?? "программы агента"}`,
    documented:
      "Названия из описания Claude Code: каждое означает новейшую модель",
    organization: "Модели этого аккаунта задаёт организация",
    unavailable: "Список моделей недоступен",
    fallback: "Используйте модель по умолчанию или введите её идентификатор.",
    refresh: "Обновить",
    refreshing: "Обновляем…",
    refreshed: "Список моделей обновлён",
    refreshFailed: "Не удалось обновить список моделей",
    tryLater: "Список недавно запрашивали. Повторите чуть позже.",
    offline: "Нет связи · показываем последний список моделей",
    levels: {
      none: "Без усилия",
      low: "Низкое",
      medium: "Среднее",
      high: "Высокое",
      xhigh: "Очень высокое",
      max: "Максимальное",
      persistent: "Настойчивое",
      ultra: "Ultra",
      ultracode: "Ultracode",
    },
  },
  refusedStart: {
    start: (who: string) => `«${who}» просит запустить этого агента`,
    relaunch: (who: string) => `«${who}» просит перезапустить этого агента`,
    lead: (who: string) => `«${who}» просит сделать этого агента лидом`,
    newRole: (role: string) => `Этот агент просит запустить «${role}»`,
    until: (account: string, reset: string) =>
      `, но лимит аккаунта «${account}» кончился. Сбросится ${moment(reset)}.`,
    undated: (account: string) =>
      `, но лимит аккаунта «${account}» кончился, когда сбросится, неизвестно.`,
    unknown: (account: string) =>
      `, но узнать лимит аккаунта «${account}» не удалось.`,
    byPerson: "Можно запустить самому.",
    running: "Пока работает прежний.",
    ready: "Лимит сбросился, агента можно запустить.",
    readyNewRole: (role: string) =>
      `Лимит сбросился, можно запустить «${role}».`,
    gotIt: "Понятно",
    open: "Открыть агента",
    actionError: "Не удалось обновить отказ в запуске.",
  },
  terminal: {
    ownerAttachments: {
      attach: "Прикрепить",
      attachFile: "Прикрепить файл",
      photos: "Фото",
      camera: "Камера",
      files: "Файлы",
      retry: "Повторить",
      connectionLost: "Связь прервалась",
      restarted: "Агент перезапущен. Прикрепите файл ещё раз",
      tooMany: "Не больше 8 файлов за раз",
      otherTab:
        "Во вкладке другого агента осталось вложение. Вставьте или уберите его там, потом повторите.",
      photoLarge: "Фото больше 10 МБ",
      fileLarge: "Файл больше 32 МБ",
      totalLarge: "Файлы вместе больше 64 МБ",
      photoFormat: "Не удалось открыть фото. Выберите JPEG или PNG",
      imageUnsupported: "Эта модель не видит картинки",
      imageFormat: "Для этого формата фото можно вставить путь к файлу",
      insert: "Вставить в строку",
      insertPath: "Вставить путь к файлу",
      copyPath: "Скопировать путь к файлу",
      copied: "Путь к файлу скопирован",
      copyFailed: "Выделите путь, чтобы скопировать его",
      progress: "Загрузка файла",
      cancel: "Убрать вложение",
      writing: "Вставляем в строку…",
      inserted: "Вложение добавлено в строку ввода. Отправьте сообщение агенту",
      uncertain: "Проверьте строку. Вложение могло вставиться",
      refused: "Сейчас в этот терминал нельзя вставить вложение",
      storage: "Не удалось сохранить вложение в папке агента",
      inProgress: "Завершите или отмените текущую загрузку",
      dropToAttach: "Отпустите, чтобы прикрепить",
      folder: "Папку прикрепить нельзя",
      unreadable: "Не удалось прочитать файл",
    },
    changingRole: "Меняем сессию агента…",
    startingRole: "Запускаем агента…",
    startLate:
      "Запуск ещё готовится и продолжится сам, нажимать снова не нужно.",
    role: {
      title: "Агент",
      resume: "Продолжить",
      restartSession: "Перезапустить ту же сессию",
      newSession: "Перезапустить с новой сессией",
      start: "Запустить",
      startFreshAfterRecovery: "Запустить с новой сессией",
      /** ADE-620: opens the program setting from the limit row. */
      changeClient: "Сменить программу",
      limitLine: (account: string | null, reset: string | null) =>
        `Лимит аккаунта${account ? ` «${account}»` : ""} исчерпан${reset ? `, сброс ${at(reset)}` : ""}.`,
      /** The role's state while its limit has reset and it stands (ADE-529). */
      limitWasReset: "Лимит сброшен",
      /** The limit has reset and the agent stands (docs/contracts/recovery.md). */
      limitPayer: (account: string | null, room: boolean) =>
        `Лимит аккаунта${account ? ` «${account}»` : ""} ${room ? "снова свободен" : "сброшен"}.`,
      limitReset: (account: string | null, restart: boolean) =>
        `Лимит аккаунта${account ? ` «${account}»` : ""} сброшен, но агент ещё не продолжил. ${restart ? "Напишите ему или нажмите «Перезапустить и продолжить»." : "Напишите ему."}`,
      /** The same where the account shows room and no announced reset is over (ADE-987). */
      limitRoom: (account: string | null, restart: boolean) =>
        `Лимит аккаунта${account ? ` «${account}»` : ""} снова свободен, но агент ещё не продолжил. ${restart ? "Напишите ему или нажмите «Перезапустить и продолжить»." : "Напишите ему."}`,
      /** adehq went on for such room once, and the limit refused again. */
      limitRefusedAgain: (restart: boolean) =>
        `Лимит отказал снова, хотя на аккаунте он показан свободным. ${restart ? "Напишите агенту или нажмите «Перезапустить и продолжить»." : "Напишите агенту."}`,
      limitHasRoom: "Лимит снова свободен",
      limitRefused: "Лимит отказал снова",
      notRestarted: (reason: string) =>
        `adehq не перезапустил его сам: ${reason}.`,
      goOn: "Перезапустить и продолжить",
      goOnWarning:
        "Сессия останется той же. Неотправленный черновик, сообщения в очереди и фоновые команды агента пропадут.",
      unsentHoldsMove:
        "Возможно, в терминале неотправленный текст. Аккаунт сменится сам, когда вы его отправите.",
      limitStartRefused:
        "Запустить на этом аккаунте сейчас не получится: смените аккаунт.",
      closeOptions: "Закрыть параметры",
      stop: "Остановить",
      stopNow: "Остановить сейчас",
      returnStopPending: "Ожидает остановки",
      /** The payer changed while the agent worked (docs/contracts/accounts.md 1.7). */
      lettersHeld: {
        program: "Программа агента",
        byKey: (program: string) =>
          `${program} сообщает о ключе API: работа может оплачиваться по нему, а не по подписке.`,
        // A key in the settings is no proof that it pays.
        byNamedKey:
          "В настройках указан ключ API, работа может оплачиваться по нему, а не по подписке.",
        byToken:
          "Подписка не подтверждена: программа вошла по токену, и adehq не видит, кто за него платит.",
        unanswered: (program: string) =>
          `${program} не отвечает, кто вошёл в аккаунт. adehq спросит снова.`,
        wait: "Письма и события для агента ждут.",
        signedOut: {
          nobody: (program: string) =>
            `В аккаунт ${program} никто не вошёл. Письма и события для агента ждут, пока вы не войдёте.`,
          expired: (program: string) =>
            `Вход в аккаунт ${program} истёк. Письма и события для агента ждут, пока вы не войдёте.`,
        },
        ownCommand:
          "Фоновая команда агента ещё идёт, после неё он может продолжить сам.",
        ownWork:
          "Фоновая работа агента ещё идёт, после неё он может продолжить сам.",
        goOn: "Всё равно продолжить",
        going: "Продолжаем…",
        failed: "Не получилось, нажмите ещё раз.",
      },
      onSpare: (reason: string) =>
        `Агент пока на запасном аккаунте: ${reason}.`,
      returnDelay: {
        working: "агент ещё работает",
        unfinished_task: "у агента есть незаконченная задача",
        unsent: "в поле ввода есть неотправленный текст",
        noReading: (account: string) =>
          `свежих данных о свободном лимите на «${account}» ещё нет`,
        noRoom: (account: string, until?: string) =>
          `на «${account}» снова нет места${until ? `, сброс ${moment(until)}` : ""}`,
        held: (account: string, until?: string) =>
          `аккаунт «${account}» на паузе${until ? ` до ${moment(until)}` : ""}`,
        billing: (account: string) =>
          `не подтверждено, что запуск на «${account}» без доплаты`,
        signIn: (account: string) => `на «${account}» нужен вход`,
        home: (account: string) => `папка аккаунта «${account}» недоступна`,
        leftOnLimit: (account: string) => `лимит «${account}» ещё не сбросился`,
        codexTrust: (account: string) =>
          `Codex на «${account}» ещё не подтвердил хуки adehq`,
        slowed: (account: string) =>
          `лимит «${account}» на исходе, остаток сохранён`,
        overloaded: (account: string) =>
          `модель на «${account}» сейчас перегружена у поставщика`,
        retry: (account: string) =>
          `adehq ещё раз проверит, можно ли вернуться на «${account}»`,
      },
      returnStopWarning:
        "При остановке сейчас черновик или запрос из очереди может потеряться.",
      /** A role that should hear the team and has no open wait (docs/contracts/tasks.md 9.2). */
      deaf: "не слышит сообщения",
      /** Under that mark in the role's own tab: what to do. */
      /** Nobody has to act: a worker, of whose letters the dispatcher or the PM is told. */
      deafIdle:
        "Агент сейчас не ждёт сообщений. Если письмо останется непрочитанным, adehq покажет его здесь.",
      unreadMail: "Непрочитанные сообщения",
      mailResumeRefusal: {
        room: "adehq остановил агента, чтобы он прочитал письма, но не запустил снова: лимит аккаунта закончился или достигнут порог проекта.",
        payer:
          "adehq остановил агента, чтобы он прочитал письма, но не запустил снова: не удалось подтвердить, что работу оплатит подписка.",
        start:
          "adehq остановил агента, чтобы он прочитал письма, но запустить снова не удалось.",
      },
      unreadWaitMark: (count: number) =>
        `не прочитал писем: ${numbers.format(count)}`,
      /** The mark by a role's name; its label names what is counted. */
      unreadMailCount: (count: number) =>
        counted(count, {
          one: "непрочитанное",
          few: "непрочитанных",
          many: "непрочитанных",
          other: "непрочитанных",
        }),
      unreadMailLabel: (count: number) =>
        counted(count, {
          one: "непрочитанное сообщение",
          few: "непрочитанных сообщения",
          many: "непрочитанных сообщений",
          other: "непрочитанного сообщения",
        }),
      remove: "Удалить роль",
      more: "Ещё действия",
      details: "Об агенте",
      /** ADE-539: opens «Код» at the folder the agent works in. */
      viewChanges: "Посмотреть изменения",
      dialog: "Диалог",
      cancel: "Отмена",
      account: "Аккаунт",
      model: "Модель",
      effort: "Усилие",
      limit: "Лимит",
      usage: "Токены за запуск",
      usageIncomplete: "Данные неполные",
      unknown: "Нет данных",
      dash: "—",
      default: "По умолчанию",
      limitReached: "Достигнут",
      /** Always after its label «Лимит». */
      limitUnknown: "неизвестен",
      limitUnread: `Лимит неизвестен: ${appName} не смог подключить к Claude Code свою строку состояния, а данные о лимите приходят через неё.`,
      lost: "Прерван",
      starting: "Агент запускается.",
      stopped: "Агент уже остановлен.",
      busy: "Дождитесь завершения операции.",
      disconnected: "Соединение с ядром прервано.",
      /** Once above the greyed items of the agent's menu (ADE-483). */
      menuBusy: {
        disconnected:
          "Соединение с ядром прервано. Эти действия станут доступны, когда оно вернётся.",
        busy: "Идёт другая операция. Эти действия станут доступны, когда она закончится.",
        handover:
          "Идёт передача агента. Эти действия станут доступны, когда она закончится или вы остановите агента.",
        starting:
          "Агент запускается. Эти действия станут доступны, когда он запустится.",
      },
      pending: "Агент ещё не подтвердил сессию.",
      unverified: "Сессия не подтверждена.",
      codexResumeUnavailable: "Продолжение сессии роли Codex пока недоступно.",
      missing: "Файл сессии недоступен.",
      notWritten:
        "Сессия ещё не записана: Claude Code сохраняет её после первого сообщения.",
      leaseHeld: `Сессия занята. ${appName} ещё не убедился, что прежний процесс агента завершён.`,
      removeConfirm:
        "Удалить роль и закрыть её вкладку? История сессий сохранится у агента.",
      removeConfirmFor: (program: string) =>
        `Удалить роль и закрыть её вкладку? История сессий сохранится в ${program}.`,
      lastPm: "Команда останется без ПМ.",
      confirmRunning: "Прервать работу агента?",
      restartedMeanwhile:
        "Пока вопрос был открыт, агента перезапустили. Ничего не отправлено.",
      confirmDetail: (action: string) =>
        `«${action}» остановит агента, и его текущий ответ прервётся.`,
      confirmYes: (action: string) => `Да, ${action.toLocaleLowerCase("ru")}`,
      secondRole: "Добавить агента",
      moveAction: "Перенести на другой аккаунт",
      /** `stop`: the board's reason, where it was no limit; so in the next ones. */
      moveBlocked: (role: string, stop = "лимит исчерпан") =>
        `${role}: ${stop}. ${noMoveTarget}`,
      moveNowhere: noMoveTarget,
      moveTriesAgain: (role: string, until: string, stop = "лимит исчерпан") =>
        `${role}: ${stop}, ${appName} попробует снова после ${moment(until)}`,
      /** A reason of the board as a sentence of its own; the limit without one. */
      sentence: (stop = "лимит исчерпан") => `${capitalized(stop)}.`,
      moveKeepsReserve: (account: string, until: string) =>
        `Аккаунт «${account}» бережёт запас, ${appName} попробует перенести на него агента после ${moment(until)}.`,
      /** The client of the account it would go to did not say who is signed in. */
      moveAsksAgain: (program: string, until: string) =>
        `${program} не ответил, кто вошёл в аккаунт. ${appName} спросит ещё раз ${at(until)}.`,
      moveUnanswered: (program: string) =>
        `Агент не перешёл на другой аккаунт: ${program} не ответил, кто в него вошёл. Запустите агента сами.`,
      /** Nobody learned its limits within an hour after its reserve. */
      moveLimitsUnknown: (account: string) =>
        `${appName} не продолжит сам: лимиты аккаунта «${account}» неизвестны. Запустите агента сами.`,
      moveHeld: (role: string, until: string) =>
        `${role} не может продолжить: аккаунт на паузе до ${moment(until)}.`,
      moveHoldEnded: (role: string) =>
        `${role}: пауза аккаунта закончилась, запустите агента снова`,
      moveOverloaded: (role: string, until: string) =>
        `${role} не может продолжить: модель сейчас перегружена у поставщика. ${appName} попробует снова ${at(until)}.`,
      moveStartAgain: (role: string) => `${role}: запустите агента снова`,
      moveTo: "Аккаунт",
      moveClaudeCopy: (account: string) =>
        `Claude скопирует этот разговор в аккаунт «${account}». Там будут видны вся история и файлы, которые прочитал Claude.`,
      chooseCopyAccount: (account: string) =>
        `Чтобы продолжить на аккаунте «${account}», выберите его сами в «Заменить агента».`,
      moveCopyApproval: (account: string) =>
        `Переход ждёт вас: разрешите передать разговор аккаунту ${account}`,
      copyQuestion: "Claude ждёт вашего ответа о продолжении разговора.",
      copyDeliveryUnconfirmed:
        "Проверьте, получил ли Claude сообщение в копии разговора.",
      continueOwnershipCopy: "Продолжить этот разговор",
      ownershipCopyLastMessage: (time: string) =>
        `Последнее сообщение ${moment(time)}`,
      moveUnsentLoss:
        "Если в терминале остался неотправленный текст, он пропадёт.",
      moveBillingWarning: `${appName} не подтвердил оплату по подписке. Перенос может повлечь расходы на API.`,
      /** ADE-665: the core refused to say; «Повторить» stands beside it. */
      moveBillingUnread:
        "Не удалось проверить, как оплачивается этот аккаунт. Перенос может повлечь расходы на API.",
      moveBillingChanged:
        "Перенос не начат: оплата по подписке больше не подтверждается. Чтобы всё равно перенести, нажмите «Перенести» ещё раз.",
      moveApply: "Перенести",
      moveClient: (program: string) =>
        `Перенос сессий в ${program} пока недоступен.`,
      moveNotAtLimit:
        "Сессию можно перенести, только когда она остановилась на лимите.",
      moveMenu: "Перенести сессию на другой аккаунт…",
      accountNote: "Разговор продолжится с того же места.",
      moveJustReached:
        "Лимит только что исчерпан. Перенести можно будет через несколько секунд.",
      moveUnproven: `Перенести сейчас нельзя: ${appName} не видит, что агент закончил ход. Откройте терминал: там видно, продолжит ли Claude Code сам после сброса лимита.`,
      moveNoTarget: "Нет другого аккаунта без доплаты за превышение лимита.",
      moveSignedOut:
        "Перенести сессию пока некуда: в другие аккаунты без доплаты нужно сначала войти.",
      /** For a session of Codex or Qwen Code. */
      moveFromPlainHome: `Эту сессию нельзя перенести: её аккаунт создан не в ${appName} и хранит сессии в своей папке.`,
      moveOnlyCreated: `Перенести сессию некуда: она переносится только между аккаунтами, созданными в ${appName}.`,
      movePlainHome: `Перенести сессию нельзя: один из двух аккаунтов хранит сессии в своей папке, как аккаунт, созданный не в ${appName}. Чтобы сменить аккаунт, замените агента: новая сессия получит контекст.`,
      moveCodexTrustPending: `Перенести сессию пока нельзя: в том аккаунте Codex ещё не подтвердил хуки ${appName}. Запустите в нём агента, подтвердите доверие хукам, когда Codex спросит, и повторите перенос. Если Codex не спросит, обновите его до версии 0.178 или новее либо включите хуки через /hooks.`,
      moveSkipped: {
        home: "Папка этого аккаунта недоступна.",
        signed_out: "В этом аккаунте не выполнен вход.",
        left_on_limit:
          "Эта роль уже ушла с этого аккаунта на лимите, и лимит ещё не сбросился.",
        reading_full: "У этого аккаунта нет запаса по лимиту.",
        reading_unknown:
          "Не удалось узнать, сколько лимита осталось у этого аккаунта.",
        metered: "Работа на этом аккаунте может стоить денег.",
      } as Partial<Record<string, string>>,
      autoMoveSkipped: {
        billing_route_unknown: "Не удалось подтвердить оплату по подписке.",
        codex_trust_pending: `В этом аккаунте Codex ещё не подтвердил хуки ${appName}. Запустите в нём агента и подтвердите хуки, когда Codex спросит.`,
        account_held: "Этот аккаунт на паузе.",
        slowed: "Лимит этого аккаунта на исходе, остаток сохранён.",
        model_overloaded:
          "Модель на этом аккаунте сейчас перегружена у поставщика.",
        unavailable: "Этот аккаунт недоступен для переноса.",
      } as Partial<Record<string, string>>,
      moveSkippedHeld: (until: string) =>
        `Этот аккаунт на паузе до ${moment(until)}.`,
      /** ADE-985: the person's move to an account the role left, after asking it. */
      moveLeftNoRoom: (until?: string) =>
        `Роль ушла с этого аккаунта из-за лимита. ${appName} только что проверил: лимит ещё не освободился.${until ? ` Сброс ${moment(until)}.` : ""}`,
      moveLeftNoAnswer: (until?: string) =>
        `Роль ушла с этого аккаунта из-за лимита. ${appName} только что спросил аккаунт, но полного ответа не получил.${until ? ` Сброс ${moment(until)}.` : ""}`,
      moveSkippedSlowed: (until: string) =>
        `Лимит этого аккаунта на исходе, остаток сохранён до ${moment(until)}.`,
      moveSkippedOverloaded: (until: string) =>
        `Модель на этом аккаунте сейчас перегружена у поставщика. ${appName} попробует снова ${at(until)}.`,
      moving: "Пока идёт перенос, ввод в терминал закрыт.",
      moveStep: {
        waiting_turn_end: "Перенос: ждём конец хода",
        stopping: "Перенос: останавливаем агента",
        preparing: "Перенос: копируем историю сессии",
        starting: "Перенос: запускаем на новом аккаунте",
        verifying: "Перенос: проверяем сессию",
        rolling_back: "Перенос не удался: возвращаем прежний аккаунт",
      } as Partial<Record<string, string>>,
      movePreparingShared: "Перенос: проверяем общую историю сессии",
      moveDone: (label: string) => `Сессия перенесена на «${label}».`,
      moveRolledBack: "Перенос не удался, сессия вернулась на прежний аккаунт.",
      moveBillingReturned:
        "Перенос отменён: перед запуском оплата по подписке перестала подтверждаться. Агент вернулся на прежний аккаунт.",
      moveOldLost:
        "Перенос не удался, и сессия не запустилась даже на прежнем аккаунте. Запустите её кнопкой «Продолжить».",
      moveInterrupted: "Перенос прерван.",
      moveFailed:
        "Перенос не удался, агент остановлен. Запустите его кнопкой «Продолжить».",
      idle: "Свободен",
      /** ADE-266: running, its session not linked before the first message. */
      firstMessage: "Ждёт первого сообщения",
      /** The turn is over, and work of the agent's own goes on (tasks.md 9.2). */
      background: {
        command: "Ждёт фоновую команду",
        commandFor: (minutes: number) =>
          `Ждёт фоновую команду, ${numbers.format(minutes)} мин`,
        unknown: "Идёт фоновая работа",
      },
      /** ADE-413: сначала последствие, потом причина, потом что сделать. */
      hookStatus: {
        chip: "Работа не видна",
        reported: (time: string | null) =>
          time ? `Сессия подтверждена ${at(time)}` : "Сессия подтверждена",
        offInSettings: `${appName} не видит, чем занят агент: в настройках Claude Code выключены хуки. Включите их и перезапустите агента.`,
        off: (client: string) =>
          `${appName} не видит, чем занят агент: ${client} работает без хуков ${appName}. Проверьте настройки ${client} и перезапустите агента.`,
        tooOld: (client: string) =>
          `${appName} не видит, чем занят агент: версия ${client} слишком старая или не определена. Обновите ${client} и перезапустите агента.`,
        /** The refusal of a resume: the update alone does not help that session. */
        tooOldToResume: (client: string) =>
          `Сессия не продолжена: версия ${client} слишком старая или не определена. Обновите ${client} и начните новую сессию.`,
        /** The same for a client whose session goes on after the update. */
        tooOldUntilUpdated: (client: string) =>
          `Сессия не продолжена: версия ${client} слишком старая или не определена. Обновите ${client} и повторите.`,
        offToResume: (client: string) =>
          `Сессия не продолжена: в настройках ${client} отключены хуки, а без них ${appName} не видит, что делает агент. Включите хуки и повторите.`,
        beforeStart: `При запуске Codex спросит о хуках ${appName}: подтвердите доверие, и ${appName} будет видеть, чем занят агент и когда он ждёт вас.`,
        asks: `Агент ждёт вашего ответа: Codex спрашивает, доверять ли хукам ${appName}. Ответьте во вкладке агента: через хуки ${appName} видит, чем занят агент.`,
        asksShort: `Ответить Codex о хуках ${appName}`,
        notApproved: `${appName} не видит, чем занят агент: Codex не подтвердил хуки ${appName}. Введите /hooks в терминале агента, включите хуки и подтвердите доверие. Если сообщение уже отправлено, начните после этого новую сессию. Если хуков ${appName} нет в списке, обновите Codex до версии 0.178 или новее и перезапустите агента.`,
        notRecognised: `${appName} не видит, чем занят агент: не удалось узнать, какой Codex запущен. Установите Codex с официального сайта или через npm и перезапустите агента.`,
        unmatched: `${appName} не видит, чем занят агент: тот сообщает о другой сессии, а не о запущенной из ${appName}. Перезапустите агента с новой сессией.`,
        silent: `${appName} не видит, чем занят агент: сообщений от него пока нет. Проверьте его вкладку.`,
        causes: "Возможные причины",
        causeList: (client: string) => [
          "Агент ждёт ответа в диалоге доверия к папке.",
          `Отчётам мешают правила организации или настройки ${client}, которые ${appName} не может прочитать.`,
          "Не запустилась команда, через которую агент сообщает о работе.",
        ],
      },
      blocked: {
        missing: "Нет хуков Codex",
        approval_needed: "Хуки не подтверждены",
        unreadable: "Хуки не проверены",
        launch_shape: "Codex не распознан",
        missed: "Сессия не найдена",
        unavailable: "Диалог недоступен",
      },
      state: {
        starting: "Запускается",
        running: "Работает",
        waiting_input: "Свободен",
        waiting_approval: "Ждёт подтверждения",
        at_limit: "Лимит исчерпан",
        ended: "Остановлен",
        unknown: "Состояние неизвестно",
      },
      keyRouteWaiting: "Ждёт",
      keySignInRefused: (program: string) =>
        `${program} не смог войти по ключу API.`,
      keySignInRepair: "Проверьте или замените ключ в настройках аккаунта.",
      /** At rest, until the person decides who may pay. */
      waitsForDecision: "Ждёт",
    },
    past: {
      session: "Сессия",
      resume: "Продолжить прошлую сессию",
      previous: "Прошлая сессия",
      fresh: "Новая сессия",
      recent: "Недавние сессии",
      submit: "Продолжить сессию",
      untitled: "Сессия без названия",
      live: "Уже запущена",
      defaultHome: (program: string | undefined) =>
        `Стандартный профиль ${program ?? "программы"}`,
      loading: "Ищем недавние сессии…",
      failed: "Не удалось загрузить недавние сессии. Можно начать новую.",
      outside:
        "Если эта сессия открыта в терминале вне adehq, сначала закройте её там.",
      projectAgent: "После продолжения эта сессия станет агентом проекта.",
      different: (source: string, plan: string) =>
        `Сессия открывалась на аккаунте «${source}». Сейчас adehq выбрал бы «${plan}».`,
      stay: (account: string) => `Остаться на «${account}»`,
      copy: (account: string) =>
        `Скопировать историю и продолжить на «${account}»`,
      only: (account: string) =>
        `Продолжить сессию можно только на аккаунте «${account}», где хранится её история.`,
    },
    single: {
      title: "Агент проекта",
      terminals: "Все терминалы",
      unavailable:
        "Это ядро adehq не запускает агентов. Обновите adehq на компьютере.",
      lead: "Один агент работает в папке проекта, без команды.",
      client: "Программа агента",
      account: "Аккаунт",
      model: "Модель",
      modelDefault: "Модель по умолчанию",
      local: {
        source: "Ваш сервер моделей",
        key: "Ключ сервера (необязательно)",
        check: "Проверить сервер",
        checking: "Проверяем сервер…",
        noList: "Сервер не передал список моделей. Введите название модели.",
        empty:
          "Запустите модель, которая умеет работать с файлами и командами, затем подключите её сервер.",
        server:
          "Сервер моделей не ответил. Проверьте, запущен ли он и верный ли адрес.",
        stopped:
          "Сервер моделей не ответил. Проверьте его, затем продолжите работу агента.",
        retrying: "Сервер моделей не ответил. Агент пробует снова.",
        load: (model: string) =>
          `Не удалось загрузить ${model}. Попробуйте модель поменьше или сильнее сжатую.`,
        turn: "Связь прервалась во время ответа. Перед повтором проверьте последний ответ.",
        keyError: "Проверьте ключ сервера или разблокируйте хранилище ключей.",
        missing: (model: string) =>
          `В списке сервера нет ${model}. Выберите модель из списка.`,
        tools: (model: string) =>
          `Модель ${model} не умеет работать с файлами и командами.`,
        unknownTools: (model: string) =>
          `Сервер не сообщил, умеет ли ${model} работать с файлами и командами.`,
        unknownContext:
          "Сервер не сообщил размер контекста. Агенту лучше от 32\u00a0000 токенов.",
        context: (tokens: number) =>
          `Сервер сообщает размер контекста: ${tokenCount(tokens)}.`,
        small: (model: string, tokens: number) =>
          `Контекст ${model}: ${tokenCount(tokens)}. Агент будет быстро забывать начало работы, лучше от 32\u00a0000.`,
        tooSmall: (model: string, tokens: number, min: number) =>
          `Контекст ${model}: ${tokenCount(tokens)}. Для запуска агенту нужно около ${tokenCount(Math.ceil(min / 100) * 100)}. Увеличьте контекст в настройках сервера.`,
        insecure:
          "Ключ сервера может увидеть тот, у кого есть доступ к трафику вашей сети. Используйте HTTPS, если сервер его поддерживает.",
        address: "Адрес сервера",
        example: "Например, http://192.168.1.20:11434/v1",
        answered: (count: number) =>
          `Сервер ответил. Моделей: ${numbers.format(count)}.`,
        terms:
          "Сервер сам определяет, где выполняются запросы и взимается ли за них плата.",
        platform: (platform: string) =>
          `adehq пока не запускает OpenCode на ${platform}.`,
        client: (version: string) =>
          `Нужен OpenCode ${version}. Установите его и попробуйте снова.`,
        selection: "Проверьте адрес сервера и выберите модель.",
        recheck: (check: string) =>
          `Сервер нужно проверить снова: нажмите «${check}» у его адреса.`,
        route: (model: string) =>
          `OpenCode не принял модель ${model}. Агент не запущен.`,
      },
      /** ADE-620: nobody picked the client, so the project's plan gives it. */
      clientByPlan: "Автоматически",
      clientFromPlan:
        "Программу выбирает adehq, по аккаунтам проекта. При лимите агент может перейти на аккаунт другой программы.",
      clientStays: (program: string) =>
        `Агент останется на ${program}. При лимите он перейдёт на другой аккаунт этой программы или дождётся сброса. Чтобы разрешить смену программы, выберите «Автоматически».`,
      clientWaits: (client: string) =>
        `Агент останется на ${client}. При лимите он дождётся сброса: переход на другую подписку в проекте выключен.`,
      launchOrder: "По порядку запуска",
      launchOrderAccount: (label: string) => `По порядку запуска: «${label}»`,
      notInstalled:
        "Claude Code не установлен на компьютере, где работает adehq.",
      noAccount:
        "Нет аккаунта Claude Code. Добавьте его в «Настройках», в разделе «Аккаунты агентов».",
      start: "Запустить Claude Code",
      startClient: (client: string) => `Запустить ${client}`,
      /** ADE-73: the agent before its start, one row; «Запустить» opens the form. */
      open: "Запустить агента",
      idle: "Не запущен",
      openTerminal: (title: string) => `Открыть терминал «${title}»`,
      adopt: "Сделать агентом",
      startNew: "Запустить нового агента",
      separateAgent: (client: string) =>
        `Запустить ${client} отдельно от агента проекта`,
      terminalsEmpty: "Терминалов пока нет.",
      waitingNone: "Ждёт вас: ничего",
      waitingUnknown: "Ждёт вас: нет данных",
      mode: "Режим: один агент",
      team: "Собрать команду",
      teamQuestion: "Перейти в командный режим?",
      teamEffect:
        "В проекте можно будет запускать несколько ролей. Запущенные агенты продолжат работу.",
      teamConfirm: "Перейти в командный режим",
      waiting: {
        permission: "Подтвердить действие агента",
        question: "Ответить агенту",
        limit: "Лимит агента исчерпан",
        start_unconfirmed: "Запуск агента не подтверждён",
        resumed_idle: "Сессия возобновлена, напишите агенту",
        limit_reset: "Лимит сброшен, напишите агенту",
        limit_room: "Лимит снова свободен, напишите агенту",
        limit_reset_payer: "Лимит сброшен, запустите агента",
        limit_room_payer: "Лимит снова свободен, запустите агента",
        limit_refused: "Лимит отказал снова, напишите агенту",
        try_failed: "попытка после сброса лимита не удалась, запустите агента",
        payer_changed: "Работа может идти не по подписке",
        key_sign_in: "Ключ API отклонён",
      },
      limits: "Лимиты агента",
      limitsLoading: "Определяем аккаунт…",
      limitsNoAccount: (client: string) => `Нет аккаунта для ${client}.`,
      limitsUnknownAccount: "Не удалось определить аккаунт агента.",
      limitsUnavailable: "Аккаунт для запуска недоступен.",
      limitsNoAnswer:
        "Не удалось узнать, какой аккаунт выберет adehq. Попробуйте ещё раз.",
      limitsSignedOut: "В этот аккаунт не выполнен вход.",
      limitsNoReading: "Данных о лимитах пока нет.",
      limitsSettings: "Настройки аккаунтов",
    },
    projectTitle: "Терминалы проекта",
    create: "Новый терминал",
    withClient: "Терминал с агентом",
    /** ADE-73, an empty «Терминалы»: what opens one. */
    empty: (agentTab: string) =>
      `Терминалов пока нет. Откройте «Новый терминал» или запустите агента на вкладке «${agentTab}».`,
    creating: "Открываем терминал…",
    launching: "Запускаем агента…",
    checkout: "Рабочая папка агента",
    mainCheckout: "Основная папка проекта",
    respawn: "Запустить снова",
    agentNotFound: (name: string) => `${name} не найден в PATH`,
    installAgent: "Как установить",
    close: "Завершить терминал",
    closeShort: "Завершить",
    standalone: "Вне роли проекта",
    closing: "Завершаем терминал…",
    select: "Активный терминал",
    option: (title: string, position: number) => `${title} · ${position + 1}`,
    demoTitle: "Демо-терминал",
    screen: "Ввод в терминал",
    skip: "К терминалу",
    keyboardExit: (keys: string) => `${keys} возвращает фокус из терминала.`,
    keyboardShell: (keys: string, sent: string) =>
      `${keys} передаёт ${sent} в терминал.`,
    output: {
      title: "Действия с выводом",
      /** ADE-266: the floating bar's short label. */
      short: "Вывод",
      close: "Закрыть",
      empty: "В недавнем выводе нет элементов для копирования.",
      copyCommand: "Копировать",
      copyCode: "Копировать код",
      copyPartial: "Копировать видимый текст",
      copyPath: "Копировать путь",
      copyLink: "Копировать ссылку",
      openBrowser: "Открыть в браузере",
      openPhone: "Открыть на телефоне",
      openFailed: "Не удалось открыть ссылку.",
      manualCopy: "Скопируйте выделенный текст через меню устройства.",
      copied: "Скопировано",
      partial: "Неполный блок",
      hostFile: "Файл на вашем компьютере",
      hostAddress: "Адрес на вашем компьютере",
      table: "Таблица",
      taskDone: "Сделано",
      taskOpen: "Не сделано",
      image: "Картинка",
    },
    links: {
      address: "Действия со ссылкой",
      file: "Действия с файлом",
      openLine: (line: number) => `Открыть в IDE, строка ${line}`,
      noLine: "Откроется начало файла: этот редактор не принимает номер строки",
      showFolder: "Показать папку файла",
      outside: "Файла нет в папках проекта",
      openFailed:
        "Не удалось открыть файл. Проверьте редактор в общих настройках.",
      hint: (key: string) => `${key}+щелчок: действия со ссылкой`,
      openHint: (key: string) =>
        `Щелчок: открыть в браузере. ${key}+щелчок: другие действия`,
      menuHint: "Щелчок: другие действия",
    },
    screenReader: "Экранный диктор в терминале",
    attach: "Подключить",
    detach: "Отключить",
    letters: {
      title: "Письма",
      to: "кому",
      loading: "Загружаем письма…",
      empty: "Писем пока нет.",
      unavailable: "В этой версии adehq письма недоступны.",
      failed: "Не удалось загрузить письма.",
      watchFailed: "Новые письма могут не появиться.",
      older: "Показать предыдущие",
      delivery: {
        queued: "Ждёт агента",
        delivered: "Доставлено",
        acked: "Доставлено",
        failed: "Не доставлено",
      },
      notice: {
        generic: "Служебное сообщение adehq.",
        review: (key?: string) =>
          key ? `Ревью ${key}.` : "Изменения в ревью.",
        reviewApproved: (key?: string) =>
          key ? `Ревью ${key}: одобрено.` : "Ревью одобрено.",
        reviewChanges: (key?: string) =>
          key ? `Ревью ${key}: нужны правки.` : "По итогам ревью нужны правки.",
        dispatch: (key?: string) =>
          key ? `Изменилось поручение по ${key}.` : "Поручение изменилось.",
        dispatchAdmitted: (key?: string) =>
          key
            ? `Поручение по ${key} принято к запуску.`
            : "Поручение принято к запуску.",
        dispatchRefused: (key?: string) =>
          key ? `Поручение по ${key} отклонено.` : "Поручение отклонено.",
        dispatchWithdrawn: (key?: string) =>
          key ? `Поручение по ${key} отозвано.` : "Поручение отозвано.",
        dispatchSuperseded: (key?: string) =>
          key ? `Поручение по ${key} заменено.` : "Поручение заменено.",
        events: {
          dispatched: "Задача поручена.",
          hand_in: "Работа сдана.",
          withdrawn: "Работа отозвана.",
          worker_stopped: "Агент остановился.",
          worker_started: "Агент запущен.",
          worker_warning: "Агенту нужно внимание.",
          unanswered: "Вопрос ждёт ответа.",
          unread: "Письма ждут агента.",
          answered: "На вопрос ответили.",
          ci_final: "Проверки закончились.",
          ci_stalled: "Проверки застряли.",
          reassigned: "У задачи сменился исполнитель.",
          closed: "Задача закрыта.",
          mail_failed: "Не удалось доставить письмо.",
          recovered: "Агент восстановился.",
          recovery_failed: "Агент не смог восстановиться.",
          strictness_changed: "Правила ревью изменились.",
        },
      },
    },
    stoppedRole: {
      stopped: "Агент остановлен",
      at: (iso: string) => `Агент остановлен в ${clock.format(new Date(iso))}`,
      failed: "Агент завершился с ошибкой",
      unrecordedExit:
        "adehq закрылся и не успел записать, чем закончилась работа. Если агент остановился из-за лимита, adehq сам его не вернёт: проверьте лимиты и запустите агента.",
      code: (code: number) => `Агент завершился с ошибкой (код выхода ${code})`,
      signal: (signal: string) =>
        `Агент завершился с ошибкой (сигнал ${signal})`,
      clientError: (name: string, line: string) => `${name} сообщил: ${line}`,
    },
    handedIn: {
      verdict: {
        approve: "Ревью сдано: одобрено",
        changes: "Ревью сдано: нужны правки",
      },
      result: {
        ready: "Работа сдана",
        blocked: "Работа не сдана: нужно решение",
        declined: "Задача возвращена: не для этой роли",
      },
      short: { approve: "Одобрено", changes: "Нужны правки" },
      card: { review: "ревью сдано", work: "работа сдана" },
      round: (round: number, time: string) =>
        `Круг ${numbers.format(round)} · ${time}`,
      quiet: "Если появится ещё работа, adehq запустит агента снова.",
      input: "Чтобы написать агенту, запустите его.",
    },
    endedUnreported: {
      ended: "Новая сессия закончилась раньше, чем агент прислал первый отчёт.",
      back: "Роль вернулась к прежней сессии.",
      worked: "Агент мог поработать над сообщением, с которым его запустили.",
      output:
        "Его вывод остался в терминале, посмотрите его, прежде чем отправлять сообщение снова.",
      check:
        "Проверьте, что уже сделано, прежде чем отправлять сообщение снова.",
    },
    transcript: {
      show: "Показать вывод",
      hide: "Скрыть вывод",
      title: "Запись терминала",
      loading: "Загружаем вывод терминала…",
      unavailable: "Вывод терминала недоступен.",
    },
    state: {
      detached: "Отключён",
      attaching: "Подключение…",
      attached: "Подключён",
      ended: "Сессия завершена",
      error: "Не удалось подключить терминал.",
    },
    emptyScreen: {
      detached: "Подключите терминал, чтобы увидеть вывод.",
      attaching: "Ждём подключения к терминалу.",
      attached: "Ждём вывода в терминале.",
      ended: "В этой сессии нет вывода в терминале.",
      error: "Подключите терминал снова, чтобы загрузить вывод.",
    },
    dialogue: {
      mode: {
        back: "Вернуться в терминал",
        continueTerminal: "Продолжить в терминале",
        continueDialogue: "Продолжить в диалоге",
        wait: "Перейдёт, когда агент закончит ход",
        queue: "Сначала уйдут сообщения из очереди, потом откроется терминал.",
        held: "Сообщения, удержанные лимитом, останутся в диалоге. В терминал они не отправятся.",
        cancel: "Отменить переход",
        verifying: "Проверяем, что открылась та же сессия",
      },
      composer: {
        enable: "Писать в диалоге",
        enableHint:
          "Вместо терминала будет переписка с полем ввода. Вернуться в терминал можно в любой момент.",
        enableRoleHint:
          "Сообщения команды будят агента, когда он запущен и свободен. Сжатие в простое в этом режиме не работает.",
        versionMismatch:
          "Эта версия Claude Code ещё не проверена для диалога. Пока пишите агенту в терминале.",
        preparing: "Готовим Claude Code для диалога…",
        downloading:
          "Скачиваем Claude Code для диалога. Можно не ждать и запустить в терминале.",
        fetchFailed:
          "adehq не удалось загрузить или проверить свою копию Claude Code.",
        runInTerminal: "Запустить в терминале",
        newInTerminal: "Начать новую сессию в терминале",
        // ADE-266 (PM 12:04 a, b): why the copy is not ready, and what next.
        fetchFailedBecause: (cause: string) =>
          `adehq не удалось загрузить или проверить свою копию Claude Code: ${cause}.`,
        fetchCause: {
          network: "нет сети или сервер не ответил",
          disk: "не хватает места на диске",
          storage: "не удалось записать на диск",
          check: "копия не прошла проверку",
          busy: "копия уже готовится",
          start: "копия не запустилась",
        },
        prepareAgain: "Повторить",
        otherClient:
          "Писать в диалоге можно только с Claude Code. Выберите аккаунт Claude Code или запустите роль в терминале.",
        startsInTerminal:
          "Копия Claude Code для диалога не готова: агент запустится в терминале.",
        label: "Сообщение агенту",
        send: "Отправить",
        retry: "Повторить отправку",
        queued: (count: number) => `В очереди: ${count}`,
        waiting: "Ждут отправки",
        held: (until: string, mayMove: boolean) =>
          `Лимит исчерпан. Сообщения уйдут после сброса ${at(until)}${mayMove ? " или раньше, если агент перейдёт на другой аккаунт" : ""}.`,
        withdraw: "Убрать из очереди",
        previous: "Из прошлых сессий",
        previousHint:
          "В новой сессии агент не видит прошлый разговор. Выберите, что ему отправить.",
        previousCount: (count: number) =>
          `Неотправленные сообщения из прошлых сессий: ${count}`,
        copyWaiting: "Скопировать",
        removeWaiting: "Убрать",
        confirmRemove: "Убрать сообщение из очереди? Вернуть его будет нельзя.",
        confirm: "Убрать сообщение",
        cancel: "Отмена",
        copyFailed: "Не удалось скопировать. Выделите текст вручную.",
        changed: "Сообщения уже нет в очереди: его убрали или отправили.",
        alreadySent: "Сообщение уже ушло агенту, вернуть его нельзя.",
        tooLong:
          "Текст длиннее 16 384 символов. Сократите его, чтобы отправить.",
        offline: "Ожидаем Claude Code",
        /** ADE-612: nothing is starting, and a message is refused until then. */
        stopped: "Агент остановлен. Запустите его, чтобы отправить сообщение.",
        message: "Сообщение",
        mail: "Уведомление о письме",
        permission: (tool: string) => `Разрешить ${tool}?`,
        asksQuestion: "Агент задаёт вопрос",
        requestMore: (fields: string) => `Ещё в запросе: ${fields}`,
        requestWhole: "Показать запрос целиком",
        requestLess: "Свернуть запрос",
        emptyText: "пустой текст",
        onlySpaces: "только пробелы и переносы строк",
        showWhole: "Показать целиком",
        requestSize: (size: string) => `Размер запроса: ${size}`,
        startOf: (size: string) => `Показано только начало, всего ${size}`,
        loadingWhole: (done: string, all: string) =>
          `Загружаем запрос: ${done} из ${all}`,
        wholeFailed:
          "Не удалось загрузить запрос целиком. Нажмите «Показать целиком», чтобы продолжить.",
        requestEnded: "Этот запрос уже закрыт.",
        openFirst: "Чтобы разрешить запрос, сначала откройте его целиком.",
        outsideSandbox: "Команда выполнится вне песочницы Claude Code.",
        onlyBlanks: "только пробельные символы",
        blankCount: {
          space: (sign: string, count: number) => `${sign} пробелов: ${count}`,
          tab: (sign: string, count: number) => `${sign} табуляций: ${count}`,
          line: (sign: string, count: number) =>
            `${sign} переносов строки: ${count}`,
          return: (sign: string, count: number) =>
            `${sign} возвратов каретки: ${count}`,
          other: (sign: string, count: number) =>
            `${sign} других невидимых знаков: ${count}`,
        },
        severalChoices: "Можно выбрать несколько вариантов.",
        ownAnswer: "Свой ответ",
        ownAnswerTo: (question: string) => `Свой ответ на вопрос «${question}»`,
        answerAll:
          "Ответьте на каждый вопрос: выберите вариант или напишите свой ответ.",
        answer: "Ответить",
        cannotAllow: {
          cut: "Запрос слишком большой и показан не полностью, поэтому разрешить его здесь нельзя.",
          large: "Запрос слишком большой, поэтому разрешить его здесь нельзя.",
          limit: `Запрос больше 1 МБ, поэтому разрешить его здесь нельзя. Отклоните его и попросите агента сделать это по частям.`,
          question:
            "На вопрос агента здесь ответить нельзя: отклоните запрос и напишите ответ сообщением в диалоге, агент получит его после текущего хода.",
        },
        allow: "Разрешить один раз",
        deny: "Отклонить",
        sendFailed: "Отправка прервана. Черновик сохранён.",
        actionFailed: "Состояние изменилось. Проверьте текущий запрос.",
        checking: "Проверяем отправку сообщения…",
        keepDraft: "Оставить черновик в этом диалоге",
        continueQueue: "Продолжить очередь без повтора",
        state: {
          queued: "В очереди",
          submitting: "Отправляется",
          running: "В работе",
          complete: "Готово",
          failed: "Ошибка",
          interrupted: "Прервано",
          unknown: "Доставка не подтверждена",
        },
      },
      title: "Диалог",
      views: "Что показать у роли",
      standaloneViews: "Вид терминала",
      terminalView: "Терминал",
      dialogueView: "Диалог",
      readOnly: "Только чтение. Писать агенту нужно в терминале.",
      readOnlyStopped: "Только чтение.",
      loading: "Читаем диалог…",
      noRecord: "Записи сессии пока нет.",
      empty: "В записи сессии пока нет сообщений.",
      failed: "Не удалось прочитать диалог.",
      retry: "Повторить",
      older: "Более ранние сообщения",
      loadingOlder: "Загружаем более ранние сообщения…",
      latest: "К последним сообщениям",
      newBelow: "Новые сообщения",
      gap: "Показана часть диалога: новые сообщения не добавляются, пока вы не вернётесь к последним.",
      user: "Вы",
      fromRole: (title: string) => `Сообщение от роли «${title}»`,
      fromSession: (name: string) => `Сообщение из сессии «${name}»`,
      agent: "Агент",
      call: "Вызов",
      callFailed: "Вызов завершился ошибкой",
      noResult: "Ответа пока нет",
      compacted: "Контекст сжат",
      /** One line for a row of the same notice (adapters.md 13.5). */
      notices: {
        command_ended: (count: number) =>
          count > 1
            ? `Фоновые команды закончились: ${count}`
            : "Фоновая команда закончилась",
        task_ended: (count: number) =>
          count > 1
            ? `Фоновые задачи закончились: ${count}`
            : "Фоновая задача закончилась",
        task_update: (count: number) =>
          count > 1
            ? `Сообщения от фоновых задач: ${count}`
            : "Пришло сообщение от фоновой задачи",
        command_answer: (count: number) =>
          count > 1 ? `Ответы на команды: ${count}` : "Ответ на команду",
        interrupted: (count: number) =>
          count > 1 ? `Прерванные ходы: ${count}` : "Ход прерван",
      },
      result: "Результат",
      error: "Ошибка",
      truncated: "Текст обрезан.",
      codexSetup: {
        missing: `В этом профиле Codex нет нужных хуков ${appName}.`,
        missingManaged: `${appName} не видит эту сессию: Codex работает здесь без хуков ${appName}. Обновите Codex до версии 0.178 или новее и перезапустите агента: такому Codex ${appName} передаёт хуки при запуске.`,
        approval_needed: `${appName} может не видеть, чем занят агент: Codex выполняет не все хуки ${appName}. Запустите агента, если он остановлен, и подтвердите доверие, когда Codex спросит в терминале. Если вопроса нет, введите /hooks, включите хуки ${appName}, подтвердите доверие и начните новую сессию.`,
        approval_recorded: `Codex сохранил подтверждение хуков ${appName}.`,
        unreadable: "Не удалось проверить файл хуков этого профиля Codex.",
        stopped: `Роль остановлена. Диалог появится после запуска, когда ${appName} подтвердит сессию.`,
        launchShape: `${appName} не узнал, какой Codex запущен. Установите Codex с официального сайта или через npm и запустите роль заново.`,
        launchShapeFound: `${appName} не узнал, какой Codex запущен. Найдена другая установка Codex, которую можно использовать для новых запусков.`,
        launcherSelected: `${appName} будет использовать выбранную установку Codex. Запустите роль заново.`,
        launchPath: `Для своих запусков ${appName} должен найти официальный Codex раньше скриптов-обёрток в PATH. Выбор установки действует только для запусков из ${appName}.`,
        details: "Подробнее",
        addHooks: `Добавить хуки ${appName} в профиль Codex`,
        useLauncher: `Использовать официальный Codex в ${appName}`,
        changed: "Настройки Codex изменились. Проверьте их ещё раз.",
        failed: "Не удалось обновить настройки Codex.",
        recheck: "Проверить ещё раз",
        // ADE-266 B6 (PM 12:36): two rows with «Подробнее» in the 18rem Dialogue.
        firstPrompt: "Напишите Codex в терминале, и диалог подключится.",
        firstPromptMissed: `Сообщение отправлено, но ${appName} так и не увидел сессию.`,
        firstPromptWhy: `Сессия Codex подключится после первого сообщения в терминале. Codex сообщает ${appName} о сессии через хуки, а они срабатывают только с первым сообщением, поэтому до него Диалог пуст.`,
      },
      reasons: {
        session_pending:
          "Ждём подтверждения сессии агента. Говорите с агентом в терминале.",
        session_unverified: `${appName} не может подтвердить, что это сессия, которую он запустил: сессия сменилась изнутри агента. Запись не читается, диалог идёт в терминале. Новая сессия вернёт диалог.`,
        unsupported_client:
          "Для этого агента диалог пока не читается: используйте терминал.",
        file_missing:
          "Файл с записью сессии не найден. Возможно, агент удалил его по сроку хранения.",
        file_unreadable: "Файл с записью сессии не удалось прочитать.",
      },
    },
    inputError: "Терминал не принял ввод или изменение размера.",
    /** ADE-722: a phone's keys under a question; all three for screen readers. */
    keys: { title: "Клавиши", up: "Стрелка вверх", down: "Стрелка вниз" },
    /** ADE-723: the strip that answers an agent's question on a phone. */
    answer: {
      /** By what the client calls the action. */
      asks: {
        shell: "Выполнить команду?",
        read: "Прочитать файл?",
        edit: "Изменить файл?",
        external_directory: "Дать агенту доступ к папке вне проекта?",
        webfetch: "Дать агенту загрузить страницу?",
      },
      others: (count: number) => `Отказ закроет и другие запросы: ${count}`,
      inTerminal: "Ответьте на этот вопрос в терминале.",
      silent: "OpenCode не ответил. Попробуйте ещё раз.",
      /** Остановка не закончилась вовремя, а вопрос кончается вместе с этим запуском (core-ipc.md 2.9). */
      stopping:
        "Агент останавливается и ваш ответ не получил. Ответьте, когда он снова запустится.",
      sent: "Ответ отправлен",
      late: "На этот вопрос уже ответили",
      /** The client can go on showing one of several closed requests. */
      refused: {
        one: "Отказ отправлен. Агент остановился, напишите ему, что делать дальше.",
        several:
          "Отказ отправлен, агент остановился. В терминале мог остаться закрытый вопрос: нажмите Enter ниже, потом пишите.",
      },
    },
    /** ADE-463: the size and the font of terminals, chosen on each device. */
    look: {
      size: (percent: number) => `Текст ${percentOf(percent)}`,
      percent: (percent: number, usual: boolean) =>
        `${percentOf(percent)}${usual ? " (обычный)" : ""}`,
      keys: (command: string, zero: string) =>
        `В терминале: ${command} и плюс, ${command} и минус, ${zero} возвращает обычный.`,
      usual: (font: string) => `${font} (обычный)`,
      other: "Другой…",
      nameHint: (font: string) =>
        `Название установленного моноширинного шрифта. Пусто: ${font}.`,
      apply: "Применить",
      unseen: (font: string) =>
        `${appName} не видит шрифт «${font}» на этом устройстве. Проверьте название.`,
      uneven: (font: string) =>
        `У шрифта «${font}» буквы разной ширины, строки в терминале разъедутся. Выберите моноширинный.`,
    },
    /** ADE-459: a program's OSC 52, where the page may not copy by itself. */
    programCopy: {
      offer: "Программа в терминале хочет скопировать текст.",
      copied: "Скопировано",
      failed: "Не удалось скопировать: браузер не разрешил.",
      tooLarge:
        "Программа хотела скопировать больше 1 МБ. Текст не скопирован.",
    },
  },

  projects: {
    outsideRoot: "Вне папки проектов",
    heading: "Проекты",
    newProject: "Новый проект",
    listLabel: "Список проектов",
    loading: "Загружаем проекты…",
    loadFailed: "Не удалось загрузить проекты.",
    retry: "Повторить",
    emptyTitle: "Проектов пока нет",
    emptyText: "Здесь появятся ваши проекты и их команды.",
    state: {
      ok: "",
      missing: "Папка не найдена",
      not_a_repository: "Не Git-репозиторий",
      identity_changed: "По этому пути другой репозиторий",
    } satisfies Record<ProjectState, string>,
    worktreeCount: (count: number) =>
      count === 0 ? "нет worktree" : `${numbers.format(count)} worktree`,
    runningTerminals: (count: number) =>
      counted(count, {
        one: "терминал работает",
        few: "терминала работают",
        many: "терминалов работают",
        other: "терминала работают",
      }),
  },

  noProject: {
    title: "Проект не выбран",
    text: "Выберите проект в списке, чтобы открыть его страницу.",
    noneTitle: "Здесь откроется проект",
    noneText: "Когда в списке появится проект, его страница откроется здесь.",
    notFoundTitle: "Проект не найден",
    notFoundText: "Его нет в списке проектов. Выберите другой.",
  },

  page: {
    back: "Все проекты",
    defaultBranch: (branch: string | null) =>
      branch ? `основная ветка ${branch}` : "основная ветка не определена",
    pm: {
      title: "ПМ",
      qualifier: "(агент)",
      empty: "ПМ не назначен",
      text: "Здесь будет агент, который ведёт проект: модель, аккаунт и диалог с ним.",
    },
    team: {
      title: "Команда",
      empty: "Команды пока нет",
      text: "Роли проекта, их модели, аккаунты и задачи.",
    },
    ci: {
      title: "CI",
      empty: "CI не подключён",
      text: (branch: string | null) =>
        branch
          ? `Здесь будет последний прогон проверок ветки ${branch}.`
          : "Здесь будет последний прогон проверок.",
    },
    limits: {
      title: "Лимиты проекта",
      empty: "Данных о лимитах нет",
      text: "Лимиты агентов, которые работают в этом проекте.",
    },
    load: {
      title: "Нагрузка",
      qualifier: "(ПК)",
      summary: "нет данных",
    },
    deploy: {
      title: "Деплой",
      qualifier: "(сервер)",
      summary: "сервер не задан",
      hide: "Скрыть",
      hideLabel: "Скрыть блок «Деплой»",
      hiddenNote: "Блок «Деплой» скрыт для этого проекта.",
      show: "Показать деплой",
    },
    worktrees: {
      title: "Worktree",
      none: "нет",
      loading: "Загружаем worktree…",
      noBranch: "без ветки",
      external: "вне папки проектов",
      state: {
        creating: "создаётся",
        ready: "",
        missing: "папка не найдена",
        removing: "удаляется",
        failed: "ошибка",
      } satisfies Record<WorktreeState, string>,
    },
    teamWork: {
      title: "Работа команды",
      empty: "Пока пусто",
      text: "Здесь будет видно, кто кому передал задачу и на каком она шаге, переписка агентов по задаче, их терминалы, ревью, тесты и слияние.",
    },
    terminals: {
      title: "Терминалы",
      empty: "Терминалов нет",
      text: "Терминалы агентов этого проекта будут открываться здесь.",
    },
  },

  /** The project page's tabs; the team's views live in «Задачи» and «Агенты». */
  projectRun: {
    start: "Запустить",
    stop: "Остановить",
    unbound: "Команду для этой кнопки ещё не выбрали",
    unboundSingle: "Напишите агенту в терминале, какую команду запускать",
    askAgent: "Попросить агента",
    bindRequest:
      "Настрой, пожалуйста, кнопку «Запустить» для этого проекта. Проверь команду и рабочую папку, затем привяжи команду через ade project run set.",
    bindRequested: "Запрос отправлен.",
    noBindAgent: "В проекте пока нет агента, которому можно отправить запрос.",
    settings: "Кнопка «Запустить»",
    label: "Название",
    command: "Команда",
    cwd: "Рабочая папка",
    shell: "Оболочка",
    noShell: "Недоступна",
    owner: "владелец",
    bound: (who: string, when: string) => `Привязал ${who}, ${when}`,
    confirm: (label: string) => `Запустить «${label}»?`,
    edit: "Изменить",
    cancel: "Отмена",
    main: "Основная копия",
    missingCheckout: "Worktree недоступен",
    clear: "Снять привязку",
    save: "Сохранить",
    running: "Выполняется",
    succeeded: "Успешно",
    duration: (seconds: number) => `${seconds.toLocaleString("ru-RU")} с`,
    stopped: "Остановлено",
    interrupted: "Прервано",
    failed: "Ошибка",
    delivered: (agent: string) => `Ошибка · передана ${agent}`,
    offline: "Ошибка · агент не запущен, получит её при старте",
    queued: "Ошибка · в очереди",
    undelivered: "Ошибка · не удалось доставить",
    startFailed: "Не удалось запустить",
    exitCode: (code: number) => `код выхода ${code}`,
    startAgent: "Запустить агента",
    dismissResult: "Скрыть результат запуска",
    openOutput: "Открыть вывод последнего запуска",
    /** A press on a palette row that is older than the button's state. */
    late: {
      ended: "Команда уже завершилась.",
      another:
        "Тот запуск уже завершился. Сейчас идёт новый, он не остановлен.",
      running: "Команда уже выполняется.",
      changed: "Команду этой кнопки изменили. Ничего не запущено.",
    },
  },
  /** «Обзор»: what waits for the owner over all projects. */
  waiting: {
    readMail: {
      action: "Дать прочитать",
      pending: "Просим агента прочитать письма…",
      sent: "Агент может прочитать письма.",
      waiting: "Ждём, пока агент прочитает письма.",
      read: "У агента нет непрочитанных писем.",
      draft:
        "В терминале есть неотправленный текст. Отправьте или сотрите его.",
      queued:
        "В терминале ещё есть ввод в очереди. Подождите, пока агент его примет.",
      changed: "Письма уже прочитаны или агент занят. Список обновлён.",
      rereadFailed:
        "Не удалось обновить список. Проверьте состояние во вкладке агента.",
      busy: "Агент занят. Подождите, пока он закончит.",
      room: "На этом аккаунте нет свободного лимита, или его не удалось узнать. Проверьте лимиты и попробуйте снова.",
      key: "За ход могут списать деньги. Проверьте, кто платит, в «Аккаунтах».",
      payer:
        "Не удалось проверить, кто платит. Проверьте вход и оплату в «Аккаунтах».",
      signIn: "Аккаунт не подтвердил вход. Проверьте его в «Аккаунтах».",
      approval: "Для запуска нужно подтверждение. Проверьте запрос в «Обзоре».",
      unavailable:
        "Отсюда дать прочитать письма нельзя. Откройте письма или вкладку агента.",
      authority:
        "Отсюда это сделать нельзя. Откройте adehq на компьютере или на подключённом телефоне.",
      account:
        "На этом аккаунте агент не запустится. Проверьте аккаунт и его лимиты.",
      outsidePlan:
        "Аккаунт этого агента убран из проекта. Перезапустите агента на другом аккаунте проекта. Письма его дождутся.",
      stopped:
        "Не удалось подтвердить остановку прежнего процесса. Проверьте вкладку агента перед повторной попыткой.",
      refused:
        "Не удалось попросить агента прочитать письма. Проверьте его состояние во вкладке агента.",
      work: (role: string) => role + " остановлен, а работа ждёт.",
      start: "Запустить",
    },
    letter: {
      internal:
        "Агента не удалось запустить из-за внутренней ошибки adehq. Попробуем ещё раз.",
      planMoves:
        "Назначение ждёт свободного аккаунта из плана. adehq сам запустит агента, когда появится место.",
      planWaits:
        "Назначение ждёт запуска агента или возвращения аккаунта в план.",
      unknown: (account) =>
        `Письмо ждёт: лимит аккаунта «${account}» мог кончиться. adehq проверяет сам и доставит, когда появится место.`,
      unaskable: (account) =>
        `Письмо ждёт: лимит аккаунта «${account}» мог кончиться, а проверить это adehq не может. Запустите агента сами.`,
      until: (account, reset) =>
        `Письмо ждёт: лимит аккаунта «${account}» кончился, сброс ${moment(reset)}.`,
      undated: (account) =>
        `Письмо ждёт: лимит аккаунта «${account}» кончился, время сброса неизвестно. adehq проверяет сам.`,
      nearUntil: (account, reset) =>
        `Письмо ждёт: лимит аккаунта «${account}» почти исчерпан, сброс ${at(reset)}.`,
      nearUndated: (account) =>
        `Письмо ждёт: лимит аккаунта «${account}» почти исчерпан, время сброса неизвестно. adehq проверяет сам.`,
      thresholdUntil: (account, reset) =>
        `Письмо ждёт: достигнут порог проекта для аккаунта «${account}», сброс ${at(reset)}.`,
      thresholdUndated: (account) =>
        `Письмо ждёт: достигнут порог проекта для аккаунта «${account}», время сброса неизвестно. adehq проверяет сам.`,
    },
    undatedLimit: {
      heldLetters: (count: number, manual: boolean) =>
        `${counted(count, { one: "письмо ждёт", few: "письма ждут", many: "писем ждут", other: "письма ждут" })}: лимит аккаунта кончился, когда сбросится, неизвестно. ${manual ? "Продолжите в этой вкладке сами." : "adehq проверяет сам."}`,
      lettersWaiting: "Письма ждут.",
      many: (count: number) => `Агенты ждут: ${count}`,
      advice: (program: string) =>
        `Лимит ${program} исчерпан, время сброса неизвестно. Письма ждут, adehq проверяет сам. Можно продолжить и раньше, во вкладке агента.`,
      adviceWithoutReader: (program: string) =>
        `Лимит ${program} исчерпан, время сброса неизвестно. Письма ждут. Продолжите сами, во вкладке агента.`,
      tab: (program: string) =>
        `Когда сбросится лимит ${program}, неизвестно. Письма ждут, adehq проверяет сам.`,
      tabWithoutReader: (program: string) =>
        `Когда сбросится лимит ${program}, неизвестно. Письма ждут. Продолжите в этой вкладке сами.`,
      sender: (program: string, reset?: string | null) =>
        reset
          ? `Письмо ждёт: агент на лимите ${program}, ${accountLimitReset(reset, Date.now())}.`
          : `Письмо ждёт: агент на лимите ${program}, время сброса неизвестно.`,
    },
    kinds: {
      refused: "Отклонённые запуски",
      proposals: "Предложения",
      questions: "Вопросы",
      unread: "Не читают сообщения",
      permissions: "Агенты ждут вас",
      approvals: "Разрешения: действия в adehq",
      codexStarts: "Codex ждёт вас",
      moves: "Остановленные переносы",
      copyApproval: "Переносы разговоров Claude",
      strictness: "Строгость",
      notDone: "Не сделано",
      merges: "Готово к слиянию",
      ci: "Проверки ждут вас",
    },
    /** Said where the kind's rows would stand. */
    failed: {
      proposals: (project: string) =>
        `Не удалось прочитать предложения проекта «${project}».`,
      questions: (project: string) =>
        `Не удалось прочитать вопросы проекта «${project}».`,
      unread: (project: string) =>
        `Не удалось проверить, кто не читает сообщения в проекте «${project}».`,
      permissions: () => "Не удалось прочитать, что просят разрешить агенты.",
      approvals: () => "Не удалось прочитать запросы на разрешение.",
      codexStarts: () => "Не удалось прочитать ожидающие запуски Codex.",
      moves: () => "Не удалось прочитать остановленные переносы.",
      copyApproval: (project: string) =>
        `Не удалось прочитать выбор аккаунтов проекта «${project}».`,
      strictness: (project: string) =>
        `Не удалось прочитать строгость проекта «${project}».`,
      notDone: (project: string) =>
        `Не удалось проверить, что не сделано в проекте «${project}».`,
      merges: (project: string) =>
        `Не удалось проверить, что готово к слиянию в проекте «${project}».`,
    },
    codexStarts: {
      title: (role: string) => `${role}: нужно разрешение в Codex`,
      waiting: (task: string) =>
        `Разрешите adehq видеть, чем занят Codex: откройте терминал, введите /hooks и подтвердите. После этого ${task} запустится автоматически, если хватит лимита.`,
      taskTitle: (title: string) => `«${title}»`,
      task: "задача",
      checking: "Проверяем, есть ли у adehq разрешение в Codex…",
      setup: "Введите /hooks и подтвердите. Так adehq видит, чем занят Codex.",
      setupTask: (task: string) => `Ждёт запуска: ${task}`,
      declined:
        "Вы не дали разрешение. Можно запустить и так, но adehq не увидит эту сессию: не сможет продолжить её после перезапуска и сам остановить.",
      silent:
        "Codex не ответил, есть ли у adehq разрешение. adehq спросит ещё раз, запуск пока ждёт.",
      proceedNote:
        "Можно запустить, не дожидаясь, но adehq может не увидеть эту сессию: тогда он не сможет продолжить её после перезапуска и сам остановить.",
      paymentChanged: "Условия оплаты аккаунта изменились.",
      policyUnread:
        "Запуск ждёт: правила выбора моделей не читаются. Исправьте их, и он продолжится сам.",
      reorder: "Этот запуск не состоялся. Запустите Codex ещё раз.",
      reorderPayment:
        "Этот запуск не состоялся. Проверьте условия и запустите Codex ещё раз.",
      decline: "Не буду подтверждать",
      proceed: "Запустить без подтверждения",
      cancelled: "Запуск отменён. Задание не передано агенту.",
    },
    /** Behind the first thing that a return left out. */
    andMore: (count: number) => `и ещё ${numbers.format(count)}`,
    seen: "Понятно",
    seenFailed: "Не удалось отметить. Попробуйте ещё раз.",
    /** On a question that went up to the owner. A role's name is not declined. */
    noAnswer: (role: string, minutes: number) =>
      minutes < 60
        ? `${role}: нет ответа уже ${numbers.format(minutes)}\u00a0мин`
        : `${role}: нет ответа уже ${numbers.format(Math.floor(minutes / 60))}\u00a0ч`,
    noAnswerOfBoth: (role: string, pm: string) => `${role} и ${pm}: нет ответа`,
    doesNotRead: (role: string, count: number) =>
      `${role} не читает сообщения о своих задачах: ${numbers.format(count)}`,
    /** On the row a pressed notification opened. */
    fromNotice: "Из уведомления",
    retry: "Повторить",
    loading: "Проверяем, что ждёт вас…",
    away: "Ждём подключения к ядру adehq.",
    asksPermission: (role: string) => `${role}: нужно ваше разрешение`,
    asksAnswer: (role: string) => `${role} ждёт вашего ответа`,
    atLimit: (role: string) => `${role}: лимит исчерпан`,
    startUnconfirmed: (role: string) => `${role}: запуск не подтверждён`,
    resumedIdle: (role: string) =>
      `${role}: сессия возобновлена, напишите агенту`,
    limitReset: (role: string) => `${role}: лимит сброшен, напишите агенту`,
    limitRoom: (role: string) =>
      `${role}: лимит снова свободен, напишите агенту`,
    limitResetPayer: (role: string) => `${role}: лимит сброшен`,
    limitRoomPayer: (role: string) => `${role}: лимит снова свободен`,
    limitRefused: (role: string) =>
      `${role}: лимит отказал снова, напишите агенту`,
    tryFailed: (role: string) =>
      `${role}: попытка не удалась, запустите агента`,
    payerChanged: (role: string) =>
      `${role}: работа может идти не по подписке, решите, продолжать ли`,
    keySignIn: (account?: string) =>
      account ? `Ключ API аккаунта «${account}» отклонён` : "Ключ API отклонён",
    openKeyAccount: "Открыть настройки аккаунта",
    idleUnread: (role: string, count: number, fromTeam: boolean) =>
      `${role} не прочитал ${counted(count, {
        one: "письмо",
        few: "письма",
        many: "писем",
        other: "письма",
      })}${fromTeam ? " от команды" : ""}`,
    /**
     * What the settings or the environment name in place of the plan. It
     * names the file or the variable, never a value from there.
     */
    payer: {
      unknown: (payer: Common_PaidElsewhere) => {
        const details = payerDetails(payer);
        return details ? `${details}.` : subscriptionUnconfirmed;
      },
      resumeCodex: "Проверьте вход в «Аккаунтах» или начните новый разговор.",
      retry: "Проверьте вход в «Аккаунтах» и повторите.",
      signInClaude: "Войдите в Claude Code с подпиской.",
      notStarted: (payer: Common_PaidElsewhere) => {
        const details = payerDetails(payer);
        const why = details
          ? `${details}, и`
          : subscriptionUnconfirmed + " adehq";
        const action =
          payer.kind === "unreadable"
            ? "Проверьте файл или запустите агента сами."
            : "Запустите его сами.";
        return `${why} сам агента не запускает. ${action}`;
      },
      letterKept: (role: string) => `${role}: есть письмо`,
      letterByKey:
        "Работу здесь оплачивает ключ, поэтому агент прочитает письмо, когда вы ему напишете или запустите его.",
    },
    /** Why adehq did not restart the agent by itself (docs/contracts/recovery.md). */
    restartObstacle: {
      off: "перезапуск после сброса лимита выключен в настройках роли",
      other_authority: "роль возвращает не adehq",
      unsupported: (program: string | undefined) =>
        program
          ? `${program} нельзя перезапустить с сообщением`
          : "программу агента нельзя перезапустить с сообщением",
      unverified: "сессия не подтверждена",
      metered: "работа на этом аккаунте может стоить денег",
      extra_charges_unchecked: "не удалось проверить, возможна ли доплата",
      account_held: "аккаунт на паузе",
      home: "папка аккаунта недоступна",
      already_restarted: "после этого сброса его уже перезапускали",
      limit_refused_again:
        "лимит отказал снова, хотя на аккаунте он показан свободным",
      typed: "после остановки в терминале печатали",
      unsent:
        "в терминале может быть неотправленный текст или сообщение в очереди",
      background: "работает фоновая команда агента",
      background_unknown: "неизвестно, остались ли фоновые команды",
      limit_again: "лимит аккаунта снова исчерпан",
      no_reading: "нет свежих данных о лимите",
      sign_in_unanswered: (program: string | undefined) =>
        program
          ? `${program} не ответил, кто вошёл в аккаунт`
          : "программа агента не ответила, кто вошёл в аккаунт",
      gate: "достигнут потолок аккаунта или предел проекта",
      paused: "проект на паузе",
      refused: "запуск сейчас не разрешён",
    },
    asksAboutHooks: (role: string) =>
      `${role}: Codex спрашивает о хуках ${appName}`,
    answerInTerminal: "Ответьте в терминале",
    openDialogue: "Открыть диалог",
    openLetters: "Открыть письма",
    requestUnread: "Не удалось прочитать запрос агента.",
    openTask: "Открыть задачу",
    /** Why a task's checks need the owner. */
    ciNeeds: {
      failed: "проверки не прошли, ни автор, ни ПМ не запущены",
      not_started: "проверка не началась, ни автор, ни ПМ не запущены",
      no_change: "проверка стоит без изменений, ни автор, ни ПМ не запущены",
      approval: "прогон ждёт вашего одобрения",
    },
    /** «Обзор» under what waits: each project's agents and limits in short. */
    now: {
      title: "Сейчас в проектах",
      stands: (count: number) =>
        counted(count, {
          one: "встал",
          few: "встали",
          many: "встали",
          other: "встали",
        }),
      works: (count: number) =>
        counted(count, {
          one: "работает",
          few: "работают",
          many: "работают",
          other: "работают",
        }),
      idle: (count: number) =>
        counted(count, {
          one: "свободен",
          few: "свободны",
          many: "свободны",
          other: "свободны",
        }),
      stopped: "остановлен",
      lost: "прерван",
      noTask: "нет задачи",
      tasksLoading: "читаю задачи…",
      tasksFailed: "задачи не прочитаны",
      openProject: "Открыть проект",
      openLimits: "Открыть лимиты проекта",
      left: (percent: string) => `осталось ${percent}`,
      reached: "лимит исчерпан",
      unknown: "лимит неизвестен",
      noAccounts: "нет аккаунтов",
      limitLoading: "читаю лимит…",
      /** The rest of the card was read, so the line names the limits. */
      limitsFailed: "Не удалось получить лимиты от ядра adehq.",
      others: (count: number) => `ещё ${numbers.format(count)}`,
      othersUnknown: (count: number) =>
        counted(count, {
          one: "неизвестен",
          few: "неизвестны",
          many: "неизвестны",
          other: "неизвестны",
        }),
      withoutAgents: (count: number) =>
        `Без агентов: ${counted(count, {
          one: "проект",
          few: "проекта",
          many: "проектов",
          other: "проекта",
        })}`,
      noProjects: "Проектов пока нет.",
      /** Around the link to the section «Проекты». */
      createIn: { before: "Новый проект создаётся в разделе «", after: "»." },
      away: "Нет связи с ядром adehq. Кто чем занят, сейчас неизвестно.",
      loading: "Загружаем проекты…",
    },
    /** The count in the left panel, as it is read out. */
    count: (count: number) => `Ждёт вас: ${count}`,
    countFailed: (count: number) =>
      `Ждёт вас: ${count}. Прочитать удалось не всё.`,
  },

  ownerPages: {
    sections: "Разделы агентов",
    roles: "Роли",
    proposals: "Предложения",
    decisions: "Решения",
    /** An area of proposals and decisions that no role area names. */
    product: "Продукт",
    status: "Статус",
    open: "Открытые предложения",
    answered: "Отвеченные предложения",
    loading: "Загрузка…",
    retry: "Повторить",
    more: "Показать ещё",
    loadFailed: "Не удалось загрузить раздел.",
    emptyProposals: "Здесь пока нет предложений.",
    emptyProposalsHelp:
      "Здесь команда спрашивает вас, когда выбрать должны вы: варианты и кнопки ответа. Пока вопросов нет.",
    emptyDecisions: "Здесь пока нет решений.",
    emptyCurrentDecisions:
      "Здесь хранятся ваши решения, вашими словами, чтобы агенты не спрашивали об одном и том же. Они появляются, когда PM записывает их из разговора с вами. Если какого-то нет, попросите PM его записать.",
    emptyWithdrawnDecisions: "Отозванных решений нет.",
    importEmptyHint: (button: string) =>
      `Если команда вела предложения и решения в файлах до adehq, их перенесёт кнопка «${button}».`,
    current: "Действующие",
    withdrawn: "Отозванные",
    decisionHistory: "История решения",
    backToDecisions: "К решениям",
    recordedBy: "Записал",
    legacyId: "Прежний ID",
    round: "Раунд",
    revision: "Версия",
    roundHistory: "История раундов и ответов",
    hideHistory: "Скрыть историю",
    previousRound: "Предыдущий раунд",
    nextRound: "Следующий раунд",
    ownerPhone: "Владелец · Телефон",
    ownerDesktop: "Владелец · Компьютер",
    changeVerdict: "Изменить ответ",
    chooseVerdict: "Выберите ответ",
    saveVerdict: "Записать ответ",
    optionalComment: "Ваш комментарий (необязательно)",
    requiredComment: "Ваш комментарий (обязательно)",
    saving: "Сохранение…",
    retrySave: "Повторить сохранение",
    retryVerdict: "Связь прервалась. Повторите отправку того же ответа.",
    saveFailed: "Не удалось записать ответ.",
    reworkWords: "Напишите, что нужно доработать.",
    stale:
      "Ответ или раунд изменился. Прочитайте обновлённый раунд и выберите ответ ещё раз.",
    openRound: "Открыть раунд",
    hideRound: "Скрыть раунд",
    mediaFailed: "Не удалось загрузить вложение.",
    openMedia: "Открыть вложение",
    retryMedia: "Загрузить ещё раз",
    before: "До изменений",
    attachment: "Вложение",
    mediaViews: { phone: "Телефон", desktop: "Компьютер", other: "Вложение" },
    importTitle: "Импорт записей команды",
    importSources: "Источники импорта",
    decisionFile: "Выбрать журнал решений",
    proposalFolder: "Выбрать папку предложений",
    journalFile: "Выбрать журнал ответов",
    noJournal: "Для этих предложений нет журнала ответов",
    preview: "Предпросмотр импорта",
    confirmImport: "Подтвердить импорт",
    close: "Закрыть",
    clear: "Очистить",
    sourceAbsent: "Источник не выбран",
    pickFailed: "Не удалось открыть окно выбора файла.",
    previewFailed: "Не удалось подготовить предпросмотр.",
    importIssues: "Исправьте ошибки перед импортом.",
    moreIssues: "В предпросмотре есть и другие ошибки.",
    importChanged:
      "Не удалось подтвердить импорт. Откройте новый предпросмотр.",
    importRetry: "Связь прервалась. Повторите подтверждение того же импорта.",
    decisionsImported:
      "Решения уже импортированы. Уберите этот источник, чтобы импортировать предложения.",
    proposalsImported:
      "Предложения уже импортированы. Уберите этот источник, чтобы импортировать решения.",
    importScope:
      "Прежние раунды предложений и ответы остаются в исходных файлах. Этапы и сроки прежних решений не переносятся.",
    importCounts: (
      decisions: number,
      proposals: number,
      excluded: number,
      media: number,
    ) =>
      `Решения: ${decisions} · Предложения: ${proposals} · Исключённые предложения: ${excluded} · Вложения: ${media}`,
    importBytes: (kib: number) => `Общий размер вложений: ${kib} КиБ`,
    importMedia: (count: number, kib: number) =>
      `Вложения: ${count} (${kib} КиБ)`,
    importComplete: (decisions: number, proposals: number, media: number) =>
      `Импорт завершён. Решения: ${decisions} · Предложения: ${proposals} · Вложения: ${media}`,
    sourceNames: {
      decisions: "Решения",
      proposals: "Предложения",
      verdicts: "Журнал ответов",
    },
    issues: {
      malformed_json: "Ошибка в JSON",
      duplicate_key: "Повторяющееся поле",
      duplicate_id: "Повторяющийся ID",
      unsupported_version: "Неподдерживаемая версия",
      required_field: "Отсутствует обязательное поле",
      invalid_type: "Неверный тип поля",
      invalid_date: "Неверная дата",
      invalid_value: "Недопустимое значение",
      limit_exceeded: "Превышен предел размера или количества",
      invalid_path: "Источник вне разрешённой папки",
      unreadable: "Не удалось прочитать источник",
      missing_source: "Исходный файл отсутствует",
      invalid_media: "Вложение недопустимо или отсутствует",
      missing_predecessor: "Не найдено предыдущее решение",
      forked_chain: "У решения несколько замен",
      cyclic_chain: "Цепочка замен зациклена",
    },
    standing: "Постоянные роли",
    workers: "Исполнители",
    otherRoles: "Другие роли",
    recovery: "Восстановление adehq",
    noWatchers: "В этом проекте нет активного наблюдения за восстановлением.",
    statusScope:
      "Здесь показана активность, записанная в adehq. Внешние стенды и таймеры в этот раздел не входят.",
    run: "Запуск",
    noRunBinding: "Команда запуска не задана",
    noRun: "Нет записанных запусков",
    ci: "CI",
    noCi: "Нет запусков CI",
    openTerminal: "Открыть терминал",
    sets: {
      pm: "PM",
      lead: "Лид",
      duty: "Дежурный",
      worker: "Исполнитель",
      reviewer: "Ревьюер",
      agent: "Агент",
    },
    states: {
      active: "Выполняется",
      succeeded: "Успешно",
      failed: "Ошибка",
      stopped: "Остановлен",
      interrupted: "Прерван",
      starting: "Запускается",
      running: "Работает",
      waiting_approval: "Ждёт подтверждения",
      at_limit: "Лимит исчерпан",
      ended: "Завершён",
      exited: "Завершён",
      lost: "Связь потеряна",
      closed: "Закрыт",
      never_started: "Ещё не запускался",
      queued: "В очереди",
      passed: "Успешно",
      skipped: "Пропущен",
      cancelled: "Отменён",
      neutral: "Нейтральный",
      unknown: "Неизвестно",
      ready: "Готов",
      none: "Недоступен",
      unavailable: "Недоступен",
      disabled: "Выключен",
      loading: "Загрузка",
      waiting: "Ожидание",
      verifying: "Проверка",
      watching: "Наблюдение",
    } as Readonly<Record<string, string>>,
  },
  projectTabs: {
    label: "Разделы проекта",
    scrollStart: "Прокрутить к предыдущим разделам проекта",
    scrollEnd: "Прокрутить к следующим разделам проекта",
    tabs: {
      overview: "Обзор",
      tasks: "Задачи",
      agents: "Агенты",
      terminals: "Терминалы",
      code: "Код",
      worktree: "Worktree",
      ci: "CI",
      meetings: "Встречи",
      settings: "Настройки",
    },
    placeholder: {
      terminals: "Терминалы проекта появятся здесь.",
      code: "Код проекта и его изменения появятся здесь.",
      worktree: "Worktree проекта и действия с ними появятся здесь.",
      ci: "Прогоны CI проекта появятся здесь.",
      meetings: "Здесь появятся импортированные записи.",
      settings: "Настройки проекта появятся здесь.",
    },
  },

  meetings: {
    title: "Встречи",
    import: "Импортировать запись",
    demo: "Примеры записей",
    recordings: "Записи встреч",
    loading: "Загружаем встречи…",
    empty: "Записей пока нет.",
    emptyHint:
      "Запись созвона: один файл или по файлу на участника. Расшифровка делается на этом компьютере.",
    retry: "Повторить",
    retryFiles: "Выберите файлы записи заново.",
    desktopImport: `Для импорта записей откройте ${appName} на компьютере.`,
    name: "Название встречи",
    date: "Дата встречи",
    time: "Время встречи",
    at: calendarMinute,
    source: "Как записан звук",
    mixed: "Общая запись",
    mixedSpeaker: "Общая дорожка",
    participants: "Отдельная дорожка каждого участника",
    tracks: (count: number) => {
      if (count === 1) return "1 участник со своей записью";
      const participants = counted(count, {
        one: "участник",
        few: "участника",
        many: "участников",
        other: "участника",
      });
      return `${participants}, у каждого своя запись`;
    },
    choose: "Выбрать файлы WAV",
    member: "Участник команды",
    selectMember: "Выберите участника",
    mixedHelp: "Общая запись отображается одной дорожкой.",
    tracksHelp:
      "Выберите участника команды для каждого файла. Все дорожки начинаются одновременно.",
    wav: "WAV PCM 16 бит, до 8 файлов, 60 минут на дорожку и 512 МиБ суммарно.",
    download: (size: string) =>
      `При первом импорте ${appName} скачает до ${size} МиБ для локальной расшифровки.`,
    consent:
      "Все, кого записали, согласились на запись и её использование при импорте.",
    keepAudio: `Оставить копию записи в ${appName} после расшифровки`,
    privacy: `Расшифровка доступна только вам на этом компьютере. По умолчанию ${appName} удаляет свою копию записи после расшифровки.`,
    start: "Начать расшифровку",
    cancel: "Отмена",
    cancelJob: "Отменить импорт",
    transcript: "Расшифровка",
    showOriginal: "Показать исходный текст",
    segmentActions: (time: string) => `Действия с фрагментом в ${time}`,
    renameSpeaker: "Переименовать говорящего",
    speakerName: "Имя говорящего",
    renameHint: "Имя изменится во всей расшифровке встречи.",
    editSegment: "Изменить текст фрагмента",
    segmentText: "Текст фрагмента",
    saveEdit: "Сохранить",
    more: "Показать ещё",
    noSpeech: "Речь не распознана.",
    noAudio: `В ${appName} нет копии записи.`,
    deletedTranscript: "Расшифровка удалена.",
    updateCore: `Обновите ядро ${appName} для работы с записями встреч.`,
    requestFailed: "Не удалось выполнить действие со встречей.",
    status: {
      importing: "Импорт",
      processing: "Локальная расшифровка",
      failed: "Ошибка",
      ready: "Готово",
    },
    failure: {
      invalid_audio:
        "Не удалось прочитать запись. Подходит WAV PCM 16 бит, моно или стерео, от 8 до 48 кГц. До 60 минут на файл и 512 МиБ на все файлы.",
      storage: "Не удалось сохранить или удалить файлы встречи.",
      download: "Не удалось скачать или проверить файлы для расшифровки.",
      engine: "Не удалось расшифровать запись.",
      timeout: "Расшифровка превысила лимит в 45 минут.",
      cancelled: `Импорт отменён. ${appName} удалил свою копию записи.`,
      interrupted: `Работа на компьютере прервалась. ${appName} удалил свою копию записи.`,
    },
    refusal: {
      title: "Введите название встречи до 120 символов.",
      date: "Введите дату встречи.",
      consent: "Подтвердите согласие всех участников записи.",
      track_count: "Выберите от одного до восьми файлов.",
      audio_path: "Выберите отдельный файл WAV для каждой дорожки.",
      roster: "Выберите отдельного участника команды для каждой дорожки.",
      transcript_unavailable:
        "Расшифровка больше не доступна для редактирования.",
      speaker_name: "Введите имя говорящего до 160 символов.",
      speaker_track: "Этой дорожки нет в расшифровке.",
      segment_text: "Введите текст фрагмента до 500 символов.",
      segment_index: "Этого фрагмента нет в расшифровке.",
      busy: "На этом компьютере уже идёт импорт.",
      missing: "Проект или встреча больше не доступны.",
      storage: "Не удалось открыть локальное хранилище встреч.",
      full: "В проекте 100 встреч. Удалите одну, чтобы импортировать новую.",
      unsupported: "Для локальной расшифровки нужен 64-разрядный Linux.",
    },
    deleteMenu: "Удалить",
    deleteItem: {
      audio: "Запись",
      transcript: "Расшифровку",
      meeting: "Встречу",
    },
    remove: {
      audio: "Удалить запись",
      transcript: "Удалить расшифровку",
      meeting: "Удалить встречу",
    },
    confirmRemove: {
      audio: `Удалить копию записи из ${appName}? Исходный файл останется на месте.`,
      transcript: "Удалить эту расшифровку?",
      meeting: `Удалить встречу, запись и расшифровку из ${appName}?`,
    },
    sample: {
      daily: "Готовность к выпуску",
      planning: "Планирование недели",
      pm: "Руководитель проекта",
      lead: "Разработчик",
      lines: [
        "Десктопная сборка готова к проверке. Что осталось в версии для телефона?",
        "Меню настроек готово. Сегодня проверяю список проектов на узком экране.",
        "Добавь сюда скриншоты перед передачей сборки.",
        "Прикреплю их, когда завершится проверка в браузерах.",
      ],
    },
  },

  team: {
    loading: "Загружаем работу команды…",
    loadFailed: "Не удалось загрузить работу команды.",
    retry: "Повторить",
    owner: "Вы",
    unknownAgent: "неизвестный агент",
    missing: "Этого больше нет в команде проекта.",
    /** A task opened from a search whose read was refused. */
    taskLoadFailed: "Не удалось загрузить задачу.",
    /** Local time of an event the concept adds, `HH:MM`. */
    now: () => clock.format(new Date()),
    /** A time the core recorded: «14:05» today, «12 дек., 14:05» before. */
    at: (iso: string) => wholeDay(moment(iso)),
    ago,
    /** tasks.md 9.2: why the holder of a task stopped. */
    stop: {
      turnEnded: "ход закончен, задача не сдана",
      silent: (minutes: number) =>
        `не подаёт признаков работы уже ${numbers.format(minutes)} мин`,
      exited: "агент завершился, задача не сдана",
      exitedGoesOn: `агент завершился, ${appName} запустит его снова`,
      needsAnswer: "ждёт вашего ответа",
      needsApproval: "ждёт вашего разрешения",
      limit: "лимит исчерпан",
      limitUntil: (time: string) => `лимит исчерпан до ${time}`,
      /** Nothing proves the reset. The time can be a date with a comma. */
      limitDue: (time: string) =>
        `ожидался сброс лимита (${time}), агент не продолжил`,
      limitReset: "лимит сброшен, но агент не продолжил",
      noAccount: "лимит исчерпан, другого аккаунта нет",
      noAccountUntil: (time: string) => `нет свободного аккаунта до ${time}`,
      noAccountGoesOn: (time: string | null) =>
        `нет свободного аккаунта, ${appName} попробует снова${time ? ` после ${time}` : ""}`,
      unanswered: (program: string) =>
        `не перешёл на другой аккаунт: ${program} не ответил, кто в него вошёл`,
      waitOver: "пауза закончилась, запустите агента снова",
      tryFailed: "попытка после сброса лимита не удалась, запустите агента",
      /** The bounds that a person set; what follows stands behind one. */
      ceiling: "достигнут потолок подписки",
      share: "проект исчерпал свой предел на аккаунте",
      overflow: "превышен порог резервного аккаунта",
      resetsAt: (bound: string, time: string) =>
        `${bound}, сброс ${atReady(time)}`,
      /** Behind words that name another time, as of a reset. */
      stoppedSince: (words: string, time: string) =>
        `${words}, стоит с ${time}`,
      /** Behind a bound. */
      goesOnAfter: (bound: string, time: string | null) =>
        `${bound}, продолжит сам после ${time ?? "сброса"}`,
      accountRemoved: "аккаунт убран из проекта",
      byPerson: "остановлен вами",
      byPersonAtLimit: "остановлен вами, лимит был исчерпан",
      resumedIdle: "сессия возобновлена, но агент не продолжил",
      startUnconfirmed: "запуск не подтверждён",
      signedOut: "нужно снова войти в аккаунт",
      turnFailed: "ответ прервался из-за ошибки",
      refused: "модель отказалась отвечать из-за содержания запроса",
      refusedReview:
        "ревью не закончено: модель отказалась отвечать из-за содержания",
      /** Under a refusal on the task; `role` gave out the work. */
      refusedNote: (role: string | null) =>
        `${appName} не повторяет такой запрос.${role ? ` Что делать дальше, решает ${role}.` : ""}`,
      /** A reason that this window does not know. */
      unknown: "агент остановился",
    },
    /** What looks wrong about a holder that runs; for silence, `stop.silent`. */
    warning: {
      longCommand: (minutes: number) =>
        `одна команда идёт уже ${numbers.format(minutes)} мин`,
      repeating: "повторяет одно и то же действие",
      refusals: "снова просит то, что ему не разрешено",
    },
    /** The project page's «ПМ» and «Команда» cards, filled from the team. */
    cards: {
      loading: "Загружаем…",
      failed: "Не удалось загрузить команду.",
      account: (name: string) => `аккаунт ${name}`,
      states: "Агенты по состояниям",
      stateCount: (state: string, count: number) =>
        `${state}: ${numbers.format(count)}`,
    },
    /** The overview's row for the team, which opens «Задачи». */
    summary: {
      open: "Открыть задачи",
      line: (agents: string, tasks: string, owner: number) =>
        [
          agents,
          tasks,
          ...(owner > 0
            ? [
                `${numbers.format(owner)} ${
                  pluralRules.select(owner) === "one" ? "ждёт" : "ждут"
                } вас`,
              ]
            : []),
        ].join(" · "),
    },
    back: {
      board: "Все задачи",
      roster: "Все агенты",
      task: (id: string) => `К задаче ${id}`,
      agent: (name: string) => `К агенту «${name}»`,
    },
    steps: {
      pm: "ПМ",
      lead: "Лид",
      worker: "Воркер",
      review: "Ревью",
      merge: "Слияние",
    } satisfies Record<TaskStep, string>,
    stepPosition: (index: number, total: number, step: string) =>
      `шаг ${numbers.format(index)} из ${numbers.format(total)}: ${step}`,
    taskStatus: {
      working: "в работе",
      waiting: "ждёт",
      owner: "ждёт вас",
      returned: "вернули на доработку",
      failed: "проверки не прошли",
      merged: "влита",
      closed: "закрыта",
    } satisfies Record<TaskStatus, string>,
    /** Shown on a task whose agent cannot move it now. */
    holderProblem: {
      stopped: "агент остановлен",
      stuck: "агент завис",
      no_account: "у агента нет аккаунта",
      limit: "у агента кончился лимит",
      paused: "роль на паузе",
    } satisfies Partial<Record<AgentState, string>>,
    tasks: {
      title: "Задачи",
      count: (count: number) =>
        counted(count, {
          one: "задача",
          few: "задачи",
          many: "задач",
          other: "задачи",
        }),
      pipeline: "Задачи по шагам",
      onStep: (step: string, count: number) =>
        `${step}: ${counted(count, {
          one: "задача",
          few: "задачи",
          many: "задач",
          other: "задачи",
        })}`,
      empty: "Задач пока нет",
      emptyText: "Задачи появятся здесь, когда ПМ их поставит.",
      active: "В работе",
      merged: "Влиты",
      closed: "Закрыты",
      holder: (name: string) => `сейчас: ${name}`,
      showAll: (count: number) => `Показать все (${numbers.format(count)})`,
      showFewer: "Свернуть",
      round: (round: number) => `круг ревью ${numbers.format(round)}`,
    },
    board: {
      agentWorking: "агент работает",
      columns: {
        backlog: "Бэклог",
        todo: "К выполнению",
        in_progress: "В работе",
        done: "Готово",
      },
      newTask: "Новая задача",
      edit: "Редактировать",
      save: "Сохранить",
      cancel: "Отмена",
      empty: "Здесь можно планировать и отслеживать задачи проекта.",
      noMatches: "Нет задач по этим фильтрам.",
      emptyColumn: "Нет задач",
      search: "Поиск по названию или номеру",
      searchPlaceholder: "Поиск задач",
      who: "Кто что делает",
      board: "Доска",
      archived: "Архив",
      noArchived: "В архиве пока нет задач.",
      assignees: "Исполнители",
      allAssignees: "Все исполнители",
      boardAssignees: "Исполнители на доске",
      noBoardAssignees: "Не назначены",
      unassigned: "Без исполнителя",
      labels: "Метки",
      allLabels: "Все метки",
      labelsHint: "По одной метке на строку",
      title: "Название",
      description: "Описание",
      status: "Статус",
      parent: "Родительская задача",
      noParent: "Нет",
      subtasks: "Подзадачи",
      none: "Нет",
      people: "Люди",
      agents: "Агенты",
      addPerson: "Добавить человека",
      personName: "Имя",
      comments: "Комментарии",
      noComments: "Комментариев пока нет.",
      comment: "Комментарий",
      post: "Отправить комментарий",
      activity: "История",
      older: "Показать ранние события",
      showMore: "Показать ещё",
      historyFailed: "Не удалось загрузить историю.",
      archive: "В архив",
      archivePrompt: "Убрать задачу в архив?",
      confirmArchive: "В архив",
      writeFailed: "Не удалось сохранить изменение. Попробуйте ещё раз.",
      refused: "Изменение отклонено.",
      offline: "Связь потеряна. Попробуйте после подключения.",
      denied: "У вас нет прав на это изменение.",
      moved: "Задача перемещена.",
      moveEarlier: "Выше",
      moveLater: "Ниже",
      pr: "Pull request",
      prLink: "Ссылка на pull request",
      ci: "Проверки",
      checks: {
        none: "Без проверок",
        missing: "Ожидаются проверки",
        running: "Проверки идут",
        passed: "Проверки пройдены",
        failed: "Проверки не прошли",
        unavailable: "Проверки недоступны",
      },
      events: {
        created: "Создание задачи",
        updated: "Изменение задачи",
        dispatched: "Назначение работы",
        returned: "Сдача работы",
        withdrawn: "Отзыв назначения",
        session_changed: "Смена сессии",
        reassigned: "Переназначение работы",
        worker_ended: "Агент остановился",
        /** For a kind that this window does not know. */
        worker_warned: "Предупреждение",
        raised: "Без ответа: сообщено ПМ",
        head_changed: "Обновление коммита",
        dispatch_queued: "Назначение в очереди",
        dispatch_settled: "Результат назначения",
        review_split_called_off: "Ревью по частям отменено",
        review_submitted: "Ревью",
        finding_resolved: "Исправление замечания",
        fix_verified: "Проверка исправления",
        same_maker_allowed: "Исключение для ревьюера",
        review_carried: "Перенос ревью",
        ci_updated: "Обновление проверок",
        merge_approved: "Одобрение слияния",
        merged: "Слияние",
        closed: "Закрытие",
        reopened: "Повторное открытие",
        regression: "Повторное открытие из-за ошибки",
      },
      raisedToOwner: "Без ответа: сообщено вам",
      system: appName,
      taskArchived: "Задача в архиве",
      notDoneSeen: "Вы посмотрели, что не сделано",
      taskMoved: "Перемещение задачи",
      reordered: "Изменение позиции",
      chooseAssignee: "Выбрать исполнителя",
      removeAssignee: (name: string) => `Убрать: ${name}`,
      moveTask: (key: string) => `Переместить ${key}`,
      commentsCount: (n: number) =>
        counted(n, {
          one: "комментарий",
          few: "комментария",
          many: "комментариев",
          other: "комментария",
        }),
      subtasksCount: (done: number, total: number) =>
        `Подзадачи ${numbers.format(done)}/${numbers.format(total)}`,
      person: (id: string) => `Участник ${id}`,
    },
    sprint: {
      picker: "Спринт",
      allTasks: "Все задачи",
      new: "Новый спринт",
      edit: "Изменить спринт",
      create: "Создать спринт",
      name: "Название спринта",
      startDate: "Дата начала",
      endDate: "Дата окончания",
      goal: "Цель",
      dateOrder: "Дата окончания должна быть не раньше даты начала.",
      states: {
        planned: "Запланирован",
        active: "Активный",
        completed: "Завершён",
      },
      startsIn: (days: number) =>
        `Начало через ${counted(days, { one: "день", few: "дня", many: "дней", other: "дня" })}`,
      daysLeft: (days: number) =>
        counted(days, {
          one: "день до конца",
          few: "дня до конца",
          many: "дней до конца",
          other: "дня до конца",
        }),
      endsToday: "Заканчивается сегодня",
      ended: "Срок прошёл",
      progress: (done: number, total: number) =>
        `Выполнено ${numbers.format(done)} из ${numbers.format(total)}`,
      start: "Начать спринт",
      activeAlready: (name: string) =>
        `Начать можно после завершения спринта «${name}»`,
      started: "Спринт начат.",
      complete: "Завершить спринт",
      destination: "Куда перенести незавершённые задачи",
      moving: "Задачи для переноса",
      noneMoving: "Переносить нечего.",
      staying: "Готовые и архивные задачи останутся здесь.",
      changed: "Список изменился. Проверьте его перед завершением.",
      destinationChanged: "Выберите запланированный спринт или бэклог.",
      finished: "Спринт завершён.",
      completedElsewhere:
        "Спринт завершили в другой сессии. Ниже показаны его итоги.",
      unassigned: "Без спринта",
      addNamed: (name: string) => `В спринт «${name}»`,
      remove: "Убрать из спринта",
      assigned: "Спринт задачи обновлён.",
      noUnassigned: "Нет задач без спринта.",
      noTasks: "В спринте пока нет задач.",
      loadFailed: "Не удалось загрузить спринты.",
      outcomeFailed: "Не удалось загрузить итоги спринта.",
      previewFailed: "Не удалось загрузить список для переноса.",
      outcome: "Итоги спринта",
      movedTo: (name: string) => `Перенесено в «${name}»`,
      missingSprint: "Другой спринт",
    },
    task: {
      strictness: {
        title: "Строгость задачи",
        none: "не выбрана",
        source: {
          task: "Выбрано для этой задачи",
          parent: "От родительской задачи",
          branch: "От ветки",
          project: "От проекта",
          mixed: "От родительской задачи и ветки",
        },
        inherit: {
          parent: "Как у родительской задачи",
          branch: "Как у ветки",
          project: "Как у проекта",
          mixed: "Как у родительской задачи и ветки",
        },
        inherited: (from: string, step: string) => `${from} (${step})`,
        destination: (branch: string, checks: string) =>
          `Для ветки ${branch} всё равно нужны проверки: ${checks}.`,
        ci: "CI",
        tests: {
          none: "Без тестов.",
          write: "Тесты к правке, запускать их не обязательно.",
          own_change: "Тесты к своей правке.",
          all: "Тесты к правке, перед слиянием проходит весь набор.",
          first: "Сначала тест, потом код.",
        },
        review: {
          none: "Код никто не проверяет.",
          session: (rounds: string) => `Код читает другой агент, ${rounds}.`,
          vendor: (rounds: string) =>
            `Код проверяет модель другого поставщика, ${rounds}.`,
          several: (rounds: string) =>
            `Код по отдельности проверяют модели двух поставщиков, ${rounds}.`,
        },
        rounds: (count: number) =>
          count === 1 ? "один круг проверки" : `до ${count} кругов проверки`,
        waitsCi: "Слияние ждёт CI.",
        noCi: "Слияние не ждёт CI.",
        noStep: "Действуют настройки слияния проекта.",
        apply: "Применить",
        cancel: "Отмена",
        said: (key: string, step: string) =>
          `Строгость задачи ${key}: ${step}.`,
      },
      branch: "Ветка",
      holder: "Сейчас у",
      folder: "Папка",
      noFolder: "Отдельной папки нет",
      folderDeleted: "Папка удалена",
      updated: "Изменена",
      path: "Путь задачи",
      history: "Кто кому передал",
      handoff: {
        assign: "передал",
        return: "вернул",
        replace: "замена агента",
        merge: "влил",
        recall: "отозвал",
        close: "закрыл",
        reopen: "открыл снова",
      } satisfies Record<HandoffKind, string>,
      cause: {
        restart: "перезапуск",
        resume: "продолжение сессии",
        move: "другой аккаунт",
        handover: "передача агенту в другой программе",
        limit: "кончился лимит",
        exited: "процесс завершился",
        replaced: "агента заменили",
        no_planner: "На задаче не осталось ни PM, ни лида.",
      } satisfies Record<ReplaceCause, string>,
      tookOver: (to: string, from: string) => `${to} продолжил за ${from}`,
      dispatchAuthorRunning: "Назначение ждёт остановки текущей сессии",
      dispatchApprovalPending: "Назначение ждёт подтверждения владельца",
      dispatchStoppedByPerson: "Назначение ждёт: человек остановил агента",
      dispatchRefused: "Назначение отклонено",
      historyNone: "Передач пока не было.",
      loading: "Загружаем задачу…",
      stackedOn: "Стоит на задаче",
      notDone: (item: string) => `Не сделано: ${item}`,
      /** An older client returned the task without a word on it. */
      notDoneUnsaid: "Агент не написал, всё ли сделано",
      pathLine: (holder: string, step: string) => `сейчас: ${holder} · ${step}`,
      request: "Запрос",
      requestNone: "Запрос не записан.",
      words: "Как сказали",
      said: (at: string | null, source: string | null) =>
        [at, source].filter(Boolean).join(", ") || "время не записано",
      brief: "Бриф",
      briefNone: "Брифа нет.",
      briefMore: "Показать бриф целиком",
      briefLess: "Свернуть бриф",
      messageKind: {
        question: "вопрос",
        answer: "ответ",
        notice: "событие",
      } satisfies Record<Exclude<MessageKind, "note">, string>,
      delivery: {
        queued: {
          waiting: "ждёт в очереди",
          nudge: "ждёт паузы агента",
          on_read: "прочтёт, когда проверит почту",
          stopped: "агент остановлен, прочтёт после запуска",
          owner: "для вас",
        } satisfies Record<Delivery["reach"], string>,
        kept: {
          key: "ждёт: работа агента может оплачиваться по ключу API",
          unknown: "ждёт: неизвестно, кто оплачивает работу агента",
          asking: "ждёт: adehq выясняет, кто оплачивает работу агента",
        },
        delivered: "доставлено",
        acked: "прочитано",
        failed: "не дошло",
      },
      askedYou: "вопрос вам",
      messagesLine: (count: number, from: string) =>
        `${counted(count, {
          one: "сообщение",
          few: "сообщения",
          many: "сообщений",
          other: "сообщения",
        })} · последнее: ${from}`,
      answer: {
        label: (asker: string) => `Ваш ответ роли «${asker}»`,
        send: "Ответить",
        sent: (asker: string) => `Ответ для ${asker} отправлен.`,
        // While the text is still being written, and once it was sent
        // (tasks.md 3.6).
        closed: "Вопрос уже закрыт. Ваш текст ещё не отправлен.",
        keep: "Сохранить как заметку",
        noted: "Вопрос уже закрыт. Ваш текст сохранён в задаче как заметка.",
        notedWithoutTask: "Вопрос уже закрыт. Ваш текст отправлен как заметка.",
        // Beside the button while the client does not say who is signed in, and
        // once the answer is stored and waits (tasks.md 3.3).
        silent:
          "Неизвестно, кто вошёл в аккаунт агента. Ход после ответа может быть платным.",
        waits: {
          saved: "Ответ сохранён.",
          given: "Ответ передан агенту.",
          /** For an agent that was only brought back with its window. */
          rests:
            "Ответ сохранён. Агент прочитает его, когда вы ему напишете. Этот ход может быть платным.",
          /** `goOn`: the name of that button. */
          payer: (goOn: string) =>
            `Ответ сохранён. Агент получит его, когда вы нажмёте «${goOn}» на его вкладке.`,
          /** `state`: what `delivery.kept` says of the letter. */
          and: (state: string) => `Ответ сохранён и ${state}.`,
        },
      },
      write: {
        // A role's name cannot be declined after a verb, so it is addressed.
        label: (holder: string) => `Кому: ${holder}`,
        send: "Отправить",
        sent: (holder: string) => `Сообщение для ${holder} сохранено.`,
        offline:
          "Связи с ядром нет или задача ещё перечитывается: сообщение не отправлено. Текст остался в поле; отправьте его снова, когда задача обновится.",
        waiting:
          "Задачи перечитываются после переподключения. Отправить можно, когда они обновятся; текст останется в поле.",
      },
      rounds: "Круги ревью",
      roundOf: (round: number) => `Круг ${numbers.format(round)}`,
      roundWithParts: (round: number, max: number, parts: number) =>
        `круг ${numbers.format(round)} из ${numbers.format(max)}, частей ${numbers.format(parts)}`,
      reviewPart: (round: number, part: number, total: number, scope: string) =>
        `Круг ${numbers.format(round)}, часть ${numbers.format(part)} из ${numbers.format(total)} · ${scope}`,
      reviewHold: {
        whole: (name: string) =>
          `Задачу ещё проверяет ${name}. Дождитесь ответа или отзовите ревьюера.`,
        part: (name: string) =>
          `Эту часть проверяет ${name}. Дождитесь ответа или отзовите ревьюера.`,
        count: (count: number) =>
          `Осталось проверить: ${numbers.format(count)}.`,
        unassigned:
          "Оставшиеся части пока никто не проверяет. Дождитесь, пока их отдадут ревьюеру, или отмените ревью по частям.",
        recall: "Отозвать ревьюера",
        callOff: "Отменить ревью по частям",
        keepReview: "Не отменять",
        calledOff: "Ревью по частям отменено",
        consequence:
          "Ответы останутся в истории. Если этот же коммит раньше одобрили целиком, прежнее одобрение снова будет действовать. Если нет, задаче понадобится новое ревью.",
        needsReview:
          "Ответы останутся в истории. Задаче понадобится новое ревью.",
      },
      reviewAttempt: "Попытка ревью",
      reviewNoAnswer: "без ответа",
      roundLimit: (used: number, max: number) =>
        `Кругов проверки: ${numbers.format(used)}, предел ${numbers.format(max)}. Чтобы начать ещё один, нужно ваше разрешение.`,
      allowRound: "Разрешить ещё один круг",
      roundAllowed: "Ещё один круг разрешён.",
      partPlan: (
        {
          round,
          declared,
          submitted,
        }: { round: number; declared: number; submitted: number },
        max: number,
      ) =>
        [
          `круг ${numbers.format(round)} из ${numbers.format(max)}, частей ${numbers.format(declared)}`,
          ...(submitted < declared
            ? [`осталось проверить: ${numbers.format(declared - submitted)}`]
            : []),
        ].join(" · "),
      roundsUsed: (used: number, max: number) =>
        `кругов в этом открытии: ${numbers.format(used)} из ${numbers.format(max)}`,
      reviewLine: (
        rounds: number,
        verdict: string,
        open: number,
        plan?: string,
      ) =>
        [
          plan ?? `кругов: ${numbers.format(rounds)}`,
          verdict,
          ...(open > 0 ? [`открыто блокирующих: ${numbers.format(open)}`] : []),
        ]
          .filter(Boolean)
          .join(" · "),
      verdictOf: {
        approve: "одобрено",
        changes: "нужны правки",
      },
      maker: {
        anthropic: "Anthropic",
        openai: "OpenAI",
        google: "Google",
        alibaba: "Alibaba",
        deepseek: "DeepSeek",
        zhipu: "Zhipu",
        unknown: "неизвестный поставщик",
      } satisfies Record<Maker, string>,
      makers: (names: string) => `модель: ${names}`,
      stale: (commit: string) => `для старого коммита ${commit}`,
      staleReport: "для прежнего отчёта",
      carried: (commit: string) =>
        `ревью перенесено с ${commit}, изменение то же`,
      fixCheck: "правку проверил лид",
      fixCause: {
        findings: "по замечаниям",
        ci: "после упавших проверок",
        conflict: "после конфликта при переносе",
      },
      outside: (files: string) => `файлы вне проверенного изменения: ${files}`,
      whyBounded: (why: string) => `почему правка всё ещё одна: ${why}`,
      sameMaker: (why: string) => `тот же поставщик модели: ${why}`,
      reported: (ids: string) => `замечания: ${ids}`,
      filesNamed: "все файлы изменения названы в отчёте",
      filesUnnamed: (files: string) => `не названы в отчёте: ${files}`,
      report: "Отчёт",
      reportOf: (what: string) => `Отчёт: ${what}`,
      reportFailed: "Отчёт не загрузился.",
      reportGone: "Отчёт больше не хранится.",
      severities: "Серьёзность по кругам",
      findingAction: {
        fixed: (ref: string) => `исправлено: ${ref}`,
        backlog: (ref: string) => `отложено в ${ref}`,
        dropped: (ref: string) => `снято: ${ref}`,
      } satisfies Record<FindingAction, (ref: string) => string>,
      findingOpen: "не закрыто",
      attempts: "Попытки",
      attempt: (run: string, attempt: number) =>
        `прогон ${run}, попытка ${numbers.format(attempt)}`,
      superseded: "заменена перезапуском",
      pullRequest:
        "этот прогон был для pull request, а для слияния нужен прогон ветки",
      pullRequestOnly: "нужен прогон ветки: прогон для pull request не в счёт",
      doesNotCount: (why: string) => `не считается: ${why}`,
      refused: {
        conclusion: "не прошла",
        app: "это не задание GitHub Actions",
        run_head: "прогон другого коммита",
        repository: "прогон из форка",
        workflow: "другой файл workflow",
        event: "событие не подходит",
        ref: "ветка не подходит",
        runner: "не тот раннер",
        malformed: "ответ GitHub неполный",
      } satisfies Record<CheckRefusal, string>,
      ciState: {
        none: "Правила проекта не требуют проверок.",
        missing: "Не у всех нужных проверок есть результат на этом коммите.",
        running: "Проверки идут.",
        passed: "Проверки прошли.",
        failed: "Проверки не прошли.",
        unavailable: "GitHub сейчас не отвечает.",
      } satisfies Record<NonNullable<Task["ci"]>, string>,
      ciShort: {
        none: "не нужны",
        missing: "нет результата",
        running: "идут",
        passed: "прошли",
        failed: "не прошли",
        unavailable: "GitHub не отвечает",
      } satisfies Record<NonNullable<Task["ci"]>, string>,
      /** Beside the CI state while a check stands still (tasks.md 5.3). */
      standing: {
        short: {
          not_started: "не началась",
          no_change: "без изменений",
          approval: "ждёт одобрения",
        } satisfies Record<NonNullable<Task["ciStanding"]>["state"], string>,
        not_started: (check: string, at: string) =>
          `Проверка ${check} не началась. Последнее изменение: ${at}.`,
        no_change: (check: string, at: string) =>
          `Проверка ${check} началась, но стоит без изменений. Последнее изменение: ${at}.`,
        approval: (check: string, at: string, yours: boolean) =>
          yours
            ? `GitHub ждёт вашего одобрения, чтобы запустить ${check}. Последнее изменение: ${at}.`
            : `GitHub ждёт одобрения человека, чтобы запустить ${check}. Последнее изменение: ${at}.`,
        open: "Открыть на GitHub",
      },
      /** Neither passed nor left out by the rules (tasks.md 5.3). */
      noChecks: "В этом репозитории нет проверок",
      mergeItems: "Условия слияния",
      mergeWhole: "Условия для всего слияния",
      memberItems: (key: string) => `Условия задачи ${key}`,
      stack: (keys: string) => `Стопка: ${keys}`,
      mergeItem: {
        base_contained: "ветка содержит свежую целевую ветку",
        ci_passed: "проверки прошли",
        head_is_tip: "коммит последний в ветке",
        worktree_clean: "в рабочей папке всё сохранено",
        review_approved: "ревью одобрило",
        review_independent: "другой поставщик модели",
        findings_settled: "все замечания закрыты",
        files_named: "файлы названы в отчёте",
        no_attribution: "без подписи ИИ в коммитах",
      } satisfies Record<MergeItemName, string>,
      itemState: {
        pass: "да",
        fail: "нет",
        pending: "ждём",
        not_required: "не нужно",
      },
      mergeReason: {
        behind: "целевая ветка ушла вперёд",
        stack_order: "задачи стопки не по порядку",
        nothing_to_merge: "вливать нечего",
        target_unknown: "целевая ветка не найдена",
        missing: "у проверки нет результата на этом коммите",
        running: "проверки ещё идут",
        unavailable: "GitHub не ответил",
        conclusion: "проверка не прошла",
        app: "это не задание GitHub Actions",
        run_head: "прогон другого коммита",
        repository: "прогон из форка",
        workflow: "другой файл workflow",
        event: "событие не подходит",
        ref: "ветка не подходит",
        runner: "не тот раннер",
        malformed: "ответ GitHub неполный",
        moved: "в ветке есть коммит новее",
        no_branch: "ветки нет",
        dirty: "в рабочей папке есть несохранённое",
        none: "ревью не было",
        review_in_progress: "ревью ещё идёт",
        parts_pending: "не все части ревью готовы",
        stale: "ревью для старого коммита",
        changes: "ревью просит правок",
        other_content: "влито не то, что одобрили",
        same_role: "ревьюер сам делал задачу, нужен другой",
        same_vendor: "ревьюер от того же поставщика, нужен от другого",
        unknown_vendor:
          "поставщик ревьюера неизвестен, нужен известный и другой",
        open: "есть незакрытые замечания",
        unnamed: "не все файлы названы в отчёте",
        found: "в коммите подпись ИИ",
      },
      failing: (count: number) => `не выполнено: ${numbers.format(count)}`,
      approvedBy: (by: string, at: string) => `слияние одобрил ${by}, ${at}`,
      notApproved: "Слияние ещё не одобрено.",
      noApproval: "Слияние никто не одобрял.",
      unapproved: "влито без проверки",
      method: (method: string) => `способ: ${method}`,
      methods: {
        ff: "перемотка ветки",
        merge: "коммит слияния",
        squash: "один коммит",
        none: "без коммита",
        other: "вручную, не как одобрили",
      } satisfies Record<MergeMethod, string>,
      mergeCommits: (commits: string) => `коммиты: ${commits}`,
      closeTitle: "Как закрыта",
      outcome: {
        merged: "влита",
        abandoned: "отменена",
        superseded: "заменена",
        unknown: "исход неизвестен",
      } satisfies Record<TaskOutcome, string>,
      supersededBy: (key: string) => `заменена задачей ${key}`,
      closedBy: (by: string, at: string) => `закрыл ${by}, ${at}`,
      notRecorded: "не записано",
      typed: "введено вручную",
      closeField: {
        gate: "Проверки при слиянии",
        first_gate: "Первые проверки",
        reviews: "Независимых ревью",
        verdict: "Последний вердикт",
        accepted: "Пропустил",
        serious: "Блокирующих замечаний",
        findings: "Что стало с замечаниями",
        rollback: "Откатов",
        commits: "Коммиты",
        size: "Размер",
      } satisfies Record<CloseField, string>,
      closeValue: {
        gate: { pass: "прошли", fail: "не прошли", none: "не требовались" },
        accepted: { review: "ревью", lead: "лид" },
        findings: (f: {
          fixed: number | null;
          backlog: number | null;
          dropped: number | null;
          open: number | null;
        }) =>
          [
            `исправлено ${f.fixed === null ? "не записано" : numbers.format(f.fixed)}`,
            `отложено ${f.backlog === null ? "не записано" : numbers.format(f.backlog)}`,
            `снято ${f.dropped === null ? "не записано" : numbers.format(f.dropped)}`,
            `открыто ${f.open === null ? "не записано" : numbers.format(f.open)}`,
          ].join(", "),
        noCommits: "нет: задача сдала отчёт",
        size: (files: number, added: number, deleted: number) =>
          `${counted(files, {
            one: "файл",
            few: "файла",
            many: "файлов",
            other: "файла",
          })}, +${numbers.format(added)} −${numbers.format(deleted)}`,
      },
      actions: {
        label: "Что сделать с задачей",
        recall: "Отозвать",
        close: "Закрыть задачу",
        reopen: "Открыть снова",
        cancel: "Отмена",
        title: {
          recall: (key: string) => `Отозвать ${key}`,
          close: (key: string) => `Закрыть ${key}`,
          reopen: (key: string) => `Открыть ${key} снова`,
        },
        hint: {
          recall:
            "Агент перестанет держать задачу, она вернётся тому, кто её передал. Агент получит уведомление.",
          close:
            "Незаконченная работа под задачей будет отозвана. Задачу можно открыть снова.",
          reopen:
            "Задача вернётся последнему лиду или ПМ. Прежние ревью и проверки останутся в истории.",
        },
        confirm: {
          recall: "Отозвать",
          close: "Закрыть",
          reopen: "Открыть снова",
        },
        outcome: "Чем закончилась",
        replacedBy: "Ключ задачи, которая её заменила",
        reason: "Причина",
        note: "Заметка, по желанию",
        regression: "Влитая работа что-то сломала",
        recalled: (key: string) => `Задача ${key} отозвана.`,
        closed: (key: string) => `Задача ${key} закрыта.`,
        reopened: (key: string) => `Задача ${key} снова открыта.`,
      },
      mergedInto: "в основную ветку",
      /** A replacement: the same role goes on in a new session. */
      newSession: (name: string) => `${name}: новая сессия`,
      replaced: (from: string, to: string) => `${from} → ${to}`,
      messages: "Переписка агентов",
      messagesEmpty: "Агенты пока не писали друг другу по этой задаче.",
      review: "Ревью",
      reviewNone: "Ревью ещё не было.",
      reviewRound: (name: string, round: number) =>
        `${name}, круг ${numbers.format(round)}`,
      verdict: {
        in_progress: "идёт",
        approved: "одобрено",
        changes: "не принято",
      } satisfies Record<ReviewVerdict, string>,
      findings: "Замечания",
      noFindings: "Замечаний нет.",
      severity: {
        blocking: "блокирует",
        minor: "мелкое",
      } satisfies Record<FindingSeverity, string>,
      checks: "Проверки",
      requiredChecks: "Нужные проверки",
      checksHistory: "Все прогоны этого коммита",
      checksNone: "Проверки ещё не запускались.",
      checksRun: (run: string, head: string) => `прогон ${run}, коммит ${head}`,
      checkStatus: {
        queued: "в очереди",
        running: "идут",
        passed: "прошли",
        failed: "не прошли",
        missing: "нет результата",
        unavailable: "GitHub не отвечает",
      } satisfies Record<TaskCheckStatus, string>,
      checkItem: {
        queued: "в очереди",
        running: "идёт",
        passed: "прошла",
        failed: "не прошла",
        missing: "нет результата",
        unavailable: "GitHub не отвечает",
      } satisfies Record<TaskCheckStatus, string>,
      checksHead: (head: string) => `коммит ${head}`,
      targetItem: (target: string) => `ветка содержит свежий ${target}`,
      targetReason: {
        behind: (target: string) => `ветка ${target} ушла вперёд`,
        target_unknown: (target: string) => `ветка ${target} не найдена`,
      },
      merge: "Слияние",
      mergeStatus: {
        not_ready: "не готово",
        ready: "можно вливать",
        merged: "влито",
      } satisfies Record<MergeStatus, string>,
      mergeNote: {
        not_ready:
          "Нужны одобрение ревью и зелёные проверки последнего коммита.",
        ready: "Ревью одобрено, проверки зелёные: лид вольёт задачу.",
        merged: "Влито после успешных проверок этого коммита.",
      } satisfies Record<MergeStatus, string>,
      mergeCommit: (commit: string) => `коммит ${commit}`,
    },
    roster: {
      title: "Агенты",
      limits: "Лимиты этих агентов",
      count: (count: number) =>
        counted(count, {
          one: "агент",
          few: "агента",
          many: "агентов",
          other: "агента",
        }),
      columns: {
        agent: "Агент",
        model: "Программа и модель",
        account: "Аккаунт",
        state: "Состояние",
        task: "Задача",
      },
      live: {
        folder: "Папка",
        empty: "Работающих ролей нет",
        emptyText: "Добавьте роль, чтобы запустить агента в этом проекте.",
        starting: "Запускаем роль",
        makeRole: "Сделать ролью",
        makeRoleReason:
          "Не нашли диалог этого агента в обычном терминале. Продолжить его в роли не получится.",
        makeRoleAlternative: (program: string | undefined) =>
          `Можно запустить новую роль в ${program ?? "той же программе агента"}.`,
        resumeAsRole: "Продолжить в роли",
        adoptionHint: "Терминал остановится, и диалог продолжится в роли.",
        adoptionFreshHint: (program: string | undefined) =>
          `adehq не нашёл в этом терминале диалог, который можно продолжить. Терминал остановится, и роль запустит новую сессию в ${program ?? "той же программе агента"} с тем же аккаунтом и папкой.`,
        confirmStop: "Остановить терминал, даже если агент ещё работает",
        confirmStopHint:
          "Без галочки терминал продолжит работу. Вы можете подтвердить остановку, когда агент закончит ответ.",
        adoptionErrors: {
          adoption_source_changed:
            "Сессия в терминале изменилась. Откройте форму заново из строки агента.",
          adoption_account_unknown:
            "adehq не нашёл зарегистрированный аккаунт этого агента.",
          adoption_foreground_unavailable:
            "Не удалось определить, какой агент сейчас запущен в обычном терминале.",
          adoption_windows:
            "В Windows пока нельзя определить запущенного в терминале агента для переноса в роль.",
          adoption_checkout_root:
            "Агент должен быть запущен в корне проекта или одной из его рабочих копий.",
          adoption_account_outside_plan:
            "Аккаунта этого агента нет среди аккаунтов проекта.",
          adoption_transcript_unavailable:
            "Не удалось прочитать файлы сессий этого агента.",
          adoption_session_ambiguous:
            "Этот диалог может принадлежать другому открытому терминалу с тем же аккаунтом и папкой.",
          adoption_hooks_unavailable:
            "Эта установка Codex не позволяет подтвердить возобновлённую сессию.",
          adoption_survivors:
            "Старый процесс ещё может работать. Диалог сохранён на диске.",
          lease_held: "Сессия уже закреплена за другой ролью.",
          session_busy:
            "Сессию использует другая роль. Попробуйте ещё раз позже.",
          outside_authority: "Этой сессией управляет программа вне adehq.",
        } as Record<string, string>,
        startNew: "Запустить новую роль",
        firstTaskNow:
          "Агент прочитает первое задание при запуске и потратит лимит аккаунта на ответ. Текст можно изменить или очистить.",
        firstTaskNone:
          "Агент запустится без сообщения и будет ждать, пока вы напишете.",
        launchUnavailable: (client: string) =>
          `Запуск роли в ${client} пока недоступен.`,
        enableTeam: "Перейти в командный режим и добавить роль",
        enableTeamAdoption: "Перейти в командный режим и сделать ролью",
        enableTeamHint:
          "В командном режиме в проекте может быть несколько ролей.",
        waiting: "Ждёт запуска",
        /** A role in the sentences below; its own title can be any word. */
        agentNamed: (title: string) => `Агент «${title}»`,
        /** None of the project's accounts starts the role's program. */
        nobody: (title: string, client: string) =>
          `${title} не запущен: среди аккаунтов проекта нет доступного для ${client}. Выберите аккаунт.`,
        /** The project's accounts are only full, so the role waits for a person. */
        full: (title: string, until?: string) =>
          `${title} не запущен: лимит аккаунтов проекта закончился.${until ? ` Запустить можно после ${moment(until)}.` : ""}`,
        accountAtLaunch: "Выберем при запуске",
        start: (title: string) => `Запустить «${title}»`,
        startFresh: (title: string) => `Запустить «${title}» с новой сессией`,
        startShort: "Запустить",
        remove: (title: string) => `Убрать роль «${title}»`,
        removeShort: "Убрать",
        loading: "Читаем роли проекта…",
        failed: "Роли не загрузились.",
        /** The agents a role started, folded under its row. */
        branch: {
          of: (title: string) => `Под «${title}»:`,
          none: "Агентов нет",
          working: (count: number) => `работает: ${numbers.format(count)}`,
          free: (count: number) => `свободно: ${numbers.format(count)}`,
          stopped: (count: number) => `остановлено: ${numbers.format(count)}`,
          attention: (count: number) =>
            `требует внимания: ${numbers.format(count)}`,
          removed: "Убран",
        },
      },
      noTask: "нет задачи",
      moreTasks: (count: number) => `и ещё ${numbers.format(count)}`,
      add: "Добавить роль",
      missingPm: "В команде нет ПМ",
      addPm: "Добавить ПМ",
      manage: (name: string) => `Управление ролью «${name}»`,
      pausedAt: (time: string) => `на паузе с ${time}`,
      pauseHint:
        "Пауза снимает роль с присмотра и закрывает её терминал. Бриф и история остаются.",
      pausedHint:
        "Роль не работает и не тратит лимиты. Снимите паузу, когда она снова понадобится.",
      leadStays:
        "Лида разработки нельзя убрать: без него задачи некому раздавать. Его можно поставить на паузу.",
      removed: "Убранные роли",
      removedAt: (time: string) => `убрана в ${time}`,
    },
    /** ADE-182: «Агенты» in the rail, the roles of every project. */
    global: {
      nextAccount: (account: string) => `Дальше: ${account}`,
      loading: "Читаем роли проектов…",
      summary: (roles: number, projects: number) =>
        `${counted(roles, {
          one: "роль",
          few: "роли",
          many: "ролей",
          other: "роли",
        })} в ${counted(projects, {
          one: "проекте",
          few: "проектах",
          many: "проектах",
          other: "проекта",
        })}`,
      empty: "Ролей пока нет",
      agentsNotStarted: "Агенты не запущены",
      emptyText: "Запустите агента в проекте, чтобы увидеть его здесь.",
      teamless: "Проекты без ролей",
      withoutConfiguredAgents: "Проекты без настроенных агентов",
      noRoles: "нет ролей",
      agentNotStarted: "Агент не запущен",
      openProject: "Открыть проект",
      outsideRole: "вне роли",
      handStarted: "Запущен вручную",
      makeAgent: "Сделать агентом",
      startNewAgent: "Запустить нового агента",
      makeAgentReason:
        "Не нашли диалог этого агента в обычном терминале. Продолжить его не получится.",
      makeAgentAlternative: (program: string | undefined) =>
        `Можно начать новую сессию в ${program ?? "той же программе агента"}.`,
      adoptionHint: "Терминал остановится, а агент проекта продолжит диалог.",
      adoptionFreshHint: (program: string | undefined) =>
        `Терминал остановится, а агент проекта начнёт новую сессию в ${program ?? "той же программе агента"} с тем же аккаунтом и в той же папке.`,
      handSummary: (agents: number, single = false) =>
        `${counted(agents, { one: "агент", few: "агента", many: "агентов", other: "агента" })} ${single ? (plural.select(agents) === "one" ? "запущен вручную" : "запущены вручную") : "вне ролей"}`,
      failed: "Роли не прочитаны",
      retry: "Повторить",
    },
    roles: {
      pm: "ПМ",
      lead: "Лид",
      worker: "Воркер",
      reviewer: "Ревьюер",
      standing: "Постоянная роль",
    } satisfies Record<AgentRole, string>,
    clients: {
      claude: "Claude",
      codex: "Codex",
      antigravity: "Antigravity",
      qwen: "Qwen",
    } satisfies Record<ClientId, string>,
    clientModel: (client: string, model: string) => `${client} · ${model}`,
    agentState: {
      working: "работает",
      reviewing: "на ревью",
      waiting: "ждёт",
      idle: "свободен",
      restarting: "перезапускается",
      stuck: "завис",
      stopped: "остановлен",
      limit: "лимит исчерпан",
      no_account: "нет аккаунта",
      starting: "запускается",
      paused: "на паузе",
    } satisfies Record<AgentState, string>,
    noAccount: "нет аккаунта",
    stateDetail: (state: string, detail: string) => `${state} · ${detail}`,
    stuckFor: (minutes: number) => `нет вывода ${numbers.format(minutes)} мин`,
    limitUntil: (time: string) => `сброс ${atReady(time)}`,
    agent: {
      role: "Роль",
      model: "Модель",
      account: "Аккаунт",
      task: "Задача",
      noTask: "нет задачи",
      hint: {
        stuck: (minutes: number) =>
          `Нет вывода ${numbers.format(minutes)} мин. Обычно помогает перезапуск: сессия и вкладка останутся те же.`,
        limit: (account: string, reset: string | null) =>
          reset
            ? `Лимит аккаунта ${account} исчерпан, сброс ${atReady(reset)}. Можно сменить аккаунт.`
            : `Лимит аккаунта ${account} исчерпан. Можно сменить аккаунт.`,
        no_account: "Агенту не выбран аккаунт, поэтому он не может работать.",
        stopped:
          "Агент остановлен. Его задача ждёт, пока вы его запустите или замените.",
        starting: "Роль запускается: читает бриф и первое задание.",
        paused: (time: string) =>
          `Роль на паузе с ${time}: не работает и не тратит лимиты. Снять паузу можно в строке роли в списке агентов.`,
        removed: (time: string) =>
          `Роль убрана в ${time}. Её запись терминала и диалог остались здесь. Вернуть роль можно через «Добавить роль» с тем же названием: история продолжится.`,
      },
      controls: "Управление агентом",
      stop: "Остановить",
      start: "Запустить",
      restart: "Перезапустить",
      replace: "Заменить",
      changeModel: "Сменить модель",
      changeAccount: "Сменить аккаунт",
      chooseAccount: "Выбрать аккаунт",
      views: "Вид агента",
      terminal: "Терминал",
      dialogue: "Диалог",
      screen: "Экран терминала",
      replay: "Сначала",
      replayLabel: "Показать запись терминала сначала",
      recording: "запись на демо-данных",
      busy: "работает…",
      dialogueEmpty: "Диалога пока нет.",
      composer: (name: string) => `Сообщение агенту «${name}»`,
      send: "Отправить",
    },
    confirm: {
      note: "Это концепт: команда не выполняется, меняется только демо-состояние.",
      cancel: "Отмена",
      stop: {
        title: (name: string) => `Остановить агента «${name}»?`,
        text: (task: string | null) =>
          task
            ? `Агент прервёт работу над задачей ${task}. Задача останется за ним, пока вы его не запустите или не замените.`
            : "Агент прервёт текущую работу.",
        confirm: "Остановить",
      },
      restart: {
        title: (name: string) => `Перезапустить агента «${name}»?`,
        text: "Текущий шаг прервётся. Агент продолжит ту же сессию в той же вкладке: история и задача сохранятся.",
        confirm: "Перезапустить",
      },
      replace: {
        title: (name: string) => `Заменить агента «${name}»?`,
        text: (task: string | null) =>
          task
            ? `Роль продолжит новая сессия: она получит задачу ${task}, переписку и ветку. Эта сессия остановится.`
            : "Роль продолжит новая сессия. Эта сессия остановится.",
        choice: "Кем заменить",
        confirm: "Заменить",
      },
      model: {
        title: (name: string) => `Модель агента «${name}»`,
        text: "Новая модель начнёт со следующего ответа агента.",
        choice: "Модель",
        current: "сейчас",
        confirm: "Сменить модель",
      },
      account: {
        title: (name: string) => `Аккаунт агента «${name}»`,
        text: "Агент перезапустится с этим аккаунтом в той же вкладке.",
        choice: "Аккаунт",
        usage: roleQuotaUsage,
        none: "Для программы этого агента нет аккаунтов.",
        exhausted: (reset: string | null) =>
          reset ? `лимит исчерпан, сброс ${atReady(reset)}` : "лимит исчерпан",
        confirm: "Сменить аккаунт",
      },
    },
    done: {
      stop: (name: string) => `Агент «${name}» остановлен.`,
      start: (name: string) =>
        `Агент «${name}» запускается: та же сессия, та же вкладка.`,
      started: (name: string) =>
        `Агент «${name}» запущен: та же сессия, та же вкладка.`,
      restart: (name: string) =>
        `Агент «${name}» перезапускается: та же сессия, та же вкладка.`,
      restarted: (name: string) =>
        `Агент «${name}» перезапущен: та же сессия, та же вкладка.`,
      replace: (name: string, from: string, to: string) =>
        `Агент «${name}»: новая сессия, ${from} → ${to}.`,
      limit: (name: string, account: string) =>
        `Агент «${name}» стоит: лимит аккаунта ${account} исчерпан.`,
      noAccount: (name: string) =>
        `Агент «${name}» не запустился: нет аккаунта.`,
      model: (name: string, model: string) =>
        `Модель агента «${name}»: ${model}.`,
      account: (name: string, account: string) =>
        `Аккаунт агента «${name}»: ${account}.`,
      sent: (name: string) => `Сообщение для агента «${name}» отправлено.`,
      queued: (name: string) =>
        `Агент «${name}» сейчас не работает: сообщение ждёт в его очереди.`,
      roleAdded: (name: string) => `Роль «${name}» запускается.`,
      roleStarted: (name: string) => `Роль «${name}» работает.`,
      rolePaused: (name: string) => `Роль «${name}» на паузе.`,
      roleResumed: (name: string) =>
        `С роли «${name}» снята пауза: она запускается.`,
      roleRemoved: (name: string) =>
        `Роль «${name}» убрана. Её история в «Убранных ролях».`,
    },
    events: {
      stop: "■ Остановлен владельцем",
      start: "▶ Запуск: та же сессия",
      restart: "↻ Перезапуск: та же сессия, та же вкладка",
      resumed: "✓ Сессия продолжена",
      replace: (from: string, to: string) => `⇄ Замена: ${from} → ${to}`,
      replaced: "✓ Новая сессия приняла задачу и переписку",
      limit: (account: string, reset: string | null) =>
        reset
          ? `Лимит аккаунта ${account} исчерпан. Сброс в ${reset}.`
          : `Лимит аккаунта ${account} исчерпан.`,
      noAccount: "Не удалось войти: аккаунт для этого агента не выбран.",
      model: (from: string, to: string) => `Модель: ${from} → ${to}`,
      account: (from: string, to: string) => `Аккаунт: ${from} → ${to}`,
      message: (text: string) => `› Сообщение от владельца: ${text}`,
      roleStart: (model: string) => `▶ Запуск роли: ${model}, бриф прочитан`,
      roleBack: "▶ Роль возвращена: история продолжена",
      rolePause: "■ Пауза роли: снята с присмотра, терминал закрыт",
      roleResume: "▶ Снята пауза: подъём из файла перезапуска",
      roleRemove: "■ Роль убрана из команды, терминал закрыт",
      started: "✓ Роль работает",
    },

    /** The one form for a standing role: the «Агенты» tab and the wizard. */
    roleForm: {
      title: "Добавить роль",
      who: "Кто это в команде",
      intro:
        "Постоянная роль работает всё время и ведёт свою область. Воркеров для задач по-прежнему запускает лид: их сюда добавлять не нужно.",
      area: "Область",
      areas: {
        development: "Разработка",
        design: "Дизайн",
        marketing: "Маркетинг",
        content: "Контент",
        outreach: "Связь с людьми",
        devops: "DevOps",
        other: "Другая",
      } satisfies Record<RoleArea, string>,
      areaHints: {
        development: "код, исправления и новые функции",
        design: "макеты экранов и их согласование",
        marketing: "реклама, кампании и их цифры",
        content: "тексты, картинки и посты",
        outreach: "переписка с людьми вне команды",
        devops: "серверы, выкладки и их проверки",
        other: "своя область: назовите её ниже",
      } satisfies Record<RoleArea, string>,
      name: "Название роли",
      nameHint: "До 40 знаков, например «Support».",
      model: "Программа и модель",
      modelHint:
        "Сначала стоит Claude Opus: его adehq берёт для постоянных ролей, если вы не выберете другую модель.",
      account: "Аккаунт",
      accountHint: "Занятость как в «Лимитах».",
      accountHintPlanned:
        "Занятость как в «Лимитах», вместе с ролями, уже выбранными для нового проекта.",
      usage: roleQuotaUsage,
      spent: (reset: string | null) =>
        reset ? `лимит исчерпан, сброс ${atReady(reset)}` : "лимит исчерпан",
      noAccounts: (program: string) =>
        `У ${program} нет аккаунтов. Выберите другую модель.`,
      reason: "Почему роль постоянная",
      reasons: {
        account: "У области свой аккаунт: рекламный кабинет, магазин, сервис",
        channel: "Свой канал: чат, почта или соцсеть, где она отвечает",
        schedule: "Работа по расписанию: отчёты, публикации, проверки",
        queue: "Очередь работы от других ролей",
        approval: "Согласования с вами: макеты, тексты, бюджеты",
      } satisfies Record<StandingReason, string>,
      reasonNote:
        "Если ни один повод не подходит, роль не нужна постоянно: такую работу лид отдаст воркеру по задаче.",
      instruction: "Первое задание",
      instructionHint: "Необязательно. Роль получит его сразу после запуска.",
      plan: "Что будет сделано",
      by: {
        pm: "ПМ проекта",
        newPm: "ПМ нового проекта",
        ade: "adehq",
      },
      steps: {
        brief: "Бриф роли: область, повод и первое задание",
        launch: (model: string, account: string | null) =>
          account ? `Запуск: ${model}, аккаунт ${account}` : `Запуск: ${model}`,
        roster: "Строка роли в составе команды",
        watch:
          "Присмотр: после падения или перезагрузки adehq поднимет роль снова",
      },
      withProject:
        "Роль запустится вместе с проектом, после «Да, создать» на последнем шаге.",
      cost: "Цена до вашего «Да»",
      week: (account: string, before: number, after: number) => {
        const now = quotaRemaining(before);
        const next = quota.amount(quotaRemaining(after));
        return `${account}: ${now > 0 ? weeklyQuotaLeft(now) : "недельный лимит исчерпан"}, ${next === null ? "с этой ролью лимит будет исчерпан" : `с этой ролью останется около ${next}`}`;
      },
      weekUnknown: (account: string) =>
        `${account}: сколько недели займёт роль, пока не знаем`,
      reset: (time: string) => `сброс ${atReady(time)}`,
      money: (usd: number) =>
        `Около ${dollars.format(usd)} за 7 дней по ценам API: медиана постоянных ролей на этой модели.`,
      moneyUnknown:
        "Сколько роль стоит на этой модели, пока не знаем: в сводке расхода нет данных.",
      idle: "Постоянная сессия тратит токены и в простое.",
      noRoom: (account: string, reset: string | null) =>
        reset
          ? `На ${account} нет места до сброса ${atReady(reset)}. Выберите другой аккаунт.`
          : `На ${account} не хватит места на неделю. Выберите другой аккаунт.`,
      tight: (account: string) =>
        `${account} почти занят: к концу недели места может не хватить.`,
      revive: (name: string, time: string) =>
        `Роль «${name}» убрали в ${time}. Её папка и история остались: новая сессия продолжит их.`,
      errors: {
        empty: "Назовите роль.",
        long: "Название длиннее 40 знаков.",
        taken: (name: string) => `Роль «${name}» уже есть в команде.`,
        paused: (name: string) =>
          `Роль «${name}» на паузе: снимите паузу в её строке.`,
        reason: "Выберите, почему роль постоянная.",
        account: "Выберите аккаунт, на котором есть место.",
      },
      confirm: "Да, добавить роль",
      cancel: "Отмена",
      note: "Это концепт: роль появляется только в демо-данных.",
    },

    /** Pause, resume and remove, offered on a role's row. */
    roleActions: {
      pause: "Пауза роли",
      resume: "Снять паузу",
      remove: "Убрать роль",
      steps: "По порядку",
      pauseTitle: (name: string) => `Поставить роль «${name}» на паузу?`,
      pauseText:
        "Роль перестанет работать и тратить лимиты. Её бриф, файл перезапуска и история останутся.",
      holdsTask: (task: string) =>
        `Задача ${task} подождёт, пока вы не снимете паузу.`,
      leadPause: "Пока лид на паузе, новые задачи воркерам никто не раздаёт.",
      resumeTitle: (name: string) => `Снять паузу с роли «${name}»?`,
      resumeText:
        "Роль поднимется из своего файла перезапуска: новая сессия продолжит ту же историю.",
      removeTitle: (name: string) => `Убрать роль «${name}»?`,
      removeText:
        "Роль уйдёт из состава команды. Её папка и история останутся в «Убранных ролях».",
      removeBack:
        "Вернуть роль можно через «Добавить роль» с тем же названием: история продолжится.",
      unwatch: "Снять роль с присмотра, чтобы adehq не поднял её снова",
      mark: "Отметка «на паузе» в составе команды с датой проверки",
      close: "Закрыть терминал роли; файл перезапуска останется",
      unlist: "Убрать строку роли из состава команды; папка роли останется",
      restore: "Поднять роль из файла перезапуска",
      unmark: "Снять отметку «на паузе» в составе команды",
      watch: "Вернуть роль под присмотр",
      order:
        "Сначала роль снимают с присмотра, потом закрывают терминал: иначе adehq примет закрытие за падение и поднимет её снова.",
      notMember:
        "Это пауза роли. Остановить агента на время можно в его карточке.",
      confirmPause: "Поставить на паузу",
      confirmResume: "Снять паузу",
      confirmRemove: "Убрать роль",
    },
  },

  /** «Новый проект»: four steps, one question each. */
  wizard: {
    title: "Новый проект",
    stepOf: (step: number, total: number) =>
      `Шаг ${numbers.format(step)} из ${numbers.format(total)}`,
    stepsLabel: "Шаги нового проекта",
    steps: {
      name: "Имя",
      code: "Код",
      agents: "Агенты",
      plan: "План",
    },
    stepDone: (name: string) => `${name}: готово`,
    cancel: "Отмена",
    back: "Назад",
    next: "Далее",
    fix: "Проверьте отмеченное поле.",
    name: {
      question: "Как назовём проект?",
      field: "Название",
      folder: "Имя папки латиницей",
      folderHint: (path: string) => `Проект будет в папке ${path}`,
      errors: {
        empty: "Назовите проект.",
        folder: "Только латинские буквы, цифры и дефис, до 40 знаков.",
        taken: (folder: string) =>
          `Папка ${folder} уже занята другим проектом.`,
      },
      existing: (name: string) =>
        `Это папка проекта «${name}». Новый проект для него не нужен: роли и агентов добавляют на его вкладке «Агенты».`,
      openAgents: (name: string) => `Открыть «${name}», вкладку «Агенты»`,
    },
    code: {
      question: "Где лежит код?",
      new: "Новый репозиторий",
      newHint: "adehq создаст папку и репозиторий",
      existing: "Уже есть репозиторий",
      existingHint: "Укажите папку на этом компьютере или ссылку",
      folder: "Папка проекта",
      worktrees: "Worktree задач",
      source: "Папка или ссылка",
      layout: "Одна папка для всех проектов, worktree задач рядом с ними.",
      errors: {
        source: "Укажите папку или ссылку на репозиторий.",
      },
    },
    agents: {
      question: "Кто будет в команде?",
      team: "Команда",
      always: "всегда в команде",
      pm: "PM",
      pmHint: "ведёт проект и говорит с вами",
      development: "Development",
      developmentHint: "раздаёт работу исполнителям и проверяет её",
      added: "запустится после «Да»",
      remove: (name: string) => `Убрать «${name}» из команды`,
      removeShort: "Убрать",
      removed: (name: string) => `Роль «${name}» убрана из команды.`,
      joined: (name: string) => `Роль «${name}» добавлена в команду.`,
      workers:
        "Исполнителей для задач запускает лид, когда задачи появятся: их здесь нет.",
      cost: (usd: number) => `около ${dollars.format(usd)} за 7 дней`,
      total: (roles: number, usd: number) =>
        `${counted(roles, {
          one: "постоянная роль",
          few: "постоянные роли",
          many: "постоянных ролей",
          other: "постоянной роли",
        })} · около ${dollars.format(usd)} за 7 дней`,
      loading: "Загружаем ваши аккаунты…",
      loadFailed: "Не удалось загрузить аккаунты.",
      retry: "Повторить",
    },
    plan: {
      question: (name: string) => `Создаём «${name}»?`,
      answers: "Ваши ответы",
      edit: "Изменить",
      change: (step: string) => `Изменить: ${step}`,
      repoNew: (path: string) => `Новый репозиторий в ${path}`,
      repoExisting: (source: string) => `Код из ${source}`,
      plan: "План",
      folder: "Папка и репозиторий",
      pm: "ПМ проекта: запуск и его файлы",
      roles: (names: string) => `Роли: ${names}`,
      ready: "Проверка готовности",
      cost: (usd: number) =>
        `Цена: около ${dollars.format(usd)} за 7 дней на всю команду, и постоянные сессии тратят токены в простое.`,
      create: "Да, создать",
      demo: "Это концепт: проект не создаётся. Создавать проекты adehq научится вместе с ядром.",
    },
    introductions,
    core: {
      existingHint: "Папка с Git-репозиторием на этом компьютере",
      path: "Папка репозитория",
      pathError: "Укажите папку репозитория.",
      deferStart: {
        button: "Создать без запуска агента",
        hint: "Агента запустите потом, когда добавите аккаунт.",
        /** Without a title it is the project's one agent. */
        hintFull: (title?: string, until?: string) =>
          `Запустите ${title ?? "агента"} на странице проекта${until ? ` после ${moment(until)}` : ", когда лимит обновится"}.`,
        hintCharged: (title?: string) =>
          `Запустите ${title ?? "агента"} на странице проекта.`,
      },
      clone: "Клонировать по ссылке",
      cloneHint: "Git-репозиторий по HTTPS или SSH",
      url: "Ссылка на репозиторий",
      urlEmpty: "Укажите ссылку на репозиторий.",
      cloneInTerminal:
        "Клонируйте репозиторий во вкладке терминала, затем выберите его папку.",
      mode: "Как работать",
      team: "Команда",
      teamHint: "PM начнёт сразу, Development подождёт вашего запуска",
      single: "Один агент",
      singleHint: "Один агент без команды",
      nobody: "Пока никого не запускать",
      nobodyHint: "Проект появится в списке, агентов можно добавить потом.",
      agent: "Агент",
      agentHint: "работает в папке проекта",
      startsNow: "запустится сразу",
      waits: "ждёт запуска",
      configure: (name: string) => `Настроить: ${name}`,
      configureShort: "Настроить",
      client: "CLI агента",
      account: "Аккаунт",
      model: "Модель",
      modelDefault: "по умолчанию",
      launchOrder: "по порядку запуска",
      /** ADE-664: a missing account or client is solved in the wizard itself. */
      setup: {
        add: "Добавить аккаунт",
        open: "Открыть аккаунты",
        other: "Выбрать другого агента",
        title: (client: string) => `Аккаунты ${client}`,
        kept: "Ваши ответы сохранены. Когда всё будет готово, план проверится сам.",
        /** On a device other than the computer running adehq. */
        remote:
          "Вход идёт на компьютере, где работает adehq: браузер откроется там. Если компьютера нет рядом, выберите другого агента или вернитесь позже, ответы сохранятся.",
        byHand: (program: string | undefined) =>
          `Здесь adehq не может установить ${program ?? "программу агента"}. Откройте «Как установить», а потом вернитесь в это окно.`,
        solved: "Готово, план проверен заново.",
      },
      resumed:
        "Продолжаем с того места, где вы остановились. «Отмена» начнёт заново.",
      linkNotKept:
        "Введите ссылку ещё раз: adehq её не хранит, в ней может быть пароль.",
      planLoading: "Проверяем план…",
      planFailed: "Ядро не вернуло план.",
      writes: "Что сделает adehq",
      write: {
        root: (path: string) => `Создаст папку проектов ${path}`,
        dir: (path: string) => `Создаст папку ${path}`,
        takeEmpty: (path: string) => `Возьмёт пустую папку ${path}`,
        git_init: "Создаст Git-репозиторий с веткой main",
        clone: (url: string | undefined, path: string) =>
          url
            ? `Клонирует ${url} в ${path}`
            : `Клонирует репозиторий в ${path}`,
        commit: (who?: string) =>
          who
            ? `Сделает пустой первый коммит от ${who}`
            : "Сделает пустой первый коммит",
        register: "Добавит проект в список",
        registerFolder: (path: string) =>
          `Добавит папку ${path} в список, ничего в ней не меняя`,
        role: (title: string, detail: string) => `${title}: ${detail}`,
        /** What the plan's line says where the person chose nothing. */
        modelDefault: "модель по умолчанию",
        accountAtStart: "аккаунт выберем при запуске",
        start: (title: string) => `Запустит «${title}»`,
      },
      done: "сделано",
      problems: "Что мешает",
      problem: {
        gitConfigChecking: "Проверяем…",
        gitConfigRetry: "Проверить снова",
        gitConfig: (file: string | null, line?: number) => {
          if (!file)
            return "Не удалось прочитать настройки Git. Исправьте файл и попробуйте снова.";
          const where = line === undefined ? file : `${file}, строка ${line}`;
          return `Git не может прочитать ваши настройки: ${where}. Исправьте файл и попробуйте снова.`;
        },
        cloneUrl:
          "Укажите HTTPS- или SSH-ссылку без пароля, параметров и фрагмента. Имя пользователя допускается только для SSH.",
        key: (reason: string) => `Имя папки не подходит: ${reason}`,
        noAccount: (client: string) => `Для ${client} нет аккаунта`,
        /** The accounts that the new project will work on have none for the role. */
        listNone: (title: string, client: string) =>
          `${title} не запустится: среди аккаунтов для новых проектов нет доступного для ${client}. Выберите аккаунт для него или запустите его позже.`,
        listFull: (title: string) =>
          `${title} сейчас не запустится: лимит аккаунтов для новых проектов закончился.`,
      },
      blocked: "Сначала решите то, что мешает.",
      changed: "План изменился. Проверьте новый план и подтвердите снова.",
      continue: "Да, продолжить",
      startOn: "Да, запустить",
      sending: "Отправляем…",
      progress: "Создаём проект",
      steps: {
        folder: "Папка",
        repository: "Репозиторий и первый коммит",
        clone: "Клонирование репозитория",
        register: "Проект в списке",
        roles: "Роли",
        startPm: "Запуск ПМ",
        startAgent: "Запуск агента",
      },
      stepState: {
        pending: "ждёт",
        running: "идёт",
        done: "готово",
        skipped: "пропущено",
        failed: "ошибка",
      } as Record<string, string>,
      itemState: {
        pending: "ждёт",
        done: "готово, ждёт запуска",
        kept: "осталась",
        started: "запущен",
        started_lost: "запуск прервался",
        failed: "не запущен",
      } as Record<string, string>,
      failed: {
        folder: "Не удалось создать папку",
        repository: "Репозиторий не создан",
        clone: "Не удалось клонировать репозиторий",
        register: "Проект не добавлен в список",
        roles: "Создание не закончено: роли",
        start: (title: string) => `«${title}» не запущен`,
      },
      next: {
        retry: "Повторить",
        choose_another_name: "Другое имя",
        open_as_folder: "Открыть как существующую папку",
        open_project: "Открыть проект",
        choose_account: "Выбрать аккаунт",
        restart: "Открыть проект",
      } as Partial<Record<string, string>>,
      signIn: "Войдите в аккаунт в Настройках, затем повторите.",
      install:
        "Установите программу агента в «Настройках» и повторите попытку.",
      cancel: "Отменить создание",
      cancelled: "Создание отменено.",
      left: "На диске осталось:",
      leftHint:
        "Папку можно удалить вручную или открыть снова как существующую.",
      dismiss: "Скрыть",
      pickAccount: "Выберите аккаунт",
      chooseFor: (title: string) => `Аккаунт для «${title}»`,
      rows: "Новые проекты",
      row: {
        running: (step: string) => `Создаётся: ${step}`,
        failed: (step: string) => `Остановилось: ${step}`,
        cancelling: "Отменяется",
        cancelled: "Отменено, папка осталась",
      },
      unfinished: (step: string) => `Создание не закончено: ${step}`,
      standing: (reason: string) => `постоянная: ${reason}`,
      reasons: {
        account: "свой аккаунт",
        channel: "свой канал",
        schedule: "работа по расписанию",
        queue: "очередь работы",
        approval: "согласования с вами",
      } satisfies Record<StandingReason, string>,
      firstPrompt: "с первым заданием",
      introduction: "Вводная",
      introductionHint: "Выбирает только текст ниже. Права роли не меняются.",
      firstTaskHint:
        "Агент получит этот текст первым заданием. Его можно изменить или очистить.",
      firstTaskNow: (name: string) =>
        `${name} прочитает этот текст сразу после создания проекта и ответит. Это расходует лимит аккаунта. Текст можно изменить или очистить.`,
      firstTaskNone: (name: string) =>
        `${name} запустится без сообщения и будет ждать, пока вы напишете.`,
      agentIntroduction: "Вводная для агента",
      agentIntroductionHint:
        "Агент прочитает этот текст вместе с вашим первым сообщением. До него агент ничего не делает и не тратит лимит. Текст можно изменить или очистить.",
      agentIntroductionUnchecked:
        "Мы ещё не проверили, читает ли Antigravity эту вводную. Важное напишите агенту первым сообщением.",
      repository: {
        branch: (branch: string, head: string) =>
          `Репозиторий: ветка ${branch}, коммит ${head}`,
        detached: (head: string) =>
          `Репозиторий: без ветки (отделённый HEAD), коммит ${head}`,
        unborn: (branch: string) =>
          `Репозиторий: ветка ${branch}, коммитов ещё нет`,
        empty: "Репозиторий: ни ветки, ни коммитов",
      },
      changes: {
        title: "Что изменилось",
        line: (what: string, from: string, to: string) =>
          `${what}: ${from} → ${to}`,
        target: "Папка",
        found: "В папке",
        foundKind: {
          none: "ничего",
          empty_dir: "пустая папка",
          own_leftover: "оставленное этим созданием",
          repository: "репозиторий",
        },
        branch: "Ветка",
        head: "Коммит",
        noBranch: "без ветки",
        noCommit: "нет коммитов",
        identity: "Автор первого коммита",
        account: (title: string) => `Аккаунт «${title}»`,
      },
      addRole: "Добавить роль",
      addedHint: (area: string) => `постоянная роль: ${area}`,
      removeRole: (name: string) => `Убрать: ${name}`,
      removeShort: "Убрать",
      pickReason: "Выберите повод",
      cancelling: "Отменяем…",
      lost: "Связь с ядром прервалась. Когда она вернётся, adehq узнает, чем закончилось ваше «Да», и покажет это здесь.",
    },
  },

  speech: {
    megabytes: "МБ",
    stop: "Стоп",
    listen: "Слушать",
    speed: "Скорость",
    preparing: "Готовим звук…",
    playFailed: "Не удалось воспроизвести звук.",
    downloadOnComputer: "Скачайте голос на компьютере.",
    downloadVoice: "Скачать голос",
    unavailable: "Недоступно на этом компьютере",
    missing: "Можно скачать",
    downloading: "Скачиваем…",
    verifying: "Проверяем…",
    installing: "Устанавливаем…",
    cancelling: "Отменяем…",
    installed: "Установлено",
    cancelled: "Загрузка отменена",
    failed: "Не удалось скачать. Попробуйте ещё раз.",
    title: "Озвучка",
    acceptLicence: "Принимаю лицензию голоса",
    settingsFailed: "Не удалось обновить настройки озвучки.",
    loading: "Загружаем список голосов…",
    russian: "Русский",
    english: "Английский",
    model: "Supertonic 3 M1",
    voiceDownload: "Загрузка голоса",
    cancelDownload: "Отменить загрузку",
    deleteVoice: "Удалить голос",
    deleteQuestion: "Удалить этот голос?",
    deleteSharedQuestion: "Удалить голос для русского и английского языков?",
    sharedSize: (size: string) => `${size}, один голос для обоих языков`,
    download: "Скачать",
    hint: "Голоса для ответов агентов",
    rate: (rate: number) => `${String(rate).replace(".", ",")}×`,
  },
  shell: {
    skipToSection: "К разделу",
    sectionsLabel: "Разделы",
    sections: {
      projects: "Проекты",
      agents: "Агенты",
      overview: "Обзор",
      limits: "Лимиты",
      resources: "Ресурсы",
      localModels: "Локальные модели",
      settings: "Настройки",
    },
    sectionText: {
      overview:
        "Всё, что ждёт вашего решения, по всем проектам одним списком: планы, вопросы, ревью, разрешения.",
      settings: "Язык интерфейса на этом устройстве.",
    },
    settings: {
      cancel: "Отмена",
      navLabel: "Разделы настроек",
      back: "Все настройки",
      sections: {
        general: "Общие",
        accounts: "Аккаунты",
        catalogue: "Навыки и MCP",
        notifications: "Уведомления",
        access: "Доступ",
        folder: "Папка проектов",
        developer: "Для разработчика",
      },
      sectionText: {
        general: "Язык, экранный диктор и доверие к папкам",
        accounts: "Программы агентов и их аккаунты",
        catalogue: "Навыки, правила, MCP и память",
        notifications: "Куда приходят вопросы агентов",
        access: "Браузер в домашней сети и телефон",
        folder: "Где лежат проекты и их worktree",
        developer: "Демо-данные, длинные названия, терминал",
      },
      needsCore:
        "Эти настройки есть в приложении на компьютере, когда оно подключено к ядру.",
      developerMode: "Раздел для разработчика",
      skipFolderTrust: "Пропускать вопрос о доверии к папкам проектов",
      skipFolderTrustHint:
        "adehq пропускает этот вопрос при запуске агентов в проектах и рабочих копиях. Программы агентов сохраняют уже выданное доверие.",
      startAtLogin: {
        label: "Запускать при входе в систему",
        hint: "Ядро adehq запустится при следующем входе, даже если вы остановили его при закрытии окна.",
        needsUserApproval:
          "Разрешите запуск adehq при входе в настройках системы.",
        unavailable: "На этом компьютере запуск при входе недоступен.",
        readError: "Не удалось проверить запуск при входе.",
        writeError: "Не удалось изменить запуск при входе.",
        wouldStopCore:
          "Если выключить запуск при входе, macOS остановит работающее ядро adehq. Когда будете готовы, откройте «Системные настройки» › «Основные» › «Объекты входа» («Объекты входа и расширения» в macOS 15 и новее) и выключите adehq в списке фоновых приложений. При следующем входе ядро не запустится.",
        retry: "Проверить ещё раз",
      },
      developerModeHint: "Показывает в настройках демо-данные и демо-терминал.",
    },
    language: { label: "Язык", names: { ru: "Русский", en: "English" } },
    theme: {
      names: { dark: "Тёмная", light: "Светлая", system: "Как в системе" },
    },
    sectionLater: "Пока нет данных",
    system: "Система: в норме",
    user: "Владелец",
    userHint: "этот компьютер",
    menu: "Меню",
    window: {
      label: "Окно",
      minimize: "Свернуть",
      maximize: "Развернуть",
      restore: "Восстановить",
      close: "Закрыть",
    },
    search: {
      label: "Поиск и команды",
    },
    palette: {
      title: "Палитра команд",
      search: "Поиск и команды",
      close: "Закрыть",
      actions: {
        newProject: "Новый проект",
        existingProject: "Добавить существующий проект",
        launchClaude: "Запустить Claude",
        launchCodex: "Запустить Codex",
      },
    },
    voice: "Голосовой ввод",
    notifications: "Уведомления",
    notificationsNew: "Уведомления: есть новые",
    later: {
      voice: "Голосовой ввод появится позже.",
      profile: "Профиль и аккаунты появятся позже.",
      run: "«Запустить» появится позже.",
      more: "Другие действия с проектом появятся позже.",
      remove: "Убрать проект из списка можно будет позже.",
    },
    filter: {
      label: "Фильтр проектов",
      all: "Все",
      active: "Активные",
      archive: "Архив",
      noneActive: "Активных проектов нет",
      noneActiveText:
        "Активным проект становится, когда в нём работает терминал.",
      archiveEmpty: "Архив пуст",
      archiveText: "Здесь будут проекты, которые вы уберёте из списка.",
    },
    card: {
      counts: (worktrees: string, terminals: string) =>
        `${worktrees} · ${terminals}`,
      noTerminals: "терминалы не запущены",
      tooltip: (name: string, path: string) => `${name}\n${path}`,
      noAgent: "агент не запущен",
      firstMessage: "ждёт первого сообщения",
      /** The turn is over, and work of the agent's own goes on (tasks.md 9.2). */
      background: {
        command: "ждёт фоновую команду",
        unknown: "идёт фоновая работа",
      },
      agentState: {
        starting: "запускается",
        running: "работает",
        waiting_input: "свободен",
        waiting_approval: "ждёт подтверждения",
        at_limit: "лимит исчерпан",
        ended: "остановлен",
        unknown: "без статуса",
      },
      /** What a role waits for the owner with (docs/contracts/waiting.md). */
      waits: {
        permission: "ждёт подтверждения",
        question: "ждёт ответа",
        hooks_question: "ждёт ответа",
        limit: "лимит исчерпан",
        move_blocked: "лимит исчерпан",
        account_held: "аккаунт на паузе",
        model_overloaded: "модель перегружена",
        plan_stop: "агент остановлен",
        hold_ended: "запустите снова",
        start_unconfirmed: "запуск не подтверждён",
        resumed_idle: "сессия возобновлена, нужно сообщение",
        limit_reset: "лимит сброшен, нужно сообщение",
        limit_room: "лимит снова свободен, нужно сообщение",
        limit_reset_payer: "лимит сброшен, ждёт вас",
        limit_room_payer: "лимит снова свободен, ждёт вас",
        limit_refused: "лимит отказал снова, нужно сообщение",
        try_failed: "попытка не удалась, запустите агента",
        payer_changed: "работа может идти не по подписке",
        key_sign_in: "ключ API отклонён",
        unread: "есть непрочитанные письма",
      },
    },
    badge: {
      active: "Активен",
      idle: "Не запущен",
      paused: "На паузе",
      away: "Нет связи",
    },
    /** What a project's main folder is on (ADE-851). */
    folder: {
      branch: (name: string) => `ветка ${name}`,
      detached: (commit: string | null) =>
        commit ? `отдельный коммит ${commit}` : "отдельный коммит",
      /** On a project's card, where «отдельный коммит» takes two lines. */
      commit: (commit: string) => `коммит ${commit}`,
      unread: "ветка не прочитана",
      gone: "папки нет",
    },
    header: {
      openIde: "Открыть в IDE",
      details: "О проекте",
      run: "Запустить",
      more: "Ещё действия",
    },
    tabs: {
      label: "Разделы проекта",
      overview: "Обзор",
      tasks: "Задачи",
      agents: "Агенты",
      code: "Код",
      worktree: "Worktree",
      ci: "CI",
      settings: "Настройки",
    },
    teamTab: {
      empty: "Работа команды откроется здесь",
      text: "Задачи и агенты команды переезжают в свои вкладки.",
    },
  },

  overview: {
    label: "Обзор проекта",
    loading: "Загружаем обзор…",
    loadFailed: "Не удалось загрузить обзор проекта.",
    retry: "Повторить",
    noData: "нет данных",
    more: (count: number) => `ещё ${numbers.format(count)}`,
    ago,
    when,
    pm: {
      title: "ПМ",
      qualifier: "(агент)",
      noTeam: "У проекта пока нет команды.",
      noPm: "В команде нет агента с ролью ПМ.",
      model: "Модель ПМ",
      modelLabel: (current: string) => `Модель ПМ: ${current}`,
      dialog: "Диалог",
      team: (count: number) => `Команда ${numbers.format(count)}`,
      flags: "Агенты, которые держат работу",
      modelChanged: (model: string) => `Модель ПМ: ${model}.`,
    },
    waiting: {
      title: "Ждёт вас",
      all: "Всё, что ждёт вас, на вкладке «Задачи»",
      empty: "Ничего не ждёт",
      noTeam: "У проекта пока нет команды.",
      emptyText: "Когда команде понадобится ваше решение, оно появится здесь.",
      kind: {
        plan: "Одобрить план",
        question: "Вопрос ПМ",
        review: "Ревью",
        permission: "Разрешить",
      } satisfies Record<WaitingKind, string>,
      questions: "Вопросы вам",
      openTerminal: "Открыть терминал",
      openTask: (key: string) => `Открыть задачу ${key}`,
    },
    // ADE-694: how strictly agents work (strictness.md 2 and 4).
    strictness: {
      title: "Строгость",
      loose:
        "Данные могут пропасть: агенты без вопроса делают то, что вы назвали, с деньгами тоже. adehq не знает, с какой базой и с какими ключами оплаты здесь работают.",
      short: {
        draft:
          "Без тестов и проверки кода: собралось и запустилось, значит готово.",
        fast: "Без тестов. Другой агент один раз читает код.",
        usual:
          "Тесты и проверка другим агентом, для денег и данных моделью другого поставщика. До двух кругов для обычной задачи, до четырёх для денег и данных.",
        usualOneMaker:
          "Тесты и проверка другим агентом. Деньги и данные проверяет та же модель, что писала. До двух кругов для обычной задачи, до четырёх для денег и данных.",
        careful:
          "Проверяет модель другого поставщика. До двух кругов, для денег и данных до четырёх.",
        maximum:
          "Как «Тщательно» для денег и данных. До четырёх кругов, один проверяющий от другого поставщика.",
        own: "Вы сами настроили проверку в «Слиянии».",
      },
      long: {
        draft:
          "Без тестов, код никто не проверяет. Собралось и запустилось, значит готово.",
        fast: "Без тестов. Другой агент один раз читает код, автор сам открывает результат.",
        usual:
          "Тесты к своей правке. Код читает другой агент, а где деньги или данные, модель другого поставщика. Спрашивает перед тем, что нельзя вернуть. До двух кругов для обычной задачи, до четырёх для денег и данных.",
        usualOneMaker:
          "Тесты к своей правке. Код читает другой агент. Деньги и данные проверяет та же модель, что писала: другой в проекте нет. Спрашивает перед тем, что нельзя вернуть. До двух кругов для обычной задачи, до четырёх для денег и данных.",
        careful:
          "Агент запускает тесты к правке. Для денег и данных сначала пишет тест и сверяет контрольные суммы. Весь набор запускает CI. Без CI агент запускает его один раз. Модель другого поставщика проверяет каждую задачу. До двух кругов, для денег и данных до четырёх. Для крупной правки сначала план.",
        maximum:
          "Каждая задача идёт по правилам «Тщательно» для денег и данных. Один проверяющий от другого поставщика, до четырёх кругов.",
        own: "Вы сами настроили проверку в «Слиянии».",
      },
      /** A project with one agent: nobody reviews its work. */
      alone: {
        draft: "Без тестов: собралось и запустилось, значит готово.",
        fast: "Без тестов. Агент сам открывает результат.",
        usual:
          "Тесты к своей правке. Спрашивает перед тем, что нельзя вернуть.",
        careful:
          "Агент запускает тесты к правке. Для денег и данных сначала пишет тест и сверяет контрольные суммы. Весь набор запускает CI. Без CI агент запускает его один раз. Для крупной правки сначала план.",
        maximum:
          "Каждая задача идёт по правилам «Тщательно» для денег и данных.",
        own: "Вы сами настроили проверку в «Слиянии».",
      },
      needsMakerAlone: "Нужен аккаунт другого поставщика",
      onlyMaker: (maker: string) => `Сейчас в проекте только модели ${maker}.`,
      blocked: (step: string, why: string) =>
        `«${step}» пока не выбрать. ${why}`,
      notChosen: "Не выбрано",
      notChosenText: "Агенты работают по правилам «Слияния» в «Настройках».",
      chosen: (iso: string) => `Выбрали вы ${at(iso)}`,
      chosenShort: (iso: string) => `выбрали вы ${at(iso)}`,
      fromStart: "Так начинает каждый новый проект",
      fromStartShort: "так начинает каждый новый проект",
      changeAfterTurn: (names: string, count: number) =>
        `${names} сейчас ${count === 1 ? "работает" : "работают"} по прежней строгости. Новая начнёт действовать после текущего хода.`,
      changeWhenWorking: (names: string, count: number) =>
        count === 1
          ? `${names} узнает о новой строгости, когда снова начнёт работу.`
          : `${names} узнают о новой строгости, когда снова начнут работу.`,
      changeAfterRestart: (name: string) =>
        `${name} работает по прежней строгости. Перезапустите агента или напишите ему о новой.`,
      noCi: "CI не подключён, поэтому все тесты агент запускает сам.",
      lost: "Проверять некому: модели другого поставщика в проекте больше нет. Задачи не вливаются.",
      lostShort: "нужен второй поставщик",
      setUsual: "Поставить «Обычно»",
      saidProject: (step: string) => `Строгость проекта: ${step}.`,
      branches: "Ветки",
      allBranchesLabel: "Строгость для всех веток",
      branchPicker: {
        add: "+ Своя строгость для ветки",
        remove: "Убрать",
        alone:
          "В проекте с одним агентом слияния нет. Все правила строгости это указания агенту.",
        draft: "Перед слиянием adehq не требует проверки другим агентом и CI.",
        fast: "Перед слиянием adehq проверяет, что работу посмотрел другой агент. CI не требуется.",
        ci: "Перед слиянием adehq сверяет требования к CI. Проверка другим агентом не нужна.",
        team: "Нужна ли проверка другим агентом и CI, adehq сверяет перед слиянием.",
        instructions:
          "Тесты, вопросы и осторожность с данными это указания агенту.",
      },
      noBranches: "У всех веток строгость проекта.",
      branchScope: (exceptions: number) =>
        exceptions
          ? `для всех веток, кроме ${numbers.format(exceptions)}`
          : "для всех веток",
      asProject: (step: string) => `Как у проекта (${step})`,
      choose: "Выберите строгость",
      add: "Добавить",
      addLabel: "Ветка со своей строгостью",
      addHint:
        "Например, ветка тестового сервера. Действует на задачи, которые вливают в эту ветку.",
      noBranch: (branch: string) => `Ветки «${branch}» в проекте нет.`,
      noTypedBranch: (branch: string) =>
        `Ветки «${branch}» в проекте нет. Проверьте имя.`,
      gitSilent: (branch: string) =>
        `Git не ответил, ветку «${branch}» проверить не удалось. Строгость осталась прежней, попробуйте ещё раз.`,
      readFailed: "Не удалось прочитать строгость.",
      away: "Нет связи с ядром adehq. Здесь то, что прочитано последним.",
    },
    ci: {
      title: "CI",
      none: "CI не подключён",
      noneText: "Здесь будет последний прогон проверок основной ветки.",
      open: "Открыть CI",
      currentBranch: "Прогоны текущей ветки",
      empty: {
        loading: { title: "Загружаем прогоны", detail: "" },
        not_github: {
          title: "CI не подключён",
          detail: "Для GitHub Actions добавьте GitHub-репозиторий как origin.",
        },
        connect_github: {
          title: "Подключите GitHub",
          detail:
            "Установите GitHub CLI (gh) и выполните gh auth login --hostname github.com на компьютере с ядром adehq.",
        },
        unavailable: {
          title: "CI недоступен",
          detail: "Не удалось получить прогоны GitHub Actions.",
        },
        ready: {
          title: "Прогонов пока нет",
          detail:
            "GitHub Actions не вернул прогоны для основной и текущей веток.",
        },
      },
      status: {
        queued: "В очереди",
        running: "Идёт",
        passed: "Успешно",
        failed: "Ошибка",
        skipped: "Пропущен",
        cancelled: "Отменён",
        neutral: "Нейтральный",
        unknown: "Неизвестно",
      } satisfies Record<CiStatus, string>,
      stagesLabel: "Этапы прогона",
      jobsEmpty: "Список проверок пока пуст.",
      jobsUnavailable: "Сведения о проверках недоступны.",
      state: {
        queued: "в очереди",
        running: "идёт",
        passed: "успешно",
        failed: "ошибка",
        skipped: "пропущен",
        cancelled: "отменён",
        neutral: "нейтральный",
        unknown: "неизвестно",
      } satisfies Record<CiStatus, string>,
      step: (stage: string, step: number, total: number) =>
        `${stage}, шаг ${numbers.format(step)} из ${numbers.format(total)}`,
      failedAt: (stage: string) => `упал на ${stage}`,
      duration: (seconds: number) => {
        const minutes = Math.floor(seconds / 60);
        const remainder = seconds % 60;
        return minutes
          ? `${numbers.format(minutes)} мин ${String(remainder).padStart(2, "0")} с`
          : `${numbers.format(remainder)} с`;
      },
      noErrors: "0 ошибок",
      notRun: "не запускалась",
      packages: (count: number) =>
        counted(count, {
          one: "пакет",
          few: "пакета",
          many: "пакетов",
          other: "пакета",
        }),
      failedTests: (count: number, total: number) =>
        `${numbers.format(count)} упали из ${numbers.format(total)}`,
      took: (duration: string) => `за ${duration}`,
      moreLive: (count: number) =>
        `ещё ${counted(count, { one: "идёт", few: "идут", many: "идут", other: "идут" })}`,
      manual: "запущен вручную",
      old: "старый, не учитывается",
      more: (count: number) => `ещё ${numbers.format(count)}`,
      sameState: (count: number) =>
        `ещё ${counted(count, { one: "прогон", few: "прогона", many: "прогонов", other: "прогона" })} в этом состоянии`,
      liveTitle: "Идут сейчас",
      allRuns: "Все прогоны",
    },
    limits: {
      title: "Лимиты проекта",
      periods: { fiveHour: "5 ч", week: "неделя", month: "месяц" },
      projectAccounts: "Аккаунты проекта",
      readingPlan: "Читаем аккаунты проекта…",
      planReadFailed: "Не удалось прочитать аккаунты проекта.",
      defaultAccount:
        "Если для роли аккаунт не выбран, adehq берёт аккаунт по умолчанию для каждой программы. При запуске можно выбрать другой.",
      newAgentDefault: "Новый агент берёт аккаунт по умолчанию.",
      defaultAccountMark: "По умолчанию",
      outsidePlan: "Не из аккаунтов проекта",
      workingNow: "Работают сейчас",
      otherAccounts: "Другие аккаунты",
      working: (names: string, count: number) =>
        `${count === 1 ? "Работает" : "Работают"}: ${names}`,
      leftLabel: "осталось",
      noProjectUsage: "Проект не работал на нём за последние 30 дней",
      noGroupUsage: "Проект не работал на этих аккаунтах за последние 30 дней",
      agentReports: "Новые числа появятся, когда агент сообщит лимиты.",
      none: "Аккаунтов нет",
      noneText: "Подключите аккаунт или добавьте его в настройках проекта.",
      reset: (time: string) => `сброс ${time}`,
      goesOn: (role: string, from: string, to: string) =>
        `${role}: лимит на «${from}» исчерпан, работа продолжается на «${to}»`,
    },
    deploy: {
      title: "Деплой",
      qualifier: "(сервер)",
      text: "Версия и время последнего деплоя появятся, когда adehq начнёт деплоить.",
      hide: "Скрыть блок",
      hideLabel: "Скрыть блок «Деплой»",
      hidden: "Блок «Деплой» скрыт. Вернуть его можно на вкладке «Настройки».",
    },
    worktree: {
      title: "Worktree",
      all: (count: number) => `Все ${numbers.format(count)}`,
      main: "Основной",
      noBranch: "без ветки",
      changes: (count: number) =>
        count === 0
          ? "без изменений"
          : counted(count, {
              one: "изменение",
              few: "изменения",
              many: "изменений",
              other: "изменения",
            }),
    },
    load: {
      title: "Нагрузка",
      qualifier: "(ПК)",
      cpu: "CPU",
      ram: "RAM",
      gpu: "GPU",
      disk: "На диске свободно",
      average: "Нагрузка за минуту",
      sampling: "Собираем показатели нагрузки.",
      unsupported: "Нагрузка пока доступна только на Linux и macOS.",
      unavailable: "Не удалось прочитать нагрузку на компьютере.",
      pendingCpu: "Измеряем",
      project: "(проект)",
      machine: "Нагрузка ПК",
      machineBrief: "ПК",
      projects: "Проекты",
      noTerminals: "В проекте нет запущенных терминалов.",
      terminal: "Терминал",
      attributionUnavailable: "Не удалось прочитать нагрузку процессов.",
      unassigned: "Терминалы adehq без проекта",
      adehq: "adehq",
      other: "Остальные процессы",
      close: "Закрыть",
      processCpu: (hundredths: number) =>
        percentOf(hundredths / 100, {
          minimumFractionDigits: 2,
          maximumFractionDigits: 2,
        }),
      processRam: (bytes: number) =>
        `${numbers.format(Math.round(bytes / 1024 ** 2))} МиБ`,
      averageValue: (value: number) => averageLoad.format(value),
      noGpu: "нет",
      noDataText: "adehq пока не читает нагрузку на компьютер.",
      ramValue: (used: number, total: number) =>
        `${gigabytes.format(used)} / ${gigabytes.format(total)} ГБ`,
      capacityValue: (bytes: number, totalBytes: number) =>
        `${gibibytes(bytes)} / ${gibibytes(totalBytes)} ГиБ`,
      machineMeasurements: {
        cpu: "Процессор",
        ram: "ОЗУ",
        disk: "Диск с проектами",
        occupied: (value: string) => `Занято ${value}`,
        capacity: (used: number, total: number) =>
          `Занято ${gibibytes(used)} из ${gibibytes(total)} ГиБ`,
        free: (bytes: number) => `Свободно ${gibibytes(bytes)} ГиБ`,
        cpuColumn: "Процессор, %",
        ramColumn: "ОЗУ, ГиБ",
        breakdown: "Нагрузка по проектам",
        itemColumn: "Проекты и процессы",
        rest: "Система и остальное",
        total: "Всего занято",
        idle: (count: number) =>
          `Проекты без нагрузки (${numbers.format(count)})`,
        approximate: "ОЗУ по проектам и процессам показана приблизительно.",
        cpuAmount: (hundredths: number) =>
          hundredths > 0 && hundredths < 100
            ? "<1"
            : numbers.format(Math.round(hundredths / 100)),
        ramAmount: (tenths: number) => numbers.format(tenths / 10),
      },
    },
    spend: {
      title: "Расход",
      period: "за 7 дней",
      modelShare: "Модель / доля",
      moreModels: (count: number) => `ещё ${numbers.format(count)}`,
      apiPrices: "По ценам API",
      priceHelp:
        "Столько стоила бы эта работа по ценам API. Это не счёт: подписка оплачивается отдельно.",
      unpriced: (share: string) => `Без цены ${share} токенов.`,
      details: "Подробнее",
      total: "Всего",
      cacheNote: "В общем числе токенов чтение кэша не учитывается.",
      tokens: (count: number) =>
        count < 1000
          ? counted(count, {
              one: "токен",
              few: "токена",
              many: "токенов",
              other: "токена",
            })
          : `${compact.format(count)} токенов`,
    },
    code: {
      title: "Код проекта",
      path: "Папка",
      branch: "Основная ветка",
      worktrees: "Worktree рядом с проектом",
      later: "Просмотр файлов и изменений появится позже.",
    },
    worktreeTab: {
      title: "Worktree проекта",
      text: "Основная копия и worktree рядом с проектом, с изменениями в каждом.",
      ahead: (count: number) => `впереди на ${numbers.format(count)}`,
      behind: (count: number) => `позади на ${numbers.format(count)}`,
      external: "вне папки проектов",
    },
    ciTab: {
      title: "Прогоны CI",
      latest: "Состояние ветки",
      history: "Прогоны основной ветки",
      duration: (value: string | null) => value ?? "идёт",
    },
    settings: {
      title: "Настройки проекта",
      name: "Название",
      key: "Ключ папки",
      path: "Папка",
      branch: "Основная ветка",
      overview: "Обзор",
      showDeploy: "Показывать деплой на обзоре",
      showDeployHint: "Блок виден, только когда у проекта настроен деплой.",
      layout: "Расположение блоков",
      resetLayout: "Сбросить расположение",
      unsavedOffline: `Нет связи с ${appName}. Несохранённые изменения остались здесь, сохранить их можно будет, когда она вернётся.`,
      resetLayoutHint:
        "Порядок, размер и видимость блоков обзора станут как по умолчанию.",
      layoutReset: "Расположение блоков обзора сброшено.",
      /** core-ipc 24.1: the terminal history of the project's terminals. */
      terminals: "Терминалы",
      historyHint: (fallback: number, most: number) =>
        `По умолчанию ${numbers.format(fallback)}, не больше ${numbers.format(most)}: ядро хранит историю каждого терминала в памяти. Новое значение действует для терминалов, открытых после изменения.`,
      historySave: "Сохранить",
      historySaved: "Длина истории терминала сохранена.",
      historyLines: (lines: number) => numbers.format(lines),
      historyOwnerOnly: "Изменить её можно только на компьютере с adehq.",
      remove: "Убрать проект из adehq",
      removeTitle: "Проект в adehq",
      removeHint:
        "Проект пропадёт из списка adehq. Папка, ветки и worktree на диске останутся.",
      removeSandboxHint:
        "Роли остановятся, а папка песочницы удалится вместе с рабочими копиями.",
      merge: {
        title: "Слияние",
        intro:
          "Что нужно задаче, чтобы лид её влил. Меняете только вы; правило действует со следующей проверки.",
        saved: "Правила слияния сохранены.",
        save: "Сохранить",
        review: "Кто проверяет",
        independence: {
          vendor: "Модель другого поставщика",
          role: "Другая роль",
          none: "Ревью не обязательно",
        } satisfies Record<Independence, string>,
        reviewHint: {
          vendor:
            "Ревьюер не писал задачу, и его модель от другого поставщика.",
          role: "Ревьюер не писал задачу; поставщик модели не важен.",
          none: "Лид может влить задачу без независимого ревью.",
        } satisfies Record<Independence, string>,
        rounds: "Кругов ревью",
        roundsHint: "Независимых ревью за одно открытие задачи.",
        roundsValue: (count: number) =>
          counted(count, {
            one: "круг",
            few: "круга",
            many: "кругов",
            other: "круга",
          }),
        checks: "Какие проверки нужны",
        ci: {
          required: "Только названные",
          all: "Все проверки коммита",
          none: "Не нужны",
        } satisfies Record<MergePolicy["ci"]["mode"], string>,
        ciHint: {
          required: "Должны пройти проверки с этими названиями.",
          all: "Должны пройти все проверки, что запустились на коммите.",
          none: "Задачу вливают без проверок CI.",
        } satisfies Record<MergePolicy["ci"]["mode"], string>,
        checkNames: "Названия проверок",
        checkNamesHint: "Через запятую, как их называет GitHub: gate, quick.",
        target: "Целевая ветка",
        targetHint: "Куда вливают задачи проекта.",
      },
    },
  },
  localModels: {
    simpleEngines: "Простые движки",
    engines: {
      title: "Движки",
      intro: "Программы, которые запускают модели на этом компьютере.",
      devices: "Видеокарты",
      noDevices: "Видеокарты не найдены",
      device: (name: string, memory: string) => `${name} · ${memory}`,
      cards: (count: number, name: string) => `${count} × ${name}`,
      unified: "Память общая с системой",
      names: {
        strata: "Strata",
        vllm: "vLLM",
        llama_server: "llama-server",
        ollama: "Ollama",
      },
      platforms: {
        "linux-x86_64": "Linux x86-64",
        "linux-arm64": "Linux ARM64",
        "macos-arm64": "macOS на Apple Silicon",
        "windows-x86_64": "Windows x86-64",
      },
      backends: {
        cpu: "CPU",
        cuda13: "CUDA 13",
        hip: "HIP",
        metal: "Metal",
        rocm: "ROCm",
        vulkan: "Vulkan",
      },
      install: {
        not_installed: "Не установлен",
        installing: "Устанавливается…",
        staged: "Новая версия готова к запуску",
        installed: "Установлен",
      },
      process: {
        stopped: "Остановлен",
        running: "Работает",
        crashed: "Неожиданно завершил работу",
        failed: "Не запустился",
      },
      transitions: {
        starting: "Запуск…",
        stopping: "Остановка…",
        rolling_back: "Запуск предыдущей версии…",
      },
      version: (version: string) => `Версия ${version}`,
      model: (model: string) => `Модель ${model}`,
      cpuFallback: "Можно запустить на процессоре",
      noCpuFallback: "Только на видеокарте",
      cpuOnly: "Только на процессоре",
      gpu: {
        none: "Без видеокарты",
        verification_pending: "На этой карте ещё не проверяли",
        verified: "Проверен на видеокарте",
      },
      refusals: {
        no_adapter: "adehq пока не запускает этот движок",
        unsupported_system: "Для этой системы сборки нет",
        no_package: "Проверенного пакета этой сборки пока нет",
        incompatible_glibc:
          "Версия glibc на этом компьютере не подходит пакету",
        amdgpu_unavailable: "Драйвер amdgpu не загружен",
        kfd_access: "Нет доступа к видеокарте: /dev/kfd",
        render_node_access: "Нет доступа к видеокарте: /dev/dri",
      },
      placementRefusals: {
        unknown_device: "Выбранной видеокарты сейчас нет",
        backend_unsupported: "Выбранные видеокарты не подходят этой сборке",
        tensor_parallel_unsupported:
          "Этот движок не делит модель между видеокартами",
        device_count: "Число видеокарт не совпадает с числом частей модели",
        no_cpu_path: "У этой сборки нет режима процессора",
        shards: "Модель нельзя разделить на столько частей",
      },
      onCpu: "процессор",
      tensorParallel: (count: number) => `частей модели: ${count}`,
      requested: (placement: string) => `Выбрано: ${placement}`,
      effective: (placement: string) => `Сейчас: ${placement}`,
      placement: (placement: string) => `Устройство: ${placement}`,
      modelLabel: "Модель",
      noModelOnDisk: "Моделей для этого движка на диске пока нет.",
      updateFailed: "Новая версия не запустилась",
      retryUpdate: "Попробовать новую версию",
      readyToStart: "Готов к запуску",
      updateNotStarted: "Новая версия не запустилась.",
      previousRunning: (version: string) =>
        `Снова работает предыдущая версия ${version}.`,
      pendingReadinessFailed:
        "Движок не запустился на этой карте. Освободите её память и повторите или попробуйте другой движок.",
      install_accelerated: "Установить",
      install_cpu: "Установить для процессора",
      cancel: "Отменить установку",
      run_accelerated: "Запустить на видеокарте",
      run_cpu: "Запустить на процессоре",
      stop: "Остановить",
      phases: {
        downloading: "Скачивание…",
        verifying: "Проверка загрузки…",
        extracting: "Распаковка…",
        cancelling: "Отмена установки…",
        publishing: "Сохранение установки…",
        installed: "Установка завершена",
        cancelled: "Установка отменена",
        failed: "Не удалось установить движок",
      },
      failures: {
        unqualified: "Для этой системы нет проверенного пакета.",
        invalid_pin: "Данные проверенного пакета неверны.",
        busy: "Движок занят. Повторите после завершения операции.",
        storage: "Не удалось прочитать или записать файлы движка.",
        download:
          "Не удалось скачать пакет. Проверьте подключение и повторите установку.",
        cancelled: "Установка отменена.",
        digest_mismatch:
          "Контрольная сумма пакета не совпала. Движок не установлен.",
        invalid_archive: "Не удалось распаковать проверенный пакет.",
        package_missing: "Выбранная версия движка отсутствует.",
        process: "Не удалось запустить или остановить движок.",
        readiness: "Движок завершил работу или не прошёл проверку запуска.",
        recovery_required:
          "Не удалось проверить, что прежний процесс движка остановлен. Перезагрузите компьютер и повторите попытку.",
      },
      diskShortage: (need: string, available: string) =>
        `Для установки нужно ${need} свободного места. На диске доступно ${available}.`,
      /** A card without a name in `devices`: the sentence already says «на видеокарте» (local-engines.md 11.6). */
      card: (id: string) => id,
      gpuMemoryShortage: (memory: {
        card: string;
        required: string;
        available: string;
        total: string;
        estimate: boolean;
        aboveTotal: boolean;
      }) =>
        `Не удалось запустить: на видеокарте ${memory.card} должно быть свободно ${memory.estimate ? "около " : ""}${memory.required} вместе с запасом, а свободно ${memory.available} из ${memory.total}. ${memory.aboveTotal ? "Выберите модель поменьше." : "Закройте программы, которые её занимают, или выберите модель поменьше."}`,
      gpuMemoryUnknown: (card: string) =>
        `Не удалось узнать, сколько памяти свободно на видеокарте ${card}, поэтому модель на ней не запускается.`,
    },
    runtimeName: "Ollama",
    external: "Внешняя Ollama",
    llama: {
      title: "llama-server",
      missing: "Можно установить",
      ready: "Движок установлен",
      running: "Модель запущена",
      crashed: "llama-server неожиданно завершил работу",
      failed: "Операция с движком завершилась ошибкой",
      install: (size: string) => `Установить llama-server · ${size}`,
      retryInstall: "Повторить установку",
      installToRun: "Установите llama-server для запуска",
      start: "Запустить модель",
      restart: "Перезапустить модель",
      stop: "Остановить модель",
      stopRow: "Остановить",
      localAddress: "Локальный адрес",
      placementUnknown: "Размещение неизвестно",
      freeDisk: (size: string) => `Свободно на диске для моделей · ${size}`,
      installingEngine: "Скачивание движка…",
      downloadingModel: "Скачивание модели…",
      enginePart: "Движок",
      modelPart: "Модель",
      partStatus: (part: string, status: string) => `${part}: ${status}`,
      modelNext: (size: string) => `Затем модель: ${size}`,
      downloadTotal: (size: string) => `Всего: ${size}`,
      engineDownloadError:
        "Файл движка скачался с ошибкой. Движок не установлен.",
      modelDownloadError:
        "Файл модели скачался с ошибкой. Модель не установлена.",
      confirmDownload: (model: string) => `Скачать ${model}?`,
      vramConsequence:
        "Для этой модели не хватит видеопамяти. Она может работать медленно на процессоре или не запуститься.",
      downloadAnyway: (size: string) => `Всё равно скачать ${size}`,
      unavailable: "Скачивание для llama-server недоступно на этом компьютере",
      transitions: {
        starting: "Запуск модели…",
        stopping: "Остановка модели…",
        rolling_back: "Запуск предыдущей версии движка…",
      },
      installPhases: {
        downloading: "Скачивание llama-server…",
        verifying: "Проверка загрузки…",
        extracting: "Распаковка llama-server…",
        cancelling: "Отмена установки…",
        publishing: "Сохранение установки…",
        cancelled: "Установка отменена",
        failed: "Не удалось установить движок",
      },
      failures: {
        unqualified: "llama-server недоступен на этой платформе.",
        invalid_pin: "Некорректные данные проверенной загрузки.",
        busy: "llama-server занят. Повторите попытку после завершения операции.",
        storage:
          "adehq не удалось прочитать или записать данные в хранилище пакетов.",
        download:
          "Не удалось скачать файлы. Проверьте соединение и повторите попытку.",
        cancelled: "Скачивание отменено.",
        invalid_archive: "adehq не удалось распаковать проверенный пакет.",
        package_missing: "Выбранная версия движка или веса модели отсутствуют.",
        process: "Не удалось запустить или остановить llama-server.",
        readiness:
          "llama-server завершил работу или не прошёл проверку запуска.",
        recovery_required:
          "adehq не удалось проверить, что предыдущий процесс llama-server остановлен. Перезагрузите компьютер и повторите попытку.",
      },
    },
    managed: {
      title: "Ollama под управлением adehq",
      missing: "Доступна для установки",
      ready: "Готова к запуску",
      running: "Запущена",
      crashed: "Ollama неожиданно завершилась",
      starting: "Запускаем Ollama… В первый раз это может занять минуту",
      stopping: "Останавливаем Ollama…",
      rolling_back: "Запускаем предыдущую версию…",
      install: (size: string) => `Установить Ollama · ${size}`,
      start: "Запустить Ollama",
      restart: "Перезапустить Ollama",
      activate: "Запустить новую версию",
      stop: "Остановить Ollama",
      rollback: "Вернуть предыдущую версию",
      updateReady: (version: string) => `Версия ${version} готова к запуску.`,
      updateFailed: (version: string) => `Версия ${version} не запустилась.`,
      updateRestored: (version: string) =>
        `Новая версия не запустилась. Снова работает предыдущая версия ${version}.`,
      storage: "Хранилище и удаление Ollama",
      removeHint:
        "Чтобы удалить Ollama под управлением adehq вместе с моделями, остановите её и удалите эту папку на компьютере с adehq.",
      phases: {
        downloading: "Скачиваем Ollama…",
        verifying: "Проверяем скачанный пакет…",
        extracting: "Распаковываем Ollama…",
        cancelling: "Отменяем установку…",
        publishing: "Сохраняем установку…",
        cancelled: "Установка отменена",
        failed: "Не удалось установить Ollama",
      },
      failures: {
        unqualified: "Для этой платформы нет пакета Ollama.",
        invalid_pin: "Данные пакета Ollama неверны.",
        busy: "Ollama занята. Остановите её перед установкой.",
        storage:
          "adehq не удалось прочитать или записать файлы установки Ollama.",
        download:
          "Не удалось скачать пакет Ollama. Проверьте подключение и повторите загрузку.",
        cancelled: "Установка отменена.",
        digest_mismatch:
          "Контрольная сумма пакета не совпала. Нажмите «Установить Ollama», чтобы скачать его заново.",
        invalid_archive:
          "adehq не удалось распаковать проверенный пакет Ollama.",
        package_missing: "Выбранная версия Ollama отсутствует.",
        process: "Не удалось запустить или остановить Ollama.",
        readiness: "Ollama завершилась или не прошла проверку запуска.",
        recovery_required:
          "adehq не удалось подтвердить, что прежний процесс Ollama остановился. Перезагрузите компьютер и попробуйте снова.",
      },
      diskShortage: (need: string, available: string) =>
        `Для установки нужно ${need} свободного места. На диске доступно ${available}.`,
    },
    demo: "Откройте adehq на компьютере, чтобы проверить, есть ли там Ollama.",
    offline: "Ждём подключения к ядру adehq.",
    unchecked: "Проверяем Ollama…",
    unavailable: "Ollama не запущена",
    install:
      "Установите или запустите Ollama на компьютере с adehq и проверьте ещё раз.",
    linuxGuide: "Ollama для Linux",
    available: "Можно подключиться",
    connected: "Подключено",
    error: "Не удалось подключиться к Ollama",
    connect: "Подключить",
    disconnect: "Не использовать в adehq",
    refresh: "Проверить снова",
    installed: "Установленные модели",
    empty: "Локальных моделей пока нет. Выберите модель из каталога.",
    catalogue: "Каталог моделей",
    reviewedEngine: (engine: string) => `Движок: ${engine}`,
    reviewedFit: {
      unknown: "Совместимость с этим компьютером неизвестна",
      fits: "Подходит этому компьютеру",
      tight: "Впритык",
      insufficient: "Не хватит видеопамяти",
    },
    gpuMemory: (card: number, free: string, total: string) =>
      `GPU ${card} · свободно ${free} из ${total}`,
    fitAlternative: "или",
    catalogueMore: (count: number) => `Показать все модели (${count})`,
    catalogueFewer: "Свернуть каталог",
    catalogueExcluded: "Не включены из-за лицензии",
    ollamaCatalogue: "Библиотека Ollama",
    variantSize: (size: string) => `${size} весов`,
    maxContext: (tokens: string) => `Контекст модели до ${tokens} токенов`,
    fitContext: (tokens: string) => `Оценка запуска при ${tokens} токенах`,
    fitEstimate:
      "Оценки рассчитаны на один запрос. Фактический расход памяти зависит от движка и настроек.",
    fitOrder:
      "Первыми идут модели, которые помещаются в память этого компьютера.",
    recommended: "Рекомендуем для этого компьютера",
    oneGpu: (memory: string) => `Нужна 1 видеокарта с ${memory}`,
    severalGpus: (cards: number, memory: string) =>
      `Нужны ${counted(cards, {
        one: "видеокарта",
        few: "видеокарты",
        many: "видеокарт",
        other: "видеокарты",
      })} по ${memory}`,
    needsRam: (memory: string) => `Нужно ${memory} ОЗУ`,
    needsUnified: (memory: string) => `Нужно ${memory} объединённой памяти`,
    serverRam: (memory: string) => `Серверный класс · ${memory} ОЗУ`,
    gpuSplit: (card: number, percent: number) =>
      `GPU ${card} ${percentOf(percent)}`,
    modelCard: "Карточка издателя",
    pinnedFiles: "Закреплённые файлы весов",
    optionalFiles: (size: string) => `Дополнительные веса · ${size}`,
    catalogueInstalled: "Установлена",
    download: "Скачать",
    context: "Контекст",
    memoryUnknown: "неизвестно",
    availableRam: (value: string) => `Свободно ОЗУ · ${value}`,
    availableVram: (value: string) => `Свободно видеопамяти · ${value}`,
    memoryHint:
      "Оценка для контекста в 4 096 токенов. ОЗУ и видеопамять учитываются по отдельности.",
    memoryNeed: (ram: string, vram: string) =>
      `Около ${ram} ОЗУ или ${vram} видеопамяти`,
    fit: {
      unknown: "Совместимость неизвестна",
      fits: "Подойдёт",
      tight: "Впритык",
      insufficient: "Не хватит памяти",
    },
    toolsNo: "Инструменты не умеет",
    toolsUnverified:
      "Умеет вызывать инструменты (по словам автора, мы не проверяли)",
    toolsVerified: "Умеет вызывать инструменты (проверено в adehq)",
    store: "Папка моделей Ollama",
    storeHint:
      "Укажите полный путь к папке моделей на компьютере с Ollama. Если Ollama в контейнере, укажите путь к тому на хосте. Стандартный установщик Linux использует /usr/share/ollama/.ollama/models.",
    try: "Попробовать",
    prompt: "Запрос",
    send: "Отправить запрос",
    delete: "Удалить",
    confirmDelete: "Удалить эту модель из Ollama?",
    cancel: "Отмена",
    retry: "Повторить загрузку",
    checking: "Проверяем место на диске и запускаем загрузку…",
    phases: {
      pull: "Загрузка",
      try: "Готовим ответ",
      delete: "Удаление",
      cancelling: "Отменяем…",
      cancelled: "Отменено",
      failed: "Не удалось выполнить",
      downloaded: "Модель скачана",
      generated: "Ответ готов",
      deleted: "Модель удалена",
    },
    problems: {
      runtime:
        "Ollama не выполнила запрос. Проверьте, что она запущена, и попробуйте снова.",
      deadline: "Ollama не ответила вовремя.",
      invalid_response: "Ollama вернула неполный или неподдерживаемый ответ.",
      store_unknown:
        "Не удалось проверить место в папке моделей Ollama. Укажите папку ниже и повторите загрузку.",
      model_missing: "Эта модель больше не установлена.",
      already_installed: "Эта модель уже установлена.",
      cloud_model: "Для пробного запроса нужны локальные веса модели.",
      catalogue_changed:
        "Ollama установила версию, которая отличается от проверенной в каталоге.",
      reply_limit: "Ответ достиг предельного размера для просмотра.",
    },
    diskShortage: (need: string, available: string) =>
      `Для загрузки нужно ${need} свободного места. На диске есть ${available}.`,
    storeUnreadable: (path: string) => `Нет прав на чтение ${path}.`,
    progress: (completed: string, total: string) => `${completed} из ${total}`,
  },
  usage: {
    loading: "Загружаем…",
    retry: "Повторить",
    problems: {
      unsupported: "Это устройство не получило доступ к лимитам и расходу.",
      older_core:
        "Запущенное ядро adehq не отдаёт лимиты и расход. Обновите или перезапустите его.",
      offline: "Нет связи с ядром adehq.",
      too_large: "Слишком много данных для одного ответа",
      not_found: "Такого проекта в adehq нет.",
      failed: "Не удалось получить эти данные от ядра adehq.",
    } satisfies Record<UsageProblem, string>,
    narrow: "выберите проект или период короче",
    partsLabel: "Что показать",
    parts: {
      spend: "Расход",
      models: "Рейтинг моделей",
      load: "Нагрузка",
    } satisfies Record<ResourcePart, string>,
    periodLabel: "Период",
    calendarMonth: "Месяц",
    monthName: (month: string) =>
      utcMonth.format(new Date(`${month}-01T00:00:00Z`)),
    matrix: {
      option: "Матрица",
      title: "Проекты × аккаунты",
      project: "Проект",
      total: "Итого",
      unavailable:
        "Эта версия ядра не возвращает разбивку по проектам и аккаунтам.",
      accounts: "Столбцы аккаунтов",
      previous: "Предыдущие аккаунты",
      next: "Следующие аккаунты",
      order: "Порядок аккаунтов",
      client: "По программам",
      api: "Сортировать: API-аккаунты первыми",
      emptyCell: "Нет записей",
      more: "Показать ещё проекты",
      scroll: "Таблица проектов и аккаунтов",
      scrollHint:
        "Прокрутите таблицу вправо, чтобы увидеть остальные аккаунты.",
      legend:
        "Учтённые токены и суммы по ценам API. Нажмите заголовок столбца, чтобы отсортировать проекты.",
    },
    local: {
      title: "Локальные модели",
      costNotCounted: "Стоимость не считается",
    },
    taskKindSpend: {
      title: "Виды задач",
      allTime: "Всё время",
      kind: "Вид задачи",
      tasks: "Задачи",
      empty: "Нет записей о расходе по задачам.",
      unavailable: "Эта версия ядра не возвращает расход по видам задач.",
      priceHint:
        "Суммы по ценам API недоступны: adehq хранит итоги по задачам без дат запросов.",
      scopeHint:
        "Расход вне назначений по задачам не учитывается, в том числе работа ПМ, лидов и постоянных ролей.",
    },
    monthCoverage: {
      launchHistory:
        "История запусков хранится 90 дней. Более ранние пропуски могут не попасть в счётчик.",
      outsideRetention: "Данные за этот месяц уже вышли из срока хранения.",
      retainedFrom: (start: string) =>
        `Данные хранятся с ${localHour.format(new Date(start))}.`,
      observed: (first: string, last: string) =>
        `Первая и последняя запись: ${localHour.formatRange(new Date(first), new Date(last))}.`,
      empty: "За этот месяц нет записей о расходе.",
    },
    periods: {
      "24h": "24 ч",
      "7d": "7 д",
      "30d": "30 д",
    } satisfies Record<Period, string>,
    byLabel: "Разбивка",
    by: {
      project: "По проектам",
      account: "По аккаунтам",
      model: "По моделям",
      role: "По ролям",
    } satisfies Record<Dimension, string>,
    scope: "Проект",
    allProjects: "Все проекты",
    list: (parts: readonly string[]) => parts.join(", "),
    moment: (time: string) => moment(time),
    limits: {
      screen: {
        now: "Сейчас",
        week: "Неделя, осталось",
        five_hour: "5 часов, осталось",
        absent: "нет",
        noData: "Нет данных",
        unknownLimit: "Лимит неизвестен",
        ready: "Готовы к работе",
        count: (ready: number, total: number) =>
          `${numbers.format(ready)} из ${numbers.format(total)}`,
        next: (account: string) => `Освободится «${account}»`,
        canWork: "Можно работать",
        low: "Мало",
        lowFor: (duration: string) => `Мало: хватит примерно на ${duration}`,
        almostUsedUp: "Почти кончился",
        usedUp: "Кончился",
        usedUpUntil: (time: string) => `Кончился до ${time}`,
        noStarts: "Новые агенты не запускаются",
        until: (time: string) => `До ${moment(time)}`,
        important: "Важные задачи здесь не запускаются",
        otherAccount: "adehq сначала выбирает другой аккаунт",
        otherModel: "adehq сначала выбирает другую модель",
        someModels: "На некоторых моделях новые агенты не запускаются",
        models: "Лимиты моделей",
        modelUnavailable: "Недоступна",
        modelUnavailableUntil: (time: string) => `Недоступна до ${time}`,
        forecast: "Прогноз",
        noDetails: "Дополнительных сведений нет",
      },
      accountsTitle: "Аккаунты",
      periodSpend: "Расход за период",
      liveForecast: "Лимиты сейчас и прогноз",
      currentWithMonth:
        "Лимиты и прогноз показаны на сейчас, период меняет только расход.",
      countedThroughAde: "В расходе учитывается только работа через adehq.",
      noRecordedSpend: "Записей о расходе за этот период нет",
      spendDetails: "Расход по моделям, ролям и видам задач",
      matrixTotalsNote:
        "В итог матрицы также может входить расход удалённых аккаунтов и расход без аккаунта.",
      observations: {
        codexCredits: "Кредиты Codex",
        fullResets: "Полные сбросы",
        resetExpiry: "Сбросы действуют до",
        unlimited: "без лимита",
        budget: "Бюджет:",
        noData: "нет данных",
        remaining: "Осталось",
        spent: "Потрачено",
        grantExpiry: "Кредиты действуют до",
        spendPace: "Расход в день",
        recorded: (time: string) => `Обновлено ${time}`,
      },
      budget: {
        balance: "Баланс у провайдера",
        cycle: "Расчётный период",
        balanceAndCycleUnavailable:
          "Провайдер не сообщает баланс и расчётный период.",
        unavailable: "недоступен (провайдер не сообщает)",
        noCaps: "Для этого аккаунта нет бюджетов по проектам.",
        informational: "Указанные бюджеты не останавливают работу.",
        cap: (amount: string, period: string) => `Бюджет ${amount} · ${period}`,
        period: {
          day: "последние 24 часа",
          week: "последние 7 дней",
          month: "последние 30 дней",
        },
      },
      forecast: {
        lasts_until_reset: "Хватит до сброса",
        runs_out_before_reset: "Исчерпается до сброса",
        not_enough_data: "Прогноз: мало данных",
        short: {
          lasts_until_reset: "Хватит до сброса",
          runs_out_before_reset: "Кончится раньше",
          not_enough_data: "Мало данных",
        },
        riskShort: (time: string | null) =>
          time ? `кончится ${at(time)}` : "кончится до сброса",
        pace: (rate: number, minutes: number) =>
          `${rate === 0 ? "расход почти не растёт" : `темп ${percentOf(rate, { maximumSignificantDigits: 3 })} в час`}, по замерам за ${numbers.format(minutes)} мин`,
        runsOutAt: (time: string, reset?: string | null) =>
          `Кончится ${at(time)}, раньше сброса${reset ? ` (${moment(reset)})` : ""}`,
        approximate: "Оценка по текущему темпу",
        variable: "Темп менялся, поэтому оценка приблизительная",
        reset: "Между замерами был сброс",
        gap: "Пропуск между замерами",
        discontinuity: "Показания изменились",
      },
      updated: (time: string) => `обновлено ${moment(time)}`,
      listLabel: "Лимиты аккаунтов",
      columns: {
        account: "Аккаунт",
        other: "Другие лимиты",
        read: "Прочитано",
        projects: "Проекты",
      },
      none: "Аккаунтов нет",
      noneText: "Лимиты появятся, когда в adehq будет аккаунт агента.",
      noneInProject: "У проекта нет аккаунтов.",
      more: (count: number) =>
        `Ещё ${counted(count, {
          one: "аккаунт",
          few: "аккаунта",
          many: "аккаунтов",
          other: "аккаунта",
        })}`,
      moreInProject: (count: number) =>
        `Ещё ${counted(count, {
          one: "аккаунт",
          few: "аккаунта",
          many: "аккаунтов",
          other: "аккаунта",
        })} проекта`,
      others: (count: number) => `Другие аккаунты · ${numbers.format(count)}`,
      othersTitle: "Другие аккаунты",
      stale: "устарело",
      reading: "читаю…",
      read: "Обновить",
      readLabel: (account: string) => `Обновить лимиты: ${account}`,
      renewalFailed: (time: string) =>
        `Не удаётся узнать лимит с ${moment(time)}`,
      renewalWorking: "Не спрашиваем, пока агент работает",
      renewalWhy: {
        claude_client_missing: "Установите Claude Code.",
        claude_auth_unverified: "Войдите снова в этот аккаунт в Claude Code.",
        claude_output_unrecognised:
          "Claude Code вернул лимиты в неизвестном формате. Обновите adehq или Claude Code.",
        claude_probe_failed: "Claude Code не ответил на запрос лимитов.",
        codex_no_windows:
          "Codex не вернул данные о лимитах. Проверьте вход в Codex.",
        agy_no_windows: "Проверьте установку agy и вход.",
        no_reading: "Программа не вернула данные о лимитах.",
      } as Partial<Record<Common_UsageNoneWhy, string>>,
      agyOpenForRefresh:
        "Лимитов нет. Проверьте установку agy и вход. Откройте аккаунт и нажмите «Обновить».",
      readFailed: "Не удалось прочитать лимиты этого аккаунта.",
      qwenOpen: "Открыть окно Qwen",
      qwenTitle: (account: string) => `Qwen: ${account}`,
      qwenHint:
        "Войдите в аккаунт и оставьте окно открытым, чтобы обновлялись лимиты.",
      qwenRetry: "Откройте окно Qwen, чтобы повторить чтение.",
      qwenPhone:
        "Откройте окно Qwen в adehq на компьютере, войдите и оставьте его открытым, чтобы обновлялись лимиты.",
      qwenBackground:
        "После входа окно уйдёт на выделенный рабочий стол Qwen или будет скрыто. Оно вернётся, если нужно войти снова.",
      qwenOpenFailed: "Не удалось открыть окно Qwen. Попробуйте ещё раз.",
      qwenMac: "Для окна Qwen нужна macOS 14 или новее.",
      /** Beside «Обновить» that can bring nothing. */
      readBar: {
        quota_only: "Qwen Code не отдаёт лимит по запросу",
        home: "Папка аккаунта недоступна",
        signed_out: "Сначала войдите в этот аккаунт",
        probe_blocked: "Сначала запустите сессию на этом аккаунте",
        probe_not_eligible: "Сначала запустите сессию на этом аккаунте",
        claude_platform_unsupported: "Чтение без сессии недоступно в Windows",
      },
      source: (name: string) => `Источник: ${name}`,
      sources: {
        claude_statusline: "строка состояния Claude Code",
        claude_usage_command: "команда /usage Claude Code",
        claude_usage_control: "запрос лимитов Claude Code",
        codex_app_server: "Codex",
        agy_usage: "agy usage",
        qwen_quota_error: "ошибка квоты Qwen Code",
        qwen_console: "консоль Qwen",
        open_code2_console: "OpenCode Console",
      } satisfies Record<Common_AccountLimitSource, string>,
      /** The sources in the accusative, after «через». */
      through: {
        claude_statusline: "строку состояния Claude Code",
        claude_usage_command: "команду /usage Claude Code",
        claude_usage_control: "запрос лимитов Claude Code",
        codex_app_server: "Codex",
        agy_usage: "agy usage",
        qwen_quota_error: "ошибку квоты Qwen Code",
        qwen_console: "консоль Qwen",
        open_code2_console: "OpenCode Console",
      } satisfies Record<Common_AccountLimitSource, string>,
      readAt: (time: string) => `Прочитано ${moment(time)}`,
      noNewData: (time: string) =>
        `Прочитано ${moment(time)}, новых данных нет`,
      empty: (time: string, source: string) =>
        `Проверка ${moment(time)} через ${source}: лимиты не получены`,
      emptyDetail:
        "adehq не хранит, почему: чтение не удалось, ответ вне допустимых пределов или в нём не было лимитов",
      why: {
        signed_out: "Аккаунт не вошёл: лимиты появятся после входа",
        quota_only: "Qwen Code сообщает лимит, только когда квота исчерпана",
        probe_blocked:
          "Проверка приостановлена. Запустите сессию или обновите Claude Code.",
        probe_not_eligible:
          "Без запущенной сессии лимитов нет. Запустите сессию.",
        claude_platform_unsupported:
          "В Windows adehq пока не может прочитать лимиты Claude Code без сессии. Для чтения без сессии используйте adehq на Linux или macOS.",
        claude_client_missing: "Установите Claude Code и нажмите «Обновить».",
        claude_version_unsupported:
          "Обновите Claude Code до 2.1.318 или новее.",
        claude_auth_unverified:
          "Войдите снова в этот аккаунт в Claude Code и нажмите «Обновить».",
        claude_plan_unsupported:
          "Claude Code не показывает лимиты для этого тарифа. Менять тариф не нужно.",
        claude_output_unrecognised:
          "Claude Code вернул лимиты в неизвестном формате. Обновите adehq или Claude Code и нажмите «Обновить».",
        claude_probe_failed:
          "Не удалось прочитать лимиты Claude Code. Подождите и нажмите «Обновить».",
        claude_no_answer: "Новых данных нет: Claude Code ещё не ответил",
        claude_model_call:
          "Проверка остановлена после попытки вызова модели. Запустите сессию на этом аккаунте или обновите Claude Code.",
        claude_capture_incomplete:
          "Claude Code вернул неполный ответ. Запустите сессию на этом аккаунте или обновите Claude Code.",
        codex_no_windows:
          "Codex не вернул данные о лимитах. Проверьте вход в Codex и нажмите «Обновить».",
        agy_no_windows:
          "Лимитов нет. Проверьте установку agy и вход. Нажмите «Обновить».",
        no_reading: "Ожидается первое чтение лимитов",
        qwen_console_closed: "Окно Qwen закрыто",
        qwen_console_loading: "Загружается окно Qwen",
        qwen_console_sign_in: "Войдите в Qwen",
        qwen_console_unavailable: "Лимит Qwen не прочитан",
        opencode_no_windows: "OpenCode не сообщает лимиты этого аккаунта.",
      } satisfies Record<Common_UsageNoneWhy, string>,
      home: {
        missing: "Папки аккаунта нет: лимиты не читаются",
        not_a_directory: "Вместо папки аккаунта файл: лимиты не читаются",
        changed: "Папку аккаунта заменили: лимиты не читаются",
      } satisfies Record<
        NonNullable<Common_UsageLimitsAccount["home"]>,
        string
      >,
      openAccount: "Открыть в «Аккаунтах»",
      agyChecked: (time: string) =>
        `Проверка ${moment(time)} через agy usage: лимиты не получены`,
      agyDetail:
        "Antigravity не найден или устарел, папка аккаунта не подходит, запуск не удался или отчёт неполный. adehq не может определить причину точнее.",
      openCode: {
        waiting: "Лимиты появятся после запуска агента",
        awaitingLimits: "Пока нет данных о лимитах OpenCode.",
        noWindowsDetail:
          "Так бывает, если оплата идёт с баланса, модель бесплатная или вход выполнен у другого провайдера.",
        unread: "Не удалось прочитать лимиты OpenCode",
      },
      incomplete: "Прочитаны не все лимиты",
      classes: { five_hour: "5 ч", week: "Неделя" },
      /** The model groups Antigravity limits together, by its own names. */
      groups: {
        "Gemini Models": "Gemini",
        "Claude and GPT models": "Claude и GPT",
      } as Partial<Record<string, string>>,
      names: {
        quota: "Квота",
        spend_limit: "Лимит расходов",
        month: "Месяц",
        other: "Другой лимит",
      },
      /** In place of `names.other`, where several have no known length. */
      otherLimit: (place: number) => `Другой лимит ${place}`,
      /** Beside the length, where another window is as long. */
      mainLimit: "общий лимит",
      separateLimit: (place: number | null) =>
        place === null ? "отдельный лимит" : `отдельный лимит ${place}`,
      resets: (time: string) => `сброс ${moment(time)}`,
      notLater: (time: string) => `сброс не позже ${moment(time)}`,
      wasReset: (time: string) => `лимит сброшен ${at(time)}, новых данных нет`,
      ended: (time: string) =>
        `лимит сброшен не позже ${moment(time)}, новых данных нет`,
      reached: "исчерпан",
      quotaReached: "Квота исчерпана",
      resetUnknown: "время сброса неизвестно",
      noPercent: "процент не сообщается",
      noWindow: "такого лимита нет",
      note: "Лимит считает всё, что потратил аккаунт, в том числе вне adehq.",
      moreProjects: (count: number) => `Ещё ${numbers.format(count)}`,
      relations: {
        allowed: "в списке проекта",
        bound: "работает сейчас",
        saved: "сохранён у роли или выбран по умолчанию",
        used: "расход за 30\u00a0д",
      },
      ceiling: (limit: string, state: string) =>
        `Потолок adehq ${limit}: ${state}`,
      ceilingZero: `Потолок adehq ${percentOf(0)}: роли на этом аккаунте не запускаются`,
      share: (limit: string, state: string) =>
        `Предел проекта ${limit}: ${state}`,
      shareReached: (limit: string, state: string) =>
        `Предел проекта ${limit} исчерпан: ${state}`,
      shareReset: "лимит сброшен, новых данных нет",
      shareZero: `Предел проекта ${percentOf(0)}: роли проекта на этом аккаунте не запускаются`,
      /** Under the projects, where one of them has a limit. */
      shareNote:
        "Расход аккаунта делится между проектами по записям adehq. Если за этот период записей нет, каждому проекту засчитан весь расход.",
      windowReached: "лимит исчерпан",
      quotaReachedCeiling: "квота исчерпана, время сброса неизвестно",
      noCurrentWindow: "лимиты сброшены, новых данных нет",
      unknown: "нет данных",
      qwenShare:
        "расход проекта не посчитать: у квоты Qwen Code неизвестно начало периода",
      pace: {
        slowed: "Замедлен",
        room: (percent: string) => `Новым агентам осталось ${percent}`,
        noRoom: "Новым агентам места нет",
        here: "здесь",
        onTheseModels: "на этих моделях",
        until: (time: string | null) =>
          time ? `до ${moment(time)}` : "до сброса лимита",
        no_room: (window: string, left: string, until: string, place: string) =>
          `${window}: ${left}. Новые агенты ${place} не запускаются ${until}.`,
        reserve_reached: (
          window: string,
          left: string,
          until: string,
          place: string,
        ) =>
          `${window}: ${left}, вы оставили этот остаток в запасе. Новые агенты ${place} не запускаются ${until}.`,
        new_worker_room: (
          window: string,
          left: string,
          until: string,
          place: string,
        ) =>
          `${window}: ${left}, остаток оставлен начатой работе. Новые агенты ${place} не запускаются ${until}.`,
        high_risk_margin: (
          window: string,
          left: string,
          until: string,
          place: string,
        ) =>
          `${window}: ${left}. Важные задачи ${place} не начинаются ${until}: лимита может не хватить, чтобы их закончить.`,
        claude_week_spare: (left: string, until: string) =>
          `Неделя: ${left}. Если на другом аккаунте Claude осталось больше ${percentOf(50)}, новые агенты ${until} сначала берут его.`,
        weekly_pace: (end: string, reset: string) =>
          `При таком расходе недельный лимит кончится примерно ${at(end)}, раньше сброса ${moment(reset)}. Новые агенты сначала берут другую подходящую модель, если она есть.`,
      },
      until: (time: string) => `до ${moment(time)}`,
    },
    spend: {
      listLabel: "Расход токенов",
      amount: (count: number) =>
        count < 1000 ? numbers.format(count) : compact.format(count),
      noCache: "без чтения кэша",
      cacheNote:
        "Без чтения кэша: это повторное чтение уже отправленного контекста.",
      kinds: {
        input: "Вход",
        cache_write: "Запись в кэш",
        cache_read: "Чтение кэша",
        output: "Выход",
      },
      columns: {
        name: "Имя",
        tokens: "Токены",
        price: "≈ по ценам API",
        sessions: "Сессии",
      },
      sessions: (count: number) =>
        counted(count, {
          one: "сессия",
          few: "сессии",
          many: "сессий",
          other: "сессии",
        }),
      sessionsWith: (count: number) =>
        `Сессий с расходом: ${numbers.format(count)}`,
      priced: (amount: string) => `≈ ${amount} по ценам API`,
      pricedFrom: (amount: string) => `от ${amount} по ценам API`,
      partial: (amount: string, share: string) =>
        `не меньше ${amount} по ценам API, без цены ${share} токенов`,
      cell: {
        priced: (amount: string) => `≈ ${amount}`,
        pricedFrom: (amount: string) => `от ${amount}`,
        partial: (amount: string, share: string) =>
          `не меньше ${amount}, без цены ${share} токенов`,
      },
      /** A phone's row; its legend and its detail say the whole. */
      short: {
        priced: (amount: string) => `≈ ${amount} API`,
        pricedFrom: (amount: string) => `от ${amount} API`,
        partial: (amount: string) => `от ${amount} API`,
      },
      legend: "токены · по ценам API",
      unpriced: "нет цены",
      unpricedDetail:
        "Цена есть только у моделей с одной публичной ценой у создателя модели",
      rate: (site: string, date: string) => `цены API: ${site}, с ${date}`,
      charges: "Списания: провайдер не даёт adehq их читать",
      removed: "удалён",
      noAccount: (client: string) => `${client}: без аккаунта`,
      noModel: (client: string) => `${client}: модель неизвестна`,
      unallocated: (tokens: string) => `Без привязки · ${tokens}`,
      rest: (count: number) => `Остальные · ${numbers.format(count)}`,
      restNarrow: "Сузьте период или выберите проект",
      breakdown: {
        project: "По проектам",
        account: "По аккаунтам",
        model: "По моделям",
        role: "По ролям",
      } satisfies Record<Dimension, string>,
      missing: (count: number) =>
        `Не записано: ${counted(count, {
          one: "запуск",
          few: "запуска",
          many: "запусков",
          other: "запуска",
        })}`,
      notBuilt: (client: string, count: number) =>
        `${client}: adehq пока не записывает расход (${counted(count, {
          one: "запуск",
          few: "запуска",
          many: "запусков",
          other: "запуска",
        })})`,
      withoutUsage: (client: string, missing: number, launches: number) =>
        `${client}: ${numbers.format(missing)} из ${counted(launches, {
          one: "запуска",
          few: "запусков",
          many: "запусков",
          other: "запуска",
        })} без записанного расхода`,
      causes:
        "Расход не записан, если запуск не потратил токены или adehq не смог прочитать данные о расходе.",
      modelIgnored: "запуски без учёта модели",
      footnote:
        "Считаются только сессии ролей adehq. Цена по API не счёт: подписка оплачивается отдельно.",
      empty: "Расхода нет",
      emptyText: "За этот период adehq не записал ни одного токена.",
    },
    modelOutcomes: {
      title: "Рейтинг по первому ревью",
      detailTitle: "Итоги задач по модели",
      kind: "Тип задач",
      kindHint: "Рейтинг сравнивает модели по задачам выбранного типа.",
      closed: "Принято",
      reviewed: "С ревью",
      passed: "С первого ревью",
      sentBack: "Возвращено",
      reopened: "Открыто снова",
      regressions: "Регрессии",
      tokens: "Токенов на задачу",
      mixed: "Смешанные",
      mixedHint:
        "Принятые задачи, в которых основную работу нельзя отнести к одной модели.",
      unattributed: "Без модели",
      unattributedHint: "Принятые задачи, для которых модель неизвестна.",
      noUsage: "Нет данных",
      empty: "За этот период ни одна задача не отнесена к модели.",
      minimum: (tasks: number, coverage: string) =>
        `От ${numbers.format(tasks)} принятых задач, из них не менее ${coverage} с ревью.`,
      score: "Рейтинг",
      scoreMeaning: "Доля задач с ревью, принятых с первого раза",
      kinds: {
        implementation: "Разработка",
        critical: "Критические",
        design: "Дизайн",
        research: "Исследования",
        routine: "Рутинные",
      },
      rating: {
        too_few: "Мало задач",
        low_coverage: "Мало задач с ревью",
      },
    },
    models: {
      listLabel: "Модели по числу сессий",
      legend: "сессии · токены · по ценам API",
      noRating:
        "Рейтинга пока нет: adehq ещё не ведёт задачи и не знает, какие из них закрыла модель.",
      columns: {
        model: "Модель",
        client: "Программа агента",
        hours: "Часы с расходом",
        roles: "Роли",
        projects: "Проекты",
      },
      more: (count: number) =>
        `Ещё ${counted(count, {
          one: "модель",
          few: "модели",
          many: "моделей",
          other: "модели",
        })}`,
      moreKinds: (count: number) => `Ещё ${numbers.format(count)}`,
      hours: (count: number) => `Часов с расходом: ${numbers.format(count)}`,
      hoursNote:
        "Каждый час, когда adehq записала расход токенов, считается один раз.",
      priceGuide: "≈ означает оценку по ценам API, «от» показывает минимум.",
      roles: (count: number) => `Ролей: ${numbers.format(count)}`,
      projects: (count: number) => `Проектов: ${numbers.format(count)}`,
      kinds: "По ролям",
      unknown: "Модель неизвестна",
      empty: "Моделей нет",
    },
    card: {
      allLimits: "Все лимиты",
      allSpend: "Весь расход",
    },
  },
  notifications: {
    title: "Уведомления об агентах",
    desktop: "Уведомления на рабочем столе",
    telegram: "Уведомления в Telegram",
    connect: "Подключить Telegram",
    disconnect: "Отключить чат",
    connected: "Чат подключён",
    connecting: "Получаем ссылку для подключения…",
    openTelegram: "Открыть Telegram",
    start: "и нажмите Start.",
    failure: {
      unavailable: "Бот недоступен. Попробуйте подключиться позже.",
      rejected: "Telegram отклонил подключение. Попробуйте ещё раз.",
      expired: "Срок действия ссылки истёк. Получите новую ссылку.",
    },
  },
  lan: {
    title: "Доступ из браузера в домашней сети",
    hint: "adehq с вашими проектами откроется в браузере телефона или другого компьютера в этой же сети.",
    plainHttp:
      "Связь идёт по обычному HTTP, без шифрования. Включайте доступ только в своей домашней сети, не в кафе и не в офисе.",
    port: "Порт",
    savePort: "Сохранить порт",
    confirmChange: "Подтвердить изменение доступа",
    confirmEffect: (port: number) =>
      `Разрешить привязанным браузерам подключаться к порту ${port}.`,
    portHint: "От 1024 до 65535, по умолчанию 8740.",
    off: "Сейчас выключено.",
    open: "Откройте в браузере:",
    failure: (code: string, port: number) =>
      (
        ({
          no_private_address:
            "У компьютера нет адреса в домашней сети. На публичных адресах adehq доступ не открывает.",
          port_in_use: `Порт ${port} занят другой программой. Выберите другой порт.`,
          unsupported: "На этой системе доступ из браузера пока не работает.",
          os_error: "Система не дала открыть порт.",
        }) as Partial<Record<string, string>>
      )[code] ?? `Доступ не открылся: ${code}.`,
    retry: "adehq пробует снова каждые 30 секунд.",
    showCode: "Показать код",
    newCode: "Новый код",
    codeLabel: "Код для подключения",
    codeHint: (until: string, attempts: number) =>
      `Введите его на странице adehq в браузере. Код действует до ${until}, попыток: ${attempts}.`,
    devices: "Устройства",
    noDevices: "Подключённых устройств нет.",
    pairedAt: (date: string) => `подключено: ${date}`,
    lastSeen: (date: string) => `было в сети: ${date}`,
    neverSeen: "ещё не заходило",
    online: "сейчас в сети",
    revoke: "Отключить",
    revokeLabel: (name: string) => `Отключить «${name}»`,
    elsewhere:
      "Доступ из браузера включается и отключается на компьютере, где работает adehq.",
    when: (iso: string) => when(iso),
    clock: (iso: string) => clock.format(new Date(iso)),
    pairing: {
      title: "adehq в браузере",
      lead: "Подключите этот браузер к adehq на вашем компьютере.",
      steps:
        "На компьютере откройте «Настройки», включите «Доступ из браузера в домашней сети» и нажмите «Показать код».",
      code: "Код из окна adehq",
      name: "Название этого устройства",
      submit: "Подключить",
      submitting: "Подключаем…",
      revoked:
        "Это устройство отключили в настройках adehq. Чтобы вернуться, подключите его снова.",
      plainHttp: "Связь без шифрования: пользуйтесь только в домашней сети.",
      wrong: (left: number) =>
        left > 0
          ? `Код не подошёл. Осталось попыток: ${left}.`
          : "Код не подошёл, попытки кончились. Покажите новый код на компьютере.",
      expired: "Код истёк. Покажите новый на компьютере.",
      none: "Код уже использован или не показан. Покажите новый на компьютере.",
      unreachable: "Не удалось связаться с adehq на компьютере.",
      tryAgain: "Повторить",
      names: { phone: "Телефон", tablet: "Планшет", computer: "Браузер" },
    },
  },
  remote: {
    title: "Доступ с телефона через интернет",
    hint: "Телефон подключится к adehq через наш сервер связи из любой сети. Связь зашифрована между телефоном и этим компьютером, сервер её не читает.",
    state: (state: string, relay: string) =>
      (
        ({
          off: "Выключено. Включится, когда вы покажете QR-код.",
          connecting: `Подключаемся к серверу связи ${relay}…`,
          online: `На связи через ${relay}.`,
          failed: "Связь не запустилась.",
        }) as Partial<Record<string, string>>
      )[state] ?? state,
    failure: (code: string) =>
      (
        ({
          key_unavailable:
            "adehq не может прочитать или записать свой ключ, remote.key в папке состояния. Покажите QR-код, чтобы попробовать снова.",
          os_error:
            "Система не дала adehq открыть соединение. Покажите QR-код, чтобы попробовать снова.",
        }) as Partial<Record<string, string>>
      )[code] ?? `Связь не запустилась: ${code}.`,
    showQr: "Показать QR-код",
    newQr: "Новый QR-код",
    qrLabel: "QR-код для подключения телефона",
    scan: (until: string) =>
      `Наведите камеру телефона на код. Он действует до ${until} и подключает одно устройство.`,
    link: "Ссылка для подключения",
    copy: "Копировать ссылку",
    copied: "Скопировано",
    linkHint:
      "Ссылку можно отправить себе и открыть на телефоне. Не пересылайте её другим: пока она действует, по ней можно подключиться.",
    codeLabel: "Код для ввода на телефоне",
    codeHint: (until: string, attempts: number) =>
      `Введите его, когда страница adehq на телефоне попросит код. Действует до ${until}, попыток: ${attempts}.`,
    codeSpent:
      "Код больше не действует. QR-код и ссылка работают, пока не истекли.",
    access: { lan: "домашняя сеть", remote: "через интернет" },
    clock: (iso: string) => clock.format(new Date(iso)),
  },
  /** S10-c: the accounts screen in «Настройках» (accounts.md). */
  accounts: {
    limitPolicy: {
      scope:
        "На этой отметке adehq сам останавливает агента и не запускает на аккаунте новых. Если аккаунт выбрали вы, агент работает до лимита поставщика.",
      action: "Что делать",
      commonValue: (percent: number, moves: boolean) =>
        `Как у всех проектов (${percentOf(percent)}, ${moves ? "переход" : "ожидание сброса"})`,
      reload: "Обновить значения",
      save: "Сохранить",
      loading: "Загружаем настройки лимита…",
      saved: "Настройки лимита сохранены.",
      loadFailed: "Не удалось загрузить настройки лимита.",
      saveFailed:
        "Не удалось проверить, сохранилась ли настройка. Обновите значения и попробуйте ещё раз.",
      refusedAt: (used: number, threshold: number) =>
        `Аккаунт израсходован на ${percentOf(used)}, порог проекта ${percentOf(threshold)}.`,
      title: "Когда лимит заканчивается",
      percent: "Израсходовано, %",
      move: "Перейти на другую подписку, если есть свободная",
      waitForReset: "Остановиться и ждать сброса",
      useCommon: "Как у всех проектов",
      custom: "Настроить для этого проекта",
      help: "Считаются и пятичасовой лимит, и недельный. Агент закончит текущий ход, поэтому расход может немного превысить порог.",
      unmeasured: "Qwen Code и OpenCode работают до лимита поставщика.",
      openSettings: "Настройки лимита",
      noAccounts: "Аккаунты проекта не выбраны, переходить некуда",
      chooseAccounts: "Выбрать аккаунты проекта",
      continueAfterReset: "После сброса нажмите «Продолжить».",
      waitingForEvidence: "Агент остановлен. Ждём данные об остатке лимита.",
      unknownReset: "Агент остановлен. Время сброса неизвестно.",
      invalidPercent: "Укажите целое число от 1 до 100.",
      conflict: "Настройка изменилась. Обновите значения перед сохранением.",
      refused: "Достигнут порог расхода подписки для проекта.",
    },
    keys: {
      add: "Добавить ключ API",
      stepOne: "Шаг 1 из 2",
      stepTwo: "Шаг 2 из 2",
      key: "Ключ",
      consoleHint: (vendor) => `Ключ создают в консоли ${vendor}.`,
      openKeys: "Открыть страницу ключей",
      billing: "Работа на ключе оплачивается отдельно от подписки.",
      storage:
        "adehq хранит ключ в системном хранилище ключей. В журналах и копиях данных adehq его нет.",
      check: "Проверить",
      checkAgain: "Проверить ещё раз",
      checkStatus: "Проверить состояние",
      pendingAdd: "Ключ ещё сохраняется.",
      pendingReplacement:
        "Прежний ключ удалить не удалось, он ещё хранится на этом компьютере. adehq попробует снова.",
      pendingAddCleanup:
        "Недобавленный ключ удалить не удалось, он ещё хранится на этом компьютере. adehq попробует снова.",
      revokeKey: (vendor: string) => `Отозвать ключ у ${vendor}`,
      revokePreviousKey: (vendor: string) =>
        `Отозвать прежний ключ у ${vendor}`,
      retryCleanup: "Повторить",
      recovering: "Прежде чем повторить, проверьте, сохранился ли ключ.",
      saved: "Ключ сохранён",
      chip: {
        stored: "Ключ проверен",
        missing: "Нет ключа",
        locked: "Хранилище ключей закрыто",
        rejected: "Ключ отклонён",
      },
      state: {
        stored: "Ключ проверен",
        missing: "Здесь нет ключа. Вставьте его снова.",
        locked: "Хранилище ключей закрыто.",
        rejected: "Поставщик отклонил ключ.",
      },
      checkedAt: (time: string) => `Ключ проверен, ${moment(time)}`,
      pasteAgain: "Вставить ключ снова",
      replace: "Заменить ключ",
      replaceHint: (vendor) => `Замените ключ новым из консоли ${vendor}.`,
      remove: "Удалить ключ",
      removeAccount: "Удалить аккаунт",
      removeAccountNote: (vendor) =>
        `Удалить аккаунт и его ключ из adehq? История останется, а вернуть ключ adehq не сможет. У поставщика ключ продолжит работать, пока вы не удалите его в консоли ${vendor}.`,
      removing: "Удаляем ключ…",
      removeNote: (vendor: string) =>
        `Это удалит ключ из adehq. Ключ будет работать, пока вы не удалите его в консоли ${vendor}.`,
      checking: "Проверяем ключ…",
      unlockPrompt: "Разблокируйте хранилище ключей в окне системы.",
      readOnlyCheck:
        "Проверка только читает список моделей и не запускает агента.",
      cancel: "Отмена",
      ok: "Понятно",
      closed: "Готово",
      working: "Ключ работает",
      payer: "Кто платит",
      namedPayer: (vendor, ref) =>
        `Организация ${vendor} …${ref}, со своего счёта API`,
      apiPayer: (vendor) => `Счёт API ${vendor}`,
      subscription: "Подписка",
      unused: "Не используется",
      balance: "Баланс",
      balanceUnavailable: (vendor) =>
        `${vendor} не сообщает его по этому ключу.`,
      seeBalance: "Посмотреть в консоли",
      models: "Модели",
      showModels: "Показать модели",
      modelsUnavailable:
        "Не удалось получить список моделей у установленной программы.",
      listedModels: (count, vendor) => {
        const last = count % 10;
        const teens = count % 100 >= 11 && count % 100 <= 14;
        const word =
          teens || last === 0 || last > 4
            ? "моделей"
            : last === 1
              ? "модель"
              : "модели";
        return `${count} ${word} из списка ${vendor}`;
      },
      spendingOff:
        "Запускать агентов с этим ключом adehq пока не умеет. Добавить и проверить ключ можно уже сейчас.",
      previousKeyInUse:
        "Агенты, которые уже работают, перейдут на новый ключ в течение минуты. До этого платит прежний.",
      retry: "Повторить",
      rejected: (vendor) =>
        `${vendor} не принял этот ключ. Проверьте, что он скопирован целиком и не удалён в консоли.`,
      checkRejected: (vendor) =>
        `${vendor} отклонил ключ. Проверьте, действует ли он в консоли.`,
      noPermission:
        "У ключа нет права читать список моделей. Разрешите его в консоли или возьмите другой ключ.",
      silent: (vendor) =>
        `${vendor} не ответил за 10 секунд. Ключ не сохранён, он остался в поле.`,
      checkSilent: (vendor) =>
        `${vendor} не ответил. Повторите проверку ключа.`,
      notRead: "Ключ не прочитан: хранилище ключей закрыто.",
      notSaved: "Ключ не сохранён: хранилище ключей закрыто.",
      notDeleted: "Ключ не удалён: хранилище ключей закрыто.",
      inUse:
        "Ключ используется. Остановите агента или закройте терминал и повторите.",
      inUseRole: (role: string, project: string, others: number) =>
        others
          ? `На этом ключе работает ${role}, ${project} и ещё ${numbers.format(others)}. Остановите агентов или закройте терминалы и повторите.`
          : `На этом ключе работает ${role}, ${project}. Остановите и повторите.`,
      inUseTerminal: (tab: string, others: number) =>
        others
          ? `Ключ открыт в терминале ${tab} и ещё в ${counted(others, {
              one: "сессии",
              few: "сессиях",
              many: "сессиях",
              other: "сессиях",
            })}. Остановите агентов или закройте терминалы и повторите.`
          : `Ключ открыт в терминале ${tab}. Закройте терминал и повторите.`,
      unavailable: {
        check: "Ключ не прочитан: хранилище ключей недоступно.",
        save: "Ключ не сохранён: хранилище ключей недоступно.",
        remove: "Ключ не удалён: хранилище ключей недоступно.",
      },
      checkStore: (linux) =>
        `Проверьте, работает ли оно в системе${linux ? " (например, KWallet или GNOME Keyring)" : ""}.`,
      useDesktop:
        "Откройте adehq на компьютере, чтобы выполнить это действие с ключом.",
      insecure:
        "Добавьте ключ в adehq на компьютере. По домашней сети он ушёл бы без шифрования.",
      interrupted:
        "Связь прервалась. Проверьте список аккаунтов или повторите попытку.",
    },
    /** ADE-946: whether a subscription can charge extra after its limit, asked for all at once. */
    extraCharges: {
      checked: (iso: string) => `Доплаты нет. Проверено ${at(iso, "\u00a0")}.`,
      checkedEnabled: (iso: string) =>
        `Доплата включена. Проверено ${at(iso, "\u00a0")}.`,
      creditsMayBeSpent: (iso: string) =>
        `На балансе есть кредиты, работа может их тратить. Проверено ${at(iso, "\u00a0")}.`,
      byYourAnswer: "Доплаты нет, по вашему ответу.",
      checkFailed: "Сейчас проверить не удалось.",
      checkAgain: "Проверить ещё раз",
      enabled: "Доплата включена: после лимита тратятся деньги",
      automaticTopUp: (name: string) =>
        `Включено ли автопополнение у «${name}»? Кредитов сейчас ноль, но с автопополнением OpenAI может купить их сам.`,
      topUpWhere: "Settings, Usage",
      topUp: { off: "Выключено", on: "Включено", dont_know: "Не знаю" },
      /** The whole sentence of a form with a list of accounts; `charged` stands beside buttons. */
      leftToPerson,
      /** The same two of accounts that are signed in with a token. */
      leftByToken,
      byToken: (accounts: readonly string[]) =>
        `${leftByToken(accounts)}. ${accounts.length === 1 ? "Можно запустить на нём" : "Можно запустить на одном из них"}.`,
      /** At the account field of a form that was sent without one. */
      unchosen: "Выберите аккаунт.",
      charged: (accounts: readonly string[]) =>
        `${leftToPerson(accounts)}. ${accounts.length === 1 ? "Можно запустить на нём" : "Можно запустить на одном из них"} или сначала проверить доплату.`,
      mark: "возможна доплата",
      unchecked:
        "Не проверено, возможна ли на этом аккаунте доплата после лимита.",
      startOn: (account: string) => `Запустить на «${account}»`,
      check: "Проверить",
      title: "Возможна ли доплата после лимита?",
      lead: "Проверить не удалось, ответьте сами. Загляните в настройки каждого аккаунта.",
      noAutoMove: "Сам adehq сюда не перейдёт.",
      /** Not for a program that never shows who pays. */
      promise:
        "Если доплаты нет, adehq сможет сам запускать на нём агентов. Если есть или вы не уверены, будет запускать только по вашей просьбе.",
      signedIn: "Вход выполнен:",
      inBrowser: "Войдите в браузере в этот аккаунт.",
      where: {
        claude_code: "если раздел Usage credits выключен, доплаты нет.",
        codex:
          "Settings, Usage: если на балансе нет кредитов и автопополнение выключено, доплаты нет.",
        antigravity:
          "В Antigravity введите /settings: если Use AI Credits выключено, доплаты нет.",
      },
      answers: {
        none: "Доплаты нет",
        possible: "Возможна",
        unknown: "Не проверено",
      },
      save: "Сохранить ответы",
      saving: "Сохраняю…",
      later: "Не сейчас",
      close: "Закрыть",
    },
    /** ADE-946: which accounts a project works on. */
    choice: {
      title: "На каких аккаунтах работает проект",
      template: "На каких аккаунтах работают новые проекты",
      lead: "adehq запускает агентов этого проекта только на этих аккаунтах.",
      nowLead:
        "Здесь видно, где запускаются агенты проекта и сколько там осталось.",
      templateLead:
        "Новый проект начнёт с этого выбора. Проекты, которые уже есть, не изменятся.",
      all: "На всех подключённых подписках",
      allHint:
        "И на тех, что вы подключите потом. Платные ключи сюда не входят.",
      allAppliesNow: "Действует сразу, и для агентов, которые уже работают.",
      chosen: "Только на выбранных",
      chosenHint: "Отметьте нужные и расставьте по порядку.",
      pick: "adehq выбирает модель под задачу и берёт первый сверху аккаунт, где она есть и остался лимит.",
      move: "Когда лимит кончится, продолжать на другой подписке",
      moveHint:
        "Только на подписки, для которых вы указали, что доплат нет. Если свободна только подписка другой программы, агент начнёт там новую сессию и получит записи о прошлой.",
      moveOff: "Сейчас выключено: агент останавливается и ждёт сброса.",
      moveUnsaved: "Сейчас выключено. Включится, когда вы сохраните.",
      nowhere:
        "Перейти пока некуда: другого проверенного аккаунта нет. Когда лимит кончится, агент остановится и подождёт сброса.",
      nowhereWithDatedAnswer:
        "Перейти пока некуда: adehq пока не выбирает сам ни один другой аккаунт.",
      now: "Сейчас агент запускается на аккаунте, где работал в прошлый раз, а новый на аккаунте по умолчанию для своей программы. Если лимит кончился, агент ждёт сброса.",
      nowListed: (accounts: readonly string[], moves: boolean) =>
        accounts.length === 1
          ? `Аккаунт проекта: ${namedAccounts(accounts)}. Агент запускается там, где работал в прошлый раз, а новый на этом аккаунте, если работает в той же программе. Когда лимит кончится, агент ждёт сброса.`
          : `Порядок аккаунтов: ${orderedAccounts(accounts)}. Агент запускается там, где работал в прошлый раз, а новый на первом из них для своей программы. Когда лимит кончится, ${moves ? "агент переходит на другой из них" : "агент ждёт сброса"}.`,
      nowLimit: (percent: number) =>
        `Сейчас проект тратит не больше ${percentOf(percent)} на каждом аккаунте.`,
      toAll: "Перейти на все подписки",
      toChosen: "Выбрать аккаунты",
      claudeCopyAsk: (accounts: readonly string[]) =>
        `При переходе между аккаунтами Claude копирует разговор. На новом аккаунте будут видны вся история и файлы, которые прочитал Claude. Разрешить для аккаунтов: ${namedAccounts(accounts)}?`,
      claudeCopyAllow: "Разрешить",
      claudeCopyAllowed:
        "Вы разрешили переносить разговоры Claude между аккаунтами этого проекта.",
      claudeCopyDecline: "Не разрешать",
      toAllNote:
        "После перехода adehq сам выберет программу, модель и аккаунт с остатком для запусков, где вы их не назвали, и продолжит работу на другой подписке, когда лимит кончится.",
      /** The accounts that adehq does not pick by itself, each sort with its own reason. */
      few: (
        checked: number,
        of: number,
        token: readonly string[] = [],
        /** The programs that never show who pays, one for each such account. */
        unseen: readonly string[] = [],
        /** Left out for a reason that only their own rows tell. */
        others = 0,
      ) => {
        const unchecked = of - checked - token.length - unseen.length - others;
        const count = unchecked === 1 ? "одном" : numbers.format(unchecked);
        const where = checked === 0 ? `На ${count} из них` : `Ещё на ${count}`;
        return [
          checked === 0
            ? "Агентов запускать можно, а сам adehq эти аккаунты пока не выбирает."
            : `adehq сам выбирает только ${numbers.format(checked)} из ${counted(of, { one: "аккаунта", few: "аккаунтов", many: "аккаунтов", other: "аккаунта" })}.`,
          ...(unchecked > 0
            ? [`${where} не проверено, возможна ли доплата после лимита.`]
            : []),
          ...(token.length > 0 ? [`${onToken(token)}.`] : []),
          ...unseen.map(unseenPayer),
        ].join(" ");
      },
      unseen: unseenPayer,
      noneChecked:
        "Не проверено, возможна ли на аккаунтах доплата после лимита. Агентов запускать можно, а сам adehq эти аккаунты пока не выбирает.",
      oneUnchecked:
        "Не проверено, возможна ли на этом аккаунте доплата после лимита. Агентов запускать можно, а сам adehq его пока не выбирает.",
      recheckCharges: (count: number) =>
        `Ещё на ${count === 1 ? "одном" : numbers.format(count)} нужно проверить, возможна ли доплата после лимита.`,
      checkAgainAtStart: (iso: string) =>
        `Доплаты не было ${at(iso, "\u00a0")}, перед запуском adehq проверит снова.`,
      needsNewCheck: (iso: string) =>
        `Доплаты не было ${at(iso, "\u00a0")}, нужно проверить снова.`,
      unchecked:
        "adehq не берёт его сам: не проверено, возможна ли здесь доплата после лимита.",
      possible:
        "adehq не берёт его сам: здесь возможна доплата сверх подписки.",
      byToken:
        "adehq не берёт его сам: он подключён по токену, и adehq не видит, чья это подписка.",
      payerUnseen: (program: string) =>
        program === "Antigravity"
          ? antigravityProof.missing
          : `adehq не берёт его сам: ${program} не показывает, кто платит за работу.`,
      signedByKey: "adehq не берёт его сам: вход выполнен по платному ключу.",
      held: (until: string) =>
        `На паузе до ${moment(until)}. До этого adehq его не берёт.`,
      unmeasured:
        "adehq не видит, сколько здесь осталось, и сам этот аккаунт не берёт.",
      key: "Платный ключ. Здесь платят за каждый запрос, поэтому во «все подписки» он не входит.",
      keys: "Платные ключи",
      spare: "Запасной",
      spareNote: "Берётся, когда на остальных отмеченных нет места.",
      makeSpare: "Сделать запасным",
      makeMain: "Не держать запасным",
      setLimit: "Задать предел",
      limitWeek: "За неделю этот проект потратит здесь не больше",
      limitFive: "За 5 часов не больше",
      limitSpare: "Брать, пока у аккаунта израсходовано не больше",
      limitNote:
        "На пределе новые агенты здесь не запустятся, а работающие закончат ход. Другие проекты продолжат работать.",
      dropLimit: "Убрать предел",
      limitIs: (percent: number, period: string) =>
        `Предел проекта: ${percentOf(percent)} (${period})`,
      spareIs: (percent: number, period: string) =>
        `Берётся, пока у аккаунта израсходовано не больше ${percentOf(percent)} (${period})`,
      spareOver: (percent: number, period: string, reset: string | null) =>
        `На аккаунте израсходовано больше ${percentOf(percent)} (${period}), поэтому сейчас adehq его не берёт${reset ? `. Сброс ${moment(reset)}` : ""}.`,
      showAll: (count: number) => `Показать все (${numbers.format(count)})`,
      showLess: "Показать только нужные",
      moves: (names: readonly string[]) =>
        `${names.length === 1 ? "Этот агент закончит ход и перейдёт на другой отмеченный аккаунт, а если места нет, остановится" : "Эти агенты закончат ход и перейдут на другой отмеченный аккаунт, а если места нет, остановятся"}: ${firstNames(names)}.`,
      movesAll: (names: readonly string[]) =>
        `${names.length === 1 ? "Этот агент закончит ход и перейдёт на другую подписку, а если места нет, остановится" : "Эти агенты закончат ход и перейдут на другую подписку, а если места нет, остановятся"}: ${firstNames(names)}.`,
      stops: (names: readonly string[]) =>
        `${names.length === 1 ? "Остановится" : "Остановятся"} в конце хода: ${firstNames(names)}.`,
      unticked: (accounts: readonly string[]) =>
        accounts.length === 1
          ? `Аккаунт ${namedAccounts(accounts)} больше не отмечен.`
          : `Аккаунты ${namedAccounts(accounts)} больше не отмечены.`,
      keyLeft: (accounts: readonly string[]) =>
        accounts.length === 1
          ? `Аккаунт ${namedAccounts(accounts)} не входит во «все подписки».`
          : `Аккаунты ${namedAccounts(accounts)} не входят во «все подписки».`,
      unstopped: (client: string) =>
        `Работающего агента ${client} ${appName} не остановит. Остановите его сами.`,
      limitEnds: (percent: number) =>
        `Предел ${percentOf(percent)} на каждом аккаунте перестанет действовать. Чтобы сохранить его, выберите «Только на выбранных».`,
      limitsEnd:
        "Пределы на аккаунтах перестанут действовать. Чтобы сохранить их, выберите «Только на выбранных».",
      nobody: "Отметьте хотя бы один аккаунт, чтобы сохранить.",
      save: "Сохранить",
      saving: "Сохраняю…",
      again: "Повторить",
      cancel: "Отмена",
      saved: "Сохранено.",
      savedAll: "Сохранено. Проект работает на всех подключённых подписках.",
      failed:
        "Не удалось сохранить. Всё осталось как было, ваши правки на месте.",
      conflict:
        "Выбор изменили в другом окне. Покажем новый, а ваши правки не сохранятся.",
      showNew: "Показать новый",
    },
    plan: {
      primaryAvailable: "Есть доступные основные аккаунты",
      reviewVendor: "Для ревью нужен другой поставщик моделей",
      reviewSubject: "Для ревью ещё не выбран предмет проверки",
      handoverFailed: "Не удалось передать сессию другому аккаунту",
      switched: (to: string, from: string) => `Переключил с ${from} на ${to}`,
      /** ADE-985: back before the reset that was announced for that account. */
      returnedEarly: "Вернулся раньше срока: лимит аккаунта снова свободен",
      /** ADE-519: the plan would have taken `from`, which slows down near its limit. */
      slowedFrom: (to: string, from: string, until?: string) =>
        `Агент работает на «${to}»: аккаунт «${from}» замедлен до ${until ? moment(until) : "сброса лимита"}.`,
      claudeReserve:
        "На аккаунтах Claude осталось мало лимита, он оставлен для других задач. Агент работает на другой модели.",
      /** ADE-683: a new session that ADE opened by itself on another model. */
      modelChanged: (from: string, to: string, reason?: string) =>
        `Сменил модель с ${from} на ${to}${reason ? `: ${reason}` : ""}.`,
      modelReasons: {
        not_allowed: "новые сессии на прежней запрещены в настройках",
        paused: "прежняя на паузе",
        not_on_account: "на этом аккаунте прежней нет",
        no_room: "для прежней не хватило лимита",
        overloaded: "прежняя была перегружена",
      },
      title: "Аккаунт выбирает adehq",
      edit: "Изменить аккаунты проекта",
      automatic:
        "Переключать при достижении предела проекта или лимита аккаунта",
      handover: "При смене программы новая сессия получит контекст роли.",
      staysWithClient:
        "Если агент Claude Code упирается в лимит посреди работы, он остаётся в Claude Code и ждёт сброса лимита или свободного аккаунта Claude.",
      weekly: "Предел проекта на неделю",
      short: "Предел проекта на 5 часов",
      window: "Период лимита",
      weekWindow: "Неделя",
      shortWindow: "5 часов",
      unlimited: "Без предела",
      current: "Сейчас",
      /** After the account in that row: the person picked it for this agent. */
      youChose: "выбрали вы",
      next: "Следующий",
      up: "Выше",
      down: "Ниже",
      drag: "Перетащить",
      actions: "Действия с аккаунтом",
      reload: "Загрузить заново",
      loading: "Загружаем аккаунты проекта…",
      emptySave: "Отметьте хотя бы один аккаунт, чтобы сохранить.",
      noProjectAccount:
        "У агентов проекта нет доступного аккаунта. Добавьте аккаунт, на котором они будут работать.",
      retrying: "Повторяем загрузку аккаунтов проекта…",
      readTooLarge:
        "Список аккаунтов проекта слишком большой, adehq не может его показать.",
      readRefused: "Не удалось загрузить аккаунты проекта.",
      /** The same lines where the list is the one that new projects start with. */
      forNew: {
        loading: "Загружаем аккаунты для новых проектов…",
        retrying: "Повторяем загрузку аккаунтов для новых проектов…",
        readTooLarge:
          "Список аккаунтов для новых проектов слишком большой, adehq не может его показать.",
        readRefused: "Не удалось загрузить аккаунты для новых проектов.",
      },
      checking: "Проверяем доступность аккаунтов…",
      unknown: "Нет данных",
      unavailable: "Аккаунт недоступен",
      removed: "Аккаунт удалён",
      signedOut: "Нужно войти в аккаунт",
      signIn: "Войти в аккаунт",
      metered: "Нужна подписка",
      spent: "Достигнут предел проекта или лимит аккаунта",
      noWindow: "Нет подходящих данных за этот период",
      noModel: "Модель или уровень усилий недоступны",
      clientUnavailable: "Программа или действие недоступны на этой платформе",
      clientNotChosen: (client: string) =>
        `${appName} сам не выбирает ${client}: не знает его расхода и остатка`,
      billing: "Не подтверждена работа по подписке",
      held: "Аккаунт на паузе",
      overloaded: "Модель сейчас перегружена у поставщика",
      paused: "Проект на паузе",
      limitsUnknown: "Лимиты ещё не проверены",
      noRoom: "Не хватает свободного лимита",
      reserveReached: "Остался только запас этого аккаунта",
      newWorkerRoom: "Остаток лимита оставлен уже работающим агентам",
      burstCap: "За 20 минут здесь запущено много агентов, новый чуть позже",
      homeMissing: "Папка аккаунта не найдена",
      homeChanged: "Папка аккаунта заменена",
      noEligibleOption: "Сейчас ни одна модель этого аккаунта не подходит",
      noCandidate: "Нет доступного аккаунта",
      resume: (program: string | undefined) =>
        program
          ? `Сессия продолжится, если ${program} подтвердит перенос`
          : "Сессия продолжится, если программа агента подтвердит перенос",
      fresh: "Начнёт новую сессию с передачей контекста",
      start: "Начнёт новую сессию",
      total: (value: number, period = "неделя", reached = false) =>
        accountQuotaLeft(quotaRemaining(value, reached), period),
      use: (name: string, value: number, cap: number | null) =>
        projectUsed(value, cap, name || null),
      reset: (when: string) => `Сброс: ${when}`,
      blocked: (role: string, why: string) => `${role}: ${why}`,
      worker: (number: string) => `Исполнитель ${number}`,
    },
    importRouter: {
      title: "Импорт настроек роутера",
      notImported: "Не переносится",
      withoutEffect: `Эти правила в ${appName} не действуют`,
      withoutEffectHelp: `В файлах заданы бюджеты, ограничения или запреты, которые ${appName} не применяет. Настройте нужные до перехода.`,
      refreshed:
        "Предпросмотр обновлён. Выбор для неизменившихся строк сохранён.",
      removed: (rows: string) => `Больше нет в предпросмотре: ${rows}`,
      rowChanged: "Строка добавилась или изменилась. Проверьте её.",
      intro:
        "Выберите accounts.json и compact.json из одной конфигурации. Проверьте изменения перед импортом.",
      selectFile: (file: string) => `Выбрать ${file}`,
      homePolicy:
        "Аккаунты используют существующие папки. После перехода сохраните доступ к ним. Вход проверяется отдельно.",
      deferred:
        "Импорт не переносит бюджеты API, веса аккаунтов, правила кредитов и восстановление. Сессии сохраняются для будущего восстановления. Импорт не запускает программы агентов.",
      holds:
        "Я проверил временные паузы в роутере. Их нужно обработать отдельно.",
      preview: "Предпросмотр",
      refresh: "Проверить выбор",
      reviewHint:
        "«Проверить выбор» обновит предпросмотр. «Подтвердить импорт» сохранит изменения.",
      confirm: "Подтвердить импорт",
      cancel: "Отмена",
      close: "Закрыть",
      accounts: "Аккаунты",
      pins: "Списки аккаунтов проектов",
      roles: "Постоянные роли",
      skip: "Пропустить строку",
      choose: "Выбрать",
      keep: "Сохранить настройку",
      label: "Имя аккаунта",
      kind: "Тип аккаунта",
      overage: "Расход сверх лимита",
      kinds: {
        subscription: "Подписка",
        api_key: "Ключ API",
        prepaid: "Предоплата",
      },
      overages: {
        none: "Без расходов",
        possible: "Расходы возможны",
        unknown: "Неизвестно",
      },
      replacement: "Выбрать существующий аккаунт Qwen",
      reviewPolicy: "Я проверил отложенные настройки кредитов, квот или ключа.",
      makeDefault: (program: string | undefined) =>
        `Назначить первым аккаунтом ${program ?? "программы агента"} по умолчанию`,
      default: (program: string | undefined) =>
        `Аккаунт ${program ?? "программы агента"} по умолчанию`,
      ceiling: "Потолок подписки (%)",
      ceilingHint: (cap: number) =>
        `Предложено ${percentOf(cap)}: при таком расходе роутер переключает аккаунт Claude.`,
      paused:
        "Нулевой потолок приостанавливает аккаунт до изменения в настройках.",
      change: (before: string, after: string) =>
        `Предпросмотр ${before} → ${after}`,
      pinPolicy:
        "Если применить порядок, он станет списком аккаунтов проекта. Сам adehq запускает роли только на аккаунтах из этого списка. Потолок может остановить генерацию. Правила резерва, правила кредитов и временные паузы не переносятся.",
      adoptPlan: "При сохранении порядок станет списком аккаунтов проекта",
      keepPlan: "При сохранении этот порядок заменит список аккаунтов проекта",
      proposedPlan: "Предлагаемый список аккаунтов",
      oldShare: (share: string) =>
        `Прежний предел проекта (${share}) действовал и на другие периоды. Проверьте отдельный предел на 5 часов.`,
      switchChange: (before: boolean, after: boolean): string =>
        before === after
          ? after
            ? "Автопереключение останется включённым."
            : "Автопереключение останется выключенным."
          : after
            ? "Автопереключение включится."
            : "Автопереключение выключится.",
      switchPreview: (enabled: boolean) =>
        enabled
          ? "В предложенных настройках автопереключение включено."
          : "В предложенных настройках автопереключение выключено.",
      byKind: "Первый выбор по типу задачи",
      candidateNote:
        "Аккаунты указаны по порядку для первой подходящей модели. При запуске adehq проверит доступ к модели, вход и остаток лимитов. Для ревью важен и автор работы.",
      noCandidate: "Нет подходящего аккаунта",
      standingHelp: (clients: string, willSave = true) =>
        `${willSave ? "При подтверждении выбранный список сохранится. " : ""}Для автозапуска этих ролей добавьте в список доступный аккаунт ${clients}.`,
      standingFallback: (willSave: boolean) =>
        `${willSave ? "Список можно сохранить. " : ""}Проверьте, какую программу задают правила выбора модели, и добавьте в список доступный аккаунт этой программы.`,
      pinUpdate: "При импорте проект получит этот список аккаунтов.",
      pinKeep:
        "При импорте настройки аккаунтов проекта останутся без изменений.",
      pinUnchanged: "Список аккаунтов проекта уже совпадает с выбранным.",
      pinPendingReview: (review: string) =>
        `Выбор изменён. Нажмите «${review}».`,
      pinSkip: "При импорте список аккаунтов этого проекта будет пропущен.",
      skipPlan: "Пропустить список аккаунтов этого проекта",
      sourceOrder: "Исходный порядок",
      currentOrder: "Текущий порядок",
      proposedOrder: "Доступные в исходном порядке",
      noPlan: "у проекта пока нет списка аккаунтов",
      noAccounts: "нет аккаунтов",
      missingAccount: "В файле нет данных об этом аккаунте.",
      deferredAccount: "Этот импорт пропускает аккаунты API.",
      skippedAccount: "Вы пропустили этот аккаунт.",
      zeroCeiling: `Потолок ${percentOf(0)} ставит аккаунт на паузу.`,
      keptInOverflow: "Аккаунт остаётся в резерве проекта.",
      duplicateAccount: "Этот аккаунт уже есть в списке.",
      applyWithout: (names: string) => `Сохранить без ${names}`,
      applyOnce: "Сохранить каждый аккаунт один раз",
      applyPin: "Сохранить этот порядок",
      applyReduced: "Сохранить сокращённый список",
      share: "Предел проекта (%)",
      project: "Проект",
      session: "Сессия для восстановления",
      take: "Взять из роутера",
      keepOwn: "Оставить",
      left: (count: number) => `Осталось выбрать: ${count}`,
      rules: {
        title: "Правила выбора моделей",
        intro:
          "В роутере заданы другие правила. Выберите для каждого: взять из роутера или оставить.",
        now: (value: string) => `Сейчас в ${appName}: ${value}`,
        router: (value: string) => `В роутере: ${value}`,
        fable: "Модели Fable",
        allowed: "разрешены",
        notAllowed: "запрещены",
        effort: "Самое высокое усилие",
        noLevel: (level: string) =>
          `В правилах ${appName} нет уровня ${level}, вместо него будет max.`,
        claudeReserve: "Беречь недельный лимит Claude",
        reserveOn: (kinds: string) =>
          kinds ? `да, на Claude остаются: ${kinds}` : "да",
        reserveOff: "нет",
        burst: "Новые сессии на аккаунт за 20 минут",
        burstHelp: "Если число меняли на время, оставьте своё.",
        burstNone: `В роутере 0, новые сессии запрещены. В ${appName} наименьшее значение 1, правило не переносится.`,
        accountReserve: (account: string) => `Запас аккаунта «${account}»`,
        reserveAmount: (percent: number) =>
          percent === 0 ? "без запаса" : `запас ${percentOf(percent)}`,
        accountReserveHelp: (percent: number) =>
          `Когда свободно ${percentOf(percent)} или меньше, новая работа не начинается, начатая продолжается.`,
        project: (project: string) => `Проект «${project}»`,
        paused: "на паузе",
        active: "работает",
        pauseHelp: `На паузе ${appName} сам не запускает агентов.`,
        damaged:
          "Файл правил выбора повреждён, перенести правила нельзя. Исправьте его в настройках.",
        saved: (count: number) => `Сохранено правил выбора: ${count}.`,
        notSaved: `Правила выбора не сохранены. ${appName} работает по прежним правилам.`,
        saveAgain: "Сохранить правила ещё раз",
        changed:
          "Правила выбора изменились во время импорта. Откройте импорт ещё раз и сравните их.",
        expired: "Откройте импорт ещё раз и сравните правила выбора.",
      },
      /** What a rule without effect is about, beside its place in the files. */
      fields: {
        noClaudeReviews: "Claude не делает ревью",
        standingAstra: "Отдельное усилие для постоянных ролей на Astra",
        grantOnly: "Ключ API тратит только грант",
        ceiling: "Потолок расходов",
        exclude: "Кого не брать на работу по гранту",
        dutyNotes: "Указания дежурному",
      },
      reread: {
        notChosen: "Не выбрано",
        left: "Не перечитываются:",
        enabled: (setting: string) =>
          `После пересказа разговора агент получит выдержки из этих файлов. Импорт включит настройку «${setting}».`,
        incomplete: "Выберите оба файла, чтобы включить память для этой роли.",
        kept: "У роли уже выбраны оба файла, импорт их не меняет.",
        client: (client: string) =>
          `В ${client} ${appName} не возвращает выбранные файлы после пересказа разговора.`,
        standingOnly: "Эта память доступна только для постоянных ролей.",
        tooLong: (limit: number) =>
          `Файлов для перечитывания больше ${limit}, импорт их не переносит.`,
        project: (project: string) => `Проект «${project}»: файлы правил`,
        none: "нет",
        decisions: "решения",
        noDecisions: "файла решений нет",
        projectHelp: (setting: string) =>
          `Эти файлы получат роли Claude Code, у которых включена настройка «${setting}».`,
        whole:
          "Импорт сохраняет путь к файлу. После пересказа adehq передаст выдержку и укажет, где прочитать остальное, если текст не поместится.",
        outside: "вне папки проекта, не переносится.",
        native: "этот файл Claude Code перечитывает сам.",
        missing: "файла нет, не переносится.",
        notMarkdown: (file: string) =>
          `Файл решений ${file} не переносится: ${appName} читает только .md.`,
      },
      model: {
        question: (role: string) => `Модель и усилие роли «${role}»`,
        row: (model: string | null, effort: string | null) =>
          model
            ? `Модель: ${model}${effort ? `, усилие ${effort}` : ""}`
            : `Усилие: ${effort ?? "по умолчанию"}`,
        pair: (model: string | null, effort: string | null) =>
          `${model ?? "модель по умолчанию"}${effort ? `, усилие ${effort}` : ""}`,
        now: (pair: string) => `Сейчас: ${pair}`,
        router: (pair: string) => `В роутере: ${pair}`,
        notListed: (client: string) =>
          `Этой модели нет в списке ${client} для аккаунта.`,
        notChecked: "Есть ли эта модель у аккаунта, импорт не проверял.",
        effortUnsupported: (client: string, effort: string) =>
          `У ${client} нет уровня усилия ${effort}, будет уровень по умолчанию.`,
        startWith: "Запускать с ней",
        clientDefault: (client: string) => `Модель по умолчанию ${client}`,
      },
      byPlan: "Автоматически",
      byPlanHelp: "Программу, модель и усилие выберет adehq.",
      ownAccount: (plan: boolean) =>
        `Роль будет запускаться на этом аккаунте.${plan ? " Вернуть автоматический выбор можно при запуске." : ""}`,
      roleKey: "Ключ роли (pm, lead или ключ воркера)",
      useKey: "Подтвердить ключ роли",
      standing: "Постоянная роль",
      standingRoleHelp:
        "Постоянная роль продолжает работать после сданной задачи.",
      roleAccount: "Аккаунт роли",
      suggested: "Предложен",
      seats: {
        pm: "PM",
        lead: "Лид",
        worker: "Воркер",
        duty: "Дежурный",
        reviewer: "Ревьюер",
        agent: "Агент",
      },
      language: {
        copied: (language: string) => `Язык ответов: ${language}`,
        kept: (language: string) =>
          `Язык ответов: ${language}. Он уже задан у роли, импорт его не меняет.`,
        unknown: (role: string) =>
          `compact.json, sessions[].language, роль «${role}»: ${appName} не знает этот язык. Язык ответов роли не изменится.`,
        clientUnavailable: (program: string | undefined) =>
          `Выбор языка ответов для ${program ?? "программы агента"} пока недоступен. Импорт не сохранит этот язык.`,
        saved: "Язык ответов сохранён для ролей:",
      },
      permission: {
        row: (permission: string) => `Права: ${permission}`,
        saved: "Права этих ролей:",
      },
      /** Names what was saved; an import that changed nothing names all three. */
      receipt: (accounts: number, pins: number, roles: number) => {
        const nothing = accounts + pins + roles === 0;
        return `Сохранено ${[
          ...(nothing || accounts > 0 ? [`аккаунтов: ${accounts}`] : []),
          ...(nothing || pins > 0 ? [`настроек проектов: ${pins}`] : []),
          ...(nothing || roles > 0 ? [`ролей: ${roles}`] : []),
        ].join(", ")}.`;
      },
      dispositions: {
        new: "Новый",
        reuse: "Использовать существующий",
        keep: "Сохранить текущее",
        update: "Обновить",
        skipped: "Пропущено",
        deferred: "Отложено",
        unchanged: "Без изменений",
      },
      reasons: {
        failed: "Ошибка запроса импорта.",
        expected_readable_regular_file:
          "Выберите обычный файл с указанным именем.",
        file_too_large: "Файл превышает допустимый размер.",
        malformed_json: "Некорректный JSON.",
        unsupported_version: "Версия источника не поддерживается.",
        duplicate_key: "Повторяющийся ключ.",
        duplicate_id: "Пустой или повторяющийся идентификатор.",
        empty_or_duplicate_id: "Пустой или повторяющийся идентификатор.",
        unknown_client: "Неизвестная программа агента в импорте.",
        invalid_account_label:
          "Идентификатор аккаунта должен содержать не более 80 символов без управляющих знаков.",
        required_field: "Отсутствует обязательное поле.",
        expected_string: "Ожидается строка.",
        expected_boolean: "Ожидается логическое значение.",
        expected_number: "Ожидается число.",
        expected_safe_integer: "Ожидается целое число в безопасном диапазоне.",
        expected_positive_integer: "Ожидается положительное целое число.",
        expected_array: "Ожидается массив.",
        expected_nonempty_array: "Ожидается непустой массив.",
        expected_object: "Ожидается объект.",
        expected_string_or_null: "Ожидается строка или null.",
        expected_string_or_false: "Ожидается строка или false.",
        expected_string_null_or_false: "Ожидается строка, null или false.",
        expected_string_or_array: "Ожидается строка или массив.",
        expected_path_string_or_object: "Ожидается строка пути или объект.",
        source_changed:
          "Выбранные файлы изменились. Откройте новый предпросмотр.",
        destination_changed: `Настройки ${appName} или идентификаторы папок изменились. Откройте новый предпросмотр.`,
        rules_not_written:
          "Не удалось записать файл правил. Ничего не сохранено.",
        preview_expired: "Срок предпросмотра истёк. Проверьте выбор заново.",
        choices_required:
          "Заполните обязательные поля и проверьте выбор заново.",
        home_unavailable: "Папка аккаунта отсутствует или недоступна.",
        home_taken: "Папку использует другая программа агента.",
        home_changed: "Идентификатор папки аккаунта изменился.",
        duplicate_home: "Несколько аккаунтов ссылаются на одну папку.",
        removed_account: `Аккаунт ранее удалён из ${appName}. Восстановите его в настройках или пропустите.`,
        fixed_home: "Antigravity поддерживает один аккаунт в своей папке.",
        choose_kind_overage: "Подтвердите тип аккаунта и расходы сверх лимита.",
        choose_client_default: (program: string | undefined) =>
          `Выберите один аккаунт ${program ?? "программы агента"} по умолчанию.`,
        keep_existing_default: (program: string | undefined) =>
          `Текущий аккаунт ${program ?? "программы агента"} по умолчанию сохранится.`,
        replacement_required: "Выберите отдельно настроенный аккаунт Qwen.",
        review_deferred_policy: "Проверьте отложенные настройки аккаунта.",
        hold_requires_zero_or_skip:
          "Установите нулевой потолок подписки или пропустите аккаунт.",
        invalid_ceiling: "Укажите целый процент потолка от 0 до 100.",
        duplicate_project: "Несколько списков совпали с этим проектом.",
        project_unavailable: `Зарегистрируйте или восстановите проект в ${appName} и повторите предпросмотр.`,
        pin_empty:
          "Нет доступных аккаунтов. Пропустите список или подключите аккаунт.",
        confirm_reduced_pin:
          "Подтвердите сокращённый список или пропустите его.",
        invalid_pick_policy:
          "Проверьте правила выбора моделей или пропустите этот список.",
        invalid_share: "Укажите предел проекта целым процентом от 0 до 100.",
        choose_role_project: "Выберите проект роли.",
        source_project_unavailable: `Добавьте исходный проект роли в ${appName} и снова проверьте выбор.`,
        choose_role_account: "Выберите аккаунт роли.",
        choose_role_model: "Выберите, с какой моделью запускать роль.",
        invalid_model: "Недопустимое имя модели.",
        duplicate_role_key:
          "Несколько ролей претендуют на этот ключ в проекте.",
        ambiguous_seat: "Выберите ключ PM, лида или воркера.",
        invalid_role_key: "Укажите pm, lead или допустимый ключ воркера.",
        confirm_role_key:
          "Подтвердите ключ роли. Длина названия от 1 до 80 символов.",
        role_client_or_set_conflict:
          "У существующей роли другая программа агента или другой набор прав.",
        role_session_conflict: "У существующей роли другая привязанная сессия.",
        role_occupied: `Роль занята. Освободите её в ${appName} или пропустите.`,
        session_already_pending:
          "Эта ожидающая сессия уже сохранена для другой роли.",
        read_path_not_absolute:
          "Путь для чтения должен быть абсолютным или начинаться с ~.",
      },
    },
    own: {
      title: "Ваши навыки и правила",
      lead: `Выберите одну папку, и ${appName} скопирует навыки и правила из неё во все аккаунты Claude Code и Codex, которые создал сам. Одного согласия хватит на все. Вашу папку ${appName} не меняет.`,
      unavailable:
        "Копировать ваши навыки и правила в аккаунты на Windows пока нельзя.",
      dialog: "Папка с вашими навыками и правилами",
      choose: "Выбрать папку",
      chooseOther: "Выбрать другую папку",
      inUse: (skills: number, rules: number) =>
        `Подтверждено: ${skillsAndRules(skills, rules)} из папки`,
      off: "Выключено. Последняя папка:",
      folder: {
        same: "Папка не менялась с тех пор, как вы её подтвердили.",
        changed:
          "Папка отличается от подтверждённой версии. В аккаунтах остаётся подтверждённая, пока вы не посмотрите изменения и не согласитесь с ними.",
        gone: "Папки больше нет на месте. Для аккаунтов действует подтверждённая версия.",
        unusable:
          "Папку сейчас не удаётся прочитать. Для аккаунтов действует подтверждённая версия.",
      },
      review: "Посмотреть изменения",
      back: "Вернуть прошлую версию",
      again: "Включить снова",
      turnOff: "Выключить",
      askBack: (version: Common_OwnSkillsVersion) =>
        `Во все аккаунты вернётся версия, которую вы подтвердили ${ownVersion(version)}. Вернуться к нынешней можно так же.`,
      askAgain: (version: Common_OwnSkillsVersion) =>
        `Все аккаунты получат версию, которую вы подтвердили ${ownVersion(version)}.`,
      askOff: `${appName} уберёт из аккаунтов только то, что скопировал сам. Ваша папка останется как есть.`,
      waits:
        "Аккаунт с открытыми агентами получит изменение, когда все его агенты будут закрыты.",
      working: "Выполняется…",
      unread: "Не удалось узнать, какие навыки и правила стоят в аккаунтах.",
      reviewTitle: "Что будет скопировано из папки",
      changesTitle: "Что изменится в аккаунтах",
      moved: "Пока вы смотрели, папка изменилась. Вот что в ней сейчас.",
      nothing: "Здесь нет ничего, что можно скопировать.",
      noChanges: "Навыки и правила те же, что в подтверждённой версии.",
      copied: (count: number) => `Будет скопировано (${count})`,
      change: {
        added: (count: number) => `Добавлено (${count})`,
        changed: (count: number) => `Изменено (${count})`,
        removed: (count: number) => `Удалено (${count})`,
      },
      same: (count: number) => `Без изменений (${count})`,
      leftOut: (count: number) => `Не копируется (${count})`,
      kinds: {
        skill: (count: number) => `Навыки (${count})`,
        rule: (count: number) => `Правила (${count})`,
      },
      only: (client: string) => `только для ${client}`,
      everywhere: {
        all: "Действовало только для части файлов. В аккаунтах будет действовать везде.",
        codex:
          "Действует только для части файлов. В Codex будет действовать везде: таких ограничений там нет.",
      },
      dropped: "Эти настройки в копию не попадут:",
      file: { added: "новый файл", changed: "изменён", removed: "удалён" },
      inside: "Файл:",
      setting: "Проверьте:",
      stays: "Копируется навык из папки",
      why: {
        credential: "Есть файл с именем ключа, токена или файла входа.",
        hooks: `Есть хуки. Хуки ${appName} не копирует.`,
        mcp: `Есть MCP-серверы. ${appName} их не копирует.`,
        link: `Это ссылка на другое место. По ссылкам ${appName} не ходит.`,
        no_skill_file: "Нет файла SKILL.md.",
        no_description: "В начале SKILL.md нет имени или описания.",
        same_name:
          "Такое же имя у другого навыка, а в аккаунте может быть только один.",
        unreadable: "Не удаётся прочитать настройки в начале файла.",
        too_large: "Слишком большой размер.",
        unsupported: `Просит то, что ${appName} в аккаунтах не настраивает.`,
        other_client: "Предназначено не для Claude Code и не для Codex.",
        other: "Это не навык и не правило.",
      },
      never:
        "Хуки и MCP-серверы не копируются никогда. Ключи, токены и файлы входа тоже.",
      checked: `Такие файлы ${appName} узнаёт по имени. Ключ, вставленный в обычный текст, он не найдёт, поэтому просмотрите свои файлы сами.`,
      goesTo: (accounts: readonly string[]) =>
        `Копию получат все аккаунты, которые создал ${appName}: ${accounts.join(", ")}. Те, что вы создадите позже, тоже.`,
      noAccounts: `Аккаунтов Claude Code и Codex, созданных в ${appName}, пока нет. Копию получит каждый новый.`,
      adopted: "Аккаунты, которые вы добавили из своих папок, не меняются.",
      download: `Для первой копии ${appName} скачает с официальных сайтов две программы, Node и Rulesync.`,
      copy: "Скопировать во все аккаунты",
      apply: "Применить во всех аккаунтах",
      accounts: "Ваши навыки и правила в аккаунтах",
      state: {
        current: "Стоит подтверждённая версия",
        applying: "Изменение записывается",
        waiting: "Ждёт, пока вы закроете всех этих агентов:",
        paused: `Скопированные файлы изменили в папке аккаунта. ${appName} ничего туда не пишет, пока вы не решите.`,
      },
      outside: (client: string) =>
        `Ждёт: ${client} работает с этим аккаунтом вне ${appName}. Закройте его там.`,
      unnamed: "Агент без имени",
      removeFirst: `Это ${appName} не открывает и заменить не может. Уберите сами:`,
      restore: `Вернуть копию ${appName}`,
      askRestore: (label: string) =>
        `Вернуть копию ${appName} в аккаунт «${label}»? Всё, что изменили в этих файлах и папках, пропадёт: ${appName} этого не сохраняет.`,
      askRestoreAgain:
        "Файлы снова изменились, поэтому копия не вернулась. Вот что изменено сейчас.",
      restoreBusy:
        "Копия не вернулась. Закройте всех агентов этого аккаунта и попробуйте снова.",
      failed: (reason: string | null) =>
        reason === "rulesync"
          ? "Не удалось подготовить копию. Если скачивались Node и Rulesync, проверьте соединение."
          : "Не удалось записать копию в папку аккаунта.",
      retry: "Попробовать снова",
      refusedFolder: "Папку",
      refusedWhy: "выбрать нельзя:",
      refused: {
        gone: "её нет на месте.",
        unreadable: "её не удаётся прочитать.",
        client_home: `в ней работает программа агента или сам ${appName}. Выберите свою папку.`,
        nothing_there:
          "в ней нет навыков и правил, которые можно скопировать. Они ищутся внутри неё, в папках skills и rules.",
        other_folders:
          "настройки Rulesync в ней читают и другие папки. Выберите папку, в которой лежат сами навыки и правила.",
      },
      copyFailed: `${appName} не удалось прочитать или записать свою копию ваших навыков и правил.`,
      noPrevious: "Более ранней версии нет.",
    },
    generator: {
      title: "Кто обновляет эту папку?",
      signs: {
        source: (folder: string, program: string | undefined) =>
          `Rulesync настроен обновлять файлы ${program ?? "программы"}. Папка настроек: ${folder}`,
        fence: (file: string) =>
          `В ${file} есть строка, которую Rulesync оставляет в своих файлах`,
        hooksLock: (file: string) =>
          `Рядом с ${file} лежит служебный файл Rulesync`,
        homeLink: (folder: string) =>
          `Некоторые файлы здесь ведут в папку другого аккаунта: ${folder}`,
        outsideLink: "Некоторые файлы здесь ведут за пределы этой папки",
      },
      question: "Кто будет обновлять правила и навыки",
      keep: "Оставить как есть",
      layer: `Добавить слой ${appName}`,
      handover: `Передать выбранное ${appName}`,
      afterRegister:
        "Ваши настройки сохранятся. Изменить способ обновления правил и навыков можно в деталях аккаунта.",
      keepNote: `Ваш инструмент продолжит обновлять эту папку. ${appName} не меняет её файлы.`,
      source: "Источник Rulesync",
      otherFolder: "Папка с настройками Rulesync",
      findSource: "Найти источник",
      layerNote: `Ваш Rulesync продолжит обновлять папки программ. При следующем запуске Rulesync прочитает навыки и правила ${appName}. Если имена совпадут, сохранятся ваши файлы.`,
      layerAssumes: (file: string, folder: string) =>
        `Настройка подходит, если ваш Rulesync использует ${file} и запускается из ${folder}.`,
      manual: `Подготовьте слой ${appName} и добавьте настройку inputRoots в файл, который использует ваш Rulesync.`,
      blockers: {
        roots: "В настройках нужен явный список абсолютных путей к источникам.",
        another_config:
          "В папке несколько файлов, которые Rulesync может использовать как основной.",
        local_file: "Файл локальных настроек уже существует.",
        global: "В одном из файлов задан глобальный режим.",
        version:
          "Не удалось подтвердить, что ваша версия Rulesync поддерживает эту настройку.",
        layer_named: `В настройках уже указан слой ${appName}.`,
      },
      layerState: {
        written:
          "Слой добавлен. Файлы обновятся при следующем запуске вашего Rulesync.",
        shown:
          "Слой готов. Добавьте настройку выше до следующего запуска Rulesync.",
        other_source: "Сначала отключите слой для другого файла настроек.",
        remove_line:
          "Слой очищен. Удалите его из inputRoots в указанном ниже файле.",
        off: "Слой отключён.",
        checked: "Проверка слоя завершена.",
      },
      checkLayer: "Проверить папки программ",
      layerNodeDownloadFailed: `${appName} не смог проверить папки программ, потому что не удалось скачать Node.`,
      itemState: {
        present: "На месте",
        owner: "Используется ваш файл",
        changed: "Другое содержимое",
        missing: "Ждёт запуска вашего Rulesync",
        unverified: "Не удалось проверить",
        next_run: "Уйдёт при следующем запуске Rulesync",
        remnant: (program: string | undefined) =>
          `Может остаться в папке ${program ?? "программы"}`,
      },
      remnants:
        "После отключения слоя созданные им файлы могут остаться. Их удалит ваш Rulesync, если у него включено удаление. Иначе их можно удалить вручную.",
      prepare: "Подготовить слой и показать настройку",
      disable: "Отключить слой",
      handoverNote: `Выберите файлы или части настроек, которые будет обновлять ${appName}. Ваш источник Rulesync останется на своём месте.`,
      preview: "Посмотреть файлы",
      noTargets: "Нет подходящих файлов для передачи.",
      scope: {
        adopted_home: (program: string | undefined) =>
          `В этой папке ${program ?? "программы"}`,
        plain_home_sidecar: (program: string | undefined) =>
          `Настройки ${program ?? "программы"} вне этой папки`,
        user_shared: "Общие настройки программ агентов в домашней папке",
      },
      kind: { file: "Файл", dir: "Папка навыка", key: "Запись в настройках" },
      bytes: (size: number) => `${size} байт`,
      blocked: "Остаётся у текущего инструмента",
      same: `${appName} создаёт такое же содержимое`,
      differs: `${appName} создаёт другое содержимое`,
      leftOut: "Останется у вашего Rulesync",
      stopFirst: `Прежде чем подтвердить, отключите обновление выбранных файлов и записей в Rulesync, в том числе по расписанию. ${appName} не может сделать это за вас.`,
      confirm: `Выбранные файлы и записи будет обновлять только ${appName}`,
      saved: {
        written: `Передача сохранена. ${appName} записал выбранные файлы и записи.`,
        unwritten: "Передача сохранена, но файлы пока не записаны.",
        unnamed: "Передача сохранена.",
      },
      /** What an account's row says until the files handed over are written. */
      state: {
        waiting: (client: string) =>
          `Навыки и правила ещё не записаны: с этим аккаунтом работает ${client}. Закройте его, и ${appName} запишет их сам.`,
        failed: {
          rulesync: `${appName} не смог подготовить навыки и правила для этой папки. Если скачивались Node и Rulesync, проверьте соединение.`,
          io: `${appName} не смог записать навыки и правила в эту папку. Проверьте, открыта ли она для записи и есть ли место на диске.`,
          link: `${appName} не записал навыки и правила: на месте файла или папки стоит ссылка, а по ссылкам он не пишет. Уберите её и попробуйте снова.`,
          source_changed: `Ваш источник Rulesync изменился после просмотра файлов, поэтому ${appName} ничего не записал в эту папку. Посмотрите файлы ещё раз и передайте их заново.`,
          other: `${appName} не записал навыки и правила в эту папку.`,
        },
        reviewAgain: "Посмотреть файлы заново",
        changed: `Файлы, которые обновляет ${appName}, изменились без него. ${appName} больше не пишет туда, чтобы не стереть эти изменения.`,
      },
      working: "Проверяем настройки…",
      changed:
        "Настройки изменились. Просмотрите файлы ещё раз перед подтверждением.",
      failed: "Не удалось подготовить изменение.",
    },
    /** ADE-730: Qwen Code and OpenCode subscriptions, whose use is never measured. */
    unasked: {
      share: `Для этого аккаунта задан предел проекта, а его лимиты ${appName} узнать не может. Уберите предел в «Настройках» проекта или выберите другой аккаунт.`,
      ceiling: `Для этого аккаунта задан предел, а его лимиты ${appName} узнать не может. Снимите предел в настройках аккаунта или выберите другой аккаунт.`,
    },
    unmeasured: {
      note: (client: string) =>
        `${appName} не может измерить расход подписки ${client}, поэтому потолка здесь нет.`,
      pause: "Пауза: не запускать новые сессии.",
      pauseNote: `Работающего агента ${appName} не остановит.`,
      standing: (percent: number) =>
        `Стоит потолок ${percentOf(percent)}. Проверить его нельзя, поэтому новые сессии не запускаются.`,
      remove: "Убрать потолок",
      lifted: "Потолок убран. Запустите ещё раз.",
      refused: (percent: number, client: string) =>
        `На аккаунте стоит потолок ${percentOf(percent)}, а расход ${client} ${appName} измерить не может: новые сессии не запускаются.`,
      reason: (client: string) =>
        `на нём стоит потолок, а расход ${client} ${appName} измерить не может`,
      ceiling: (percent: number) =>
        `Потолок ${percentOf(percent)}: расход не измерить, новые сессии не запускаются`,
      startReason: "на нём стоит потолок, который нечем проверить",
      notSet: "Потолок здесь задать нельзя, только паузу.",
      leftOut: (names: string) =>
        `Предел не учитывает: ${names}. Расход Qwen Code и OpenCode ${appName} измерить не может и сам эти аккаунты не выбирает.`,
      row: `Предел проекта этот аккаунт не учитывает. Сам ${appName} его не выбирает.`,
      notCounted: "не учитывается",
      maximum: (client: string) =>
        `Максимум на этом аккаунте не проверяется: расход ${client} не измерить.`,
      zero: (clients: readonly string[]) =>
        `Предел ${percentOf(0)} не остановит работающего агента ${[clients.slice(0, -1).join(", "), ...clients.slice(-1)].filter(Boolean).join(" или ")}. Остановите его сами.`,
    },
    ceiling: {
      title: "Потолок подписки",
      percent: "Потолок подписки (%)",
      none: "Без потолка",
      hint: "Оставьте поле пустым, чтобы убрать потолок.",
      note: `Когда расход подписки по любому из её лимитов доходит до потолка, ${appName} не запускает на ней новые сессии, а работающие останавливает в конце хода. Чтобы снять потолок, поднимите или уберите его.`,
    },
    /** ADE-75: the gates' state (accounts.md 4.4). */
    gate: {
      ceilingReached: (limit: number, reset: string | null) =>
        reset
          ? `Потолок ${percentOf(limit)} достигнут, сброс ${at(reset)}`
          : `Потолок ${percentOf(limit)} достигнут`,
      ceilingUnknown: (limit: number) =>
        `Потолок ${percentOf(limit)}: расход неизвестен, новые сессии не запускаются`,
      ceilingUsed: (limit: number, used: number) =>
        `Потолок ${percentOf(limit)}, ${quota.used(used)}`,
      ceilingUnread: (limit: number) =>
        `Потолок ${percentOf(limit)}, расход неизвестен`,
      shareReached: (limit: number, reset: string | null) =>
        reset
          ? `Предел проекта ${percentOf(limit)} исчерпан, сброс ${at(reset)}`
          : `Предел проекта ${percentOf(limit)} исчерпан`,
      shareUnknown: (limit: number) =>
        `Предел проекта ${percentOf(limit)}: расход неизвестен, новые сессии не запускаются`,
      overflowExceeded: (limit: number, reset: string | null) =>
        reset
          ? `Порог ${percentOf(limit)} для резервного списка превышен, сброс ${at(reset)}`
          : `Порог ${percentOf(limit)} для резервного списка превышен`,
      vendorLimitReached: (reset: string | null) =>
        reset
          ? `Лимит подписки исчерпан, сброс ${at(reset)}`
          : "Лимит подписки исчерпан",
      /** ADE-1143: adehq holds work of its own below the vendor's stop. */
      startBoundReached: (used: number, reset: string | null) =>
        reset
          ? `Лимит почти исчерпан: ${percentOf(used)}, сброс ${at(reset)}`
          : `Лимит почти исчерпан: ${percentOf(used)}`,
      /** ADE-1024: nothing starts the agent, and the limit is over: read, or only by its time. */
      limitHasReset: "Лимит сброшен. Запустите агента сами.",
      resetTimePassed: "Время сброса лимита прошло. Запустите агента сами.",
      startAfterReset: "adehq сам не продолжит: запустите агента после сброса.",
      startWhenLimitFree:
        "adehq сам не продолжит: запустите агента, когда лимит освободится.",
      /** ADE-710: the stop waits for a command that the agent left running. */
      waitsForCommand: (until: string) =>
        `Агент ждёт свою фоновую команду, ${appName} остановит его не позже ${moment(until)}.`,
      used: (
        percent: number,
        limit: number | null,
        period: string | null = null,
      ) => projectUsed(percent, limit, period, false),
      unknown: "расход неизвестен",
    },
    project: {
      title: "Аккаунты проекта",
      order: `При запуске из проекта ${appName} берёт первый аккаунт в списке для каждой программы.`,
      autoMove: "Автоматически переносить сессии",
      autoMoveNote:
        "При подтверждённом лимите переносит сессию на другую подписку из аккаунтов проекта без доплат.",
      share: "Предел проекта",
      shareChanged: (share: string) => `Предел проекта: ${share}.`,
      preferred: "Предпочтительные аккаунты",
      sharePercent: "Предел проекта (%)",
      shareHint: "Оставьте поле пустым, чтобы убрать предел.",
      accountingNote:
        "Когда расход проекта на аккаунте доходит до этого предела, новые сессии проекта там не запускаются, а работающие останавливаются в конце хода. Другие проекты продолжают работать.",
      shares: "Текущий расход проекта",
      sharesNote: `Расход проекта включает и расход этого аккаунта вне ${appName}: он делится между проектами пропорционально их расходу в ${appName}.`,
      allLimits: "Без предела",
      empty: "Предпочтительные аккаунты не выбраны.",
      loading: "Загружаем аккаунты проекта…",
      updating: "Обновляем настройки, пока менять их нельзя.",
      retry: "Повторить",
      choose: "Выберите аккаунт",
      add: "Добавить аккаунт",
      up: "Выше",
      down: "Ниже",
      remove: "Убрать",
      upAccount: (name: string) => `Поднять ${name} в списке`,
      downAccount: (name: string) => `Опустить ${name} в списке`,
      removeAccount: (name: string) => `Убрать ${name} из проекта`,
      cap: "Бюджет",
      amount: "Сумма",
      amountProblem: {
        format: (example: string) =>
          `Введите сумму цифрами, например ${example}.`,
        zero: "Сумма должна быть больше нуля.",
        digits: (currency: string, digits: number) =>
          digits === 0
            ? `Для ${currency} введите целую сумму, без дробной части.`
            : `Для ${currency} введите не больше ${digits} знаков после запятой.`,
        large: (largest: string) =>
          `Слишком большая сумма. Введите не больше ${largest}.`,
      },
      currency: "Код валюты",
      period: "Период",
      periods: { day: "в день", week: "в неделю", month: "в месяц" },
      capSummary: (amount: string, currency: string, period: string) =>
        `бюджет\u00a0${amount}\u00a0${currency} ${period}`,
      capNote: `${appName} пока только сохраняет бюджеты. Контроль расходов появится позже.`,
      changed:
        "Настройки аккаунтов изменились. Отмените правку и откройте её снова, чтобы загрузить новые настройки.",
      save: "Сохранить аккаунты проекта",
    },
    title: "Аккаунты агентов",
    lead: "Настройки, история и вход каждого аккаунта хранятся в его папке. Новая вкладка adehq получает для каждой программы аккаунт проекта или аккаунт по умолчанию. Если аккаунта нет, его папка недоступна или вход не выполнен либо истёк, вкладка откроется без этого аккаунта. Программа возьмёт папку из вашего окружения, как в обычном терминале.",
    detect: "Найти снова",
    detecting: "Ищем программы агентов и их папки…",
    looking: "Ищем…",
    detectFailed: "Не удалось проверить программы агентов и их папки.",
    openCode2Description:
      "Текущая версия OpenCode, для новых настроек и плагинов OpenCode 2.",
    openCode2Off:
      "Создание картинок и видео, автоматизации OpenCode и публикация файлов в OpenCode Console в adehq выключены.",
    openCode2Search:
      "При первом поиске в интернете OpenCode сам спросит в своей вкладке: разрешить поиск, выбрать сервис или выключить его. Если не ответить за минуту, этот поиск отменится. Слова разрешённого поиска уходят в сторонний сервис: его выберет OpenCode, если вы не выбрали сами.",
    openCode2Pending: "Настройка аккаунтов станет доступна после проверки.",
    openCodeNeedsAccount:
      "Сначала добавьте аккаунт OpenCode: «Настройки» → «Аккаунты».",
    openCode2SignIn:
      "Остался один шаг, вход: откроется терминал, в нём вы выберете поставщика моделей и войдёте. Для модели на этом компьютере вход не нужен.",
    openCode2KeySignIn:
      "Остался один шаг, вход: откроется терминал, в нём вы выберете поставщика моделей и введёте ключ.",
    openCode2FinishSignIn:
      "Выберите поставщика в терминале, затем войдите в браузере или введите его ключ. Терминал завершится сам.",
    clients: {
      open_code2: "OpenCode 2",
      claude_code: "Claude Code",
      codex: "Codex",
      qwen_code: "Qwen Code",
      antigravity: "Antigravity",
    },
    installed: (version: string | null) =>
      version ? `Установлен, версия ${version}` : "Установлен",
    notInstalled: "Не установлен",
    install: "Как установить",
    none: "Аккаунтов пока нет.",
    noDefault: (program: string | undefined) =>
      `Аккаунта по умолчанию нет. Если для проекта аккаунт не выбран, новые вкладки откроются без аккаунта ${program ?? "программы агента"}. Сделайте один из аккаунтов аккаунтом по умолчанию.`,
    isDefault: "По умолчанию",
    facts: {
      home: "Папка",
      signIn: "Вход",
      billing: "Оплата",
      projection: "Навыки и правила",
      quota: "Квота",
      history: "История сессий",
    },
    /** S10-j: what Qwen Code's accounts show (accounts.md 1.8, 4.5, 5.5). */
    qwen: {
      quotaUsed:
        "Квота подписки исчерпана: Qwen Code сообщил об этом. Когда она обновится, adehq не видит. Пометка пропадёт после следующего успешного запроса на этом аккаунте.",
      quotaFact: (reported: string) =>
        `Квота подписки исчерпана: Qwen Code сообщил об этом ${moment(reported)}. Когда она обновится, adehq не видит. Пометка пропадёт после следующего успешного запроса на этом аккаунте.`,
      historyOwn:
        "в самой папке аккаунта; перенос сессии из такой папки не поддерживается",
      historyShared: "в общей папке adehq для Qwen Code",
      finishSignIn:
        "В терминале введите /auth и выберите вход через Qwen OAuth, завершите вход в браузере, затем выйдите из Qwen Code командой /quit: после этого adehq проверит папку.",
    },
    location: {
      client_default: (program: string | undefined) =>
        `стандартная папка ${program ?? "программы"}`,
      ade: "папка, созданная adehq",
      elsewhere: "своя папка",
    },
    homeState: {
      missing:
        "Папки нет на диске: новые вкладки откроются без этого аккаунта. Верните папку на место или уберите эту запись.",
      not_a_directory:
        "По этому пути теперь файл, а не папка: новые вкладки откроются без этого аккаунта. Верните папку на место или уберите эту запись.",
      changed:
        "По этому пути теперь другая папка: так бывает после переезда на новый диск или восстановления из копии. Агенты на этом аккаунте не запускаются и лимиты не читаются, пока вы не подтвердите, что аккаунт тот же.",
    },
    /** In the chip's place, so no green sign-in stands beside such a folder. */
    homeChip: {
      missing: "Папки нет",
      not_a_directory: "Вместо папки файл",
      changed: "Папка заменена",
    },
    sameAccount: "Это тот же аккаунт",
    anotherAccount:
      "Если аккаунт другой, уберите эту запись и добавьте папку заново.",
    anotherPerson: (there: string, own: string) =>
      `Сейчас в папке вошёл ${there}, а аккаунт записан на ${own}.`,
    checkingFolder: "Проверяем вход в этой папке",
    signIn: {
      signed_in: "Вход выполнен",
      signed_out: "Вход не выполнен",
      expired: "Вход истёк",
      configured: "Вход настроен",
      unknown: "Вход не проверен",
    },
    kind: {
      subscription: "Подписка",
      api_key: "Ключ API, оплата по использованию",
      prepaid: "Предоплата, кредиты куплены заранее",
    },
    overage: {
      none: "сверх подписки не тратит",
      possible: "может тратить сверх подписки",
      unknown: "траты сверх подписки не проверены",
    },
    projection: {
      ade: "пишет adehq",
      external: "пишет другая программа",
      none: "ведёте вы сами, adehq туда не пишет",
    },
    makeDefault: "Сделать по умолчанию",
    makeDefaultLabel: (label: string) => `Сделать по умолчанию: ${label}`,
    paidDefault: (label: string) =>
      `Сейчас по умолчанию «${label}», этот аккаунт платный.`,
    edit: "Изменить",
    editLabel: (label: string) => `Изменить: ${label}`,
    remove: "Убрать из adehq",
    removeLabel: (label: string) => `Убрать из adehq: ${label}`,
    more: (label: string) => `Действия: ${label}`,
    details: (label: string) => `Подробнее: ${label}`,
    addMenu: (client: string) => `Добавить аккаунт ${client}`,
    confirmRemove: (label: string, path: string) =>
      `Убрать «${label}» из adehq? Папка ${path}, история и вход в ней останутся. Аккаунт можно будет добавить снова.`,
    confirmRemoveButton: "Да, убрать",
    removeImpact: {
      single: (project: string) =>
        `Агенты проекта «${project}» останутся без аккаунта.`,
      multiple: "Агенты останутся без аккаунта в этих проектах:",
      more: (count: number) => `и ещё ${numbers.format(count)}`,
      checking: "Проверяем, в каких проектах используется этот аккаунт…",
      incomplete:
        "Не удалось проверить все проекты, где используется этот аккаунт.",
    },
    cancel: "Отмена",
    removing: "Убираем аккаунт",
    settingDefault: "Меняем аккаунт по умолчанию",
    signInButton: "Войти",
    /** ADE-664: under an account in the wizard. */
    signInLeft: "Остался вход в аккаунт.",
    checkSignIn: "Проверить вход",
    /** ADE-749: the check came back with the time of the one before. */
    noNewAnswer: (client: string) =>
      `${client} пока не дал нового ответа. Проверьте ещё раз через минуту.`,
    /** ADE-967: nobody was asked who is signed in, because of this settings file. */
    settingsInTheWay: {
      unreadable: (path: string) =>
        `Не проверено: adehq не может прочитать файл настроек ${path}. Исправьте или уберите его и проверьте ещё раз.`,
      names_key: (path: string) =>
        `В файле настроек ${path} задан ключ API, и работу на этом аккаунте оплачивает он. Чтобы платила подписка, уберите ключ и проверьте вход ещё раз.`,
      names_key_command: (path: string) =>
        `В файле настроек ${path} указана команда, которая выдаёт ключ API, и работу на этом аккаунте оплачивает этот ключ. Чтобы платила подписка, уберите команду и проверьте вход ещё раз.`,
    },
    checkClientMissing: (client: string) =>
      `${client} не найден на этом компьютере.`,
    openingSignIn: "Открываем терминал для входа",
    checkingSignIn: "Проверяем вход",
    signInOnHost: "Вход выполняется на компьютере, где работает adehq.",
    signInTerminal: (label: string) => `Терминал входа: ${label}`,
    signInResult: {
      confirmed: "Вход выполнен, можно запускать агентов.",
      incomplete: "Вход не завершён",
      previous: "Вход не завершён. Прежний вход остался.",
      active: "Вход не завершён. В аккаунте есть действующий вход.",
      retry: "Войти ещё раз",
    },
    finishSignIn: "Завершите вход в браузере.",
    found: {
      title: "Найденные папки",
      offer: (count: number) => `Найдено папок: ${count}. Добавить?`,
      client_default: (program: string | undefined) =>
        `стандартная папка ${program ?? "программы"}`,
      environment: (variable: string) => `из переменной ${variable}`,
      scan: "найдена поиском по вашим папкам",
      generator: (name: string) => `Похоже, сюда пишет ${name}`,
      check: "Проверить вход",
      checkLabel: (path: string) => `Проверить вход в папке ${path}`,
      checking: "Проверяем, в какой аккаунт выполнен вход в этой папке…",
      checkFailed: (program: string | undefined) =>
        `Не удалось проверить вход: от ${program ?? "программы агента"} нет ответа`,
      notChecked: "Вход в ней не проверен",
      asking: "Проверяем…",
      noAnswer: "Не ответил",
      toggle: (count: number) => `Найдено: ${count}`,
      about: "О найденных и новых папках",
      codexWritesAll:
        "«Проверить вход» запускает Codex в папке: он запишет в неё свои служебные файлы (базы состояния и журналы).",
      shared:
        "Если папкой пользуется и другая программа, в ней останутся настройки и хуки той программы. adehq добавляет свои при каждом запуске.",
      newLast:
        "Новая папка начнётся без входа: в ней придётся входить заново. Сначала добавьте найденную.",
      partial:
        "Поиск остановился по времени, найдены не все папки. Нажмите «Найти снова».",
      add: "Добавить",
      addLabel: (path: string) => `Добавить папку ${path}`,
    },
    generators: { rulesync: "Rulesync", unknown: "другая программа" },
    addHome: "Добавить папку",
    /** ADE-664: under it in the wizard. */
    addHomeHint: (program: string | undefined) =>
      program
        ? `Если настройки ${program} уже находятся в другой папке.`
        : "Если настройки программы уже находятся в другой папке.",
    newAccount: "Новый аккаунт",
    form: {
      registerTitle: (client: string) => `Добавить папку ${client}`,
      createTitle: (client: string) => `Новый аккаунт ${client}`,
      editTitle: (label: string) => `Изменить «${label}»`,
      path: (program: string | undefined) =>
        `Абсолютный путь к папке ${program ?? "программы"}`,
      label: "Название",
      labelHint: "Как аккаунт называется в adehq, до 80 символов.",
      labelOptional: (example: string) => `Пусто: «${example}».`,
      kind: "Как оплачивается",
      overage: "Может ли аккаунт тратить деньги сверх подписки",
      overageChoice: {
        unknown: "Не проверено",
        none: "Проверено: нет кредитов и баланса для оплаты сверх подписки, автопополнение и оплата сверх лимита выключены",
        possible: "Может тратить сверх подписки",
      },
      overageNote:
        "Проверьте это в настройках аккаунта у поставщика. adehq переносит сессии только на аккаунты с ответом «Проверено».",
      keyNote:
        "adehq не хранит ключи. После добавления настройте ключ в папке аккаунта по шагам поставщика, они будут в карточке аккаунта.",
      openCodeKeyNote:
        "adehq не хранит ключи. После добавления нажмите «Войти» и введите ключ в терминале: его сохранит сам OpenCode.",
      /** A folder whose client says that it is signed in with a key. */
      keySetNote: "adehq не хранит ключи. Ключ уже настроен в этой папке.",
      pickTitle: (program: string | undefined) =>
        `Папка ${program ?? "программы"}`,
      alreadySignedIn:
        "В этой папке вход уже выполнен: входить заново не нужно.",
      createNote: (program: string | undefined) =>
        program
          ? `adehq создаст для аккаунта пустую папку в своей папке данных. ${program} запишет туда настройки при первом запуске и входе.`
          : "adehq создаст для аккаунта пустую папку в своей папке данных. Программа запишет туда настройки при первом запуске и входе.",
      projection: "Кто пишет навыки и правила в эту папку",
      projectionChoice: {
        none: "Вы сами, adehq туда не пишет",
        external: "Другая программа, например Rulesync; adehq туда не пишет",
        ade: "adehq",
      },
      soleWriter:
        "adehq будет единственной программой, которая пишет навыки и правила в эту папку. Если туда пишет и другая программа, они будут затирать изменения друг друга.",
      hints: "Что adehq нашёл в папке:",
      noHints: "Следов другой программы adehq не нашёл.",
      notChecked: "Эту папку adehq не проверял на следы других программ.",
      hintsNote:
        "Это только подсказки: они не доказывают ни что другая программа там есть, ни что её нет.",
      confirmSoleWriter:
        "Ни Rulesync, ни другие программы больше не пишут в эту папку",
      makeDefault: "Сделать аккаунтом по умолчанию",
      register: "Добавить",
      create: "Создать",
      save: "Сохранить",
      registering: "Добавляем аккаунт",
      creating: "Создаём аккаунт",
      saving: "Сохраняем аккаунт",
      restored: (label: string, billing: string, projection: string) =>
        `Аккаунт «${label}» снова в списке. Оплата: ${billing}. Навыки и правила: ${projection}.`,
    },
    claude: {
      subscription:
        "Входите в этой папке аккаунтом подписки Claude (claude.ai).",
      console:
        "Не выбирайте вход через Console. Рекомендованный там вход без ключа хранит профиль Anthropic вне папки аккаунта, и adehq не сможет держать два таких аккаунта раздельно. Ещё этот вход выходит из всех аккаунтов claude.ai на компьютере, так что другой аккаунт может остаться без входа.",
      ownConsole:
        "Аккаунт Console, который вы сами настроили вне adehq, добавьте с оплатой «Ключ API».",
    },
    steps: {
      signIn: "Как войти",
      key: "Как настроить ключ",
      run: "Выполните в терминале:",
      runOnHost: "Выполните в терминале на компьютере, где работает adehq:",
      qwenAuth: "В Qwen Code выполните /auth и выберите способ входа.",
      qwenKey: "В Qwen Code выполните /auth и выберите ключ API.",
      claudeKey:
        "Ключ Claude Console настраивается по инструкции Anthropic: в вашем окружении или в настройках этой папки.",
      antigravityKey:
        'В settings.json этой папки укажите "modelProvider": "gemini", а ключ задайте переменной GEMINI_API_KEY в своём окружении.',
      antigravitySwitch:
        "Чтобы сменить аккаунт, выполните /logout в agy и войдите снова.",
      vendor: "Инструкция поставщика",
    },
    antigravity: {
      proof: antigravityProof,
      fixed:
        "У Antigravity одна папка на пользователя системы, ~/.gemini/antigravity-cli, и adehq не может создать для него другую.",
      install: "Установите Antigravity CLI по инструкции Google.",
      signIn: "Запустите agy в терминале и войдите в браузере.",
      add: "Нажмите «Найти снова» и добавьте найденную папку.",
      single:
        "У Antigravity может быть только один аккаунт. Чтобы сменить его, выполните /logout в agy и войдите снова.",
    },
    installClient: {
      button: "Установить",
      offerTitle: (client: string) => `Установка: ${client}`,
      fetch: (host: string) =>
        `adehq скачает установщик с ${host} и запустит его без изменений от вашего имени, без прав администратора.`,
      command: "Команда",
      otherHosts: (hosts: string) =>
        `Сам установщик может загрузить файлы ещё с ${hosts}.`,
      files: "Файлы попадут в",
      profile: {
        none: "Установщик не меняет профиль вашей оболочки.",
        shell_profile:
          "Установщик допишет строку в профиль вашей оболочки. adehq его не трогает.",
        user_path:
          "Установщик добавит свою папку в PATH пользователя. adehq его не трогает.",
      },
      profileFiles: (files: string) =>
        `Установщик допишет строку PATH в ${files}. adehq эти файлы не трогает.`,
      notes: {
        alibaba_bucket:
          "Файлы могут прийти из хранилища Alibaba Cloud в Ханчжоу: это собственный адрес производителя.",
        windows_sandbox_admin:
          "Настройка песочницы Codex в Windows требует прав администратора. Её выполняете вы, adehq её не запускает.",
        needs_secret_service:
          "Для входа в Antigravity нужна запущенная и разблокированная служба секретов системы.",
        clears_quarantine:
          "Установщик сам снимает с программы метку карантина macOS. adehq этого не делает.",
      },
      noSignIn:
        "adehq не выполняет вход: аккаунт добавляется отдельно, после установки.",
      confirm: "Установить",
      cancel: "Отмена",
      state: {
        downloading: "Скачиваем установщик…",
        running: "Установщик работает…",
        detecting: (program: string | undefined) =>
          program
            ? `Проверяем, установлен ли ${program}…`
            : "Проверяем, установлена ли программа агента…",
        succeeded: "Установка завершена",
        failed: "Установка не удалась",
      },
      output: "Вывод установщика",
      outputCut: "Показан только конец вывода.",
      noOutput: "Установщик пока ничего не вывел.",
      done: (program: string, version: string | null) =>
        version
          ? `Установлен: ${program}, версия ${version}`
          : `Установлен: ${program}`,
      doneNote: (program: string | undefined) =>
        `adehq запускает ${program ?? "программу агента"} по полному пути. Чтобы запустить программу в обычном терминале, откройте новый терминал. Установщик мог изменить профиль оболочки.`,
      failed: {
        download_failed: (detail: string | null) =>
          detail
            ? `Не удалось скачать установщик (${detail}).`
            : "Не удалось скачать установщик.",
        spawn_failed: (detail: string | null) =>
          detail
            ? `Не удалось запустить установщик (${detail}).`
            : "Не удалось запустить установщик.",
        exit_nonzero: (code: number | null) =>
          code === null
            ? "Установщик завершился с ошибкой."
            : `Установщик завершился с кодом ${code}.`,
        timed_out: "Установщик работал дольше 10 минут, и его остановили.",
        not_found_after: (program: string | undefined) =>
          `Установщик завершил работу, но adehq не нашёл ${program ?? "программу агента"}. Вывод установщика ниже.`,
      },
      /** The core's own words for what failed, by the phrase it sends. */
      details: {
        "timed out": "время ожидания истекло",
        "could not connect": "нет соединения",
        "refused a redirect":
          "перенаправление не на адрес поставщика или слишком много перенаправлений",
        "a host that is not the vendor's": "адрес не принадлежит поставщику",
        "the request failed": "запрос не удался",
        "no web client": "нет веб-клиента",
        "the script is larger than 2 MiB": "скрипт больше 2 МиБ",
        "an empty answer": "пустой ответ",
        "the script could not be saved": "скрипт не удалось сохранить",
        "the environment could not be read": "не удалось прочитать окружение",
        "the shell was not found": "не найдена оболочка",
        "the installer could not be started": "процесс не запустился",
      } as Partial<Record<string, string>>,
      close: "Закрыть",
      steps: (program: string | undefined) =>
        `Установка ${program ?? "программы"}`,
    },
    errors: {
      already_exists: "Эта папка уже добавлена как аккаунт",
      home_taken: "Эту папку уже использует аккаунт другой программы агента",
      home_not_a_directory: "По этому пути файл, а не папка",
      single_account_client: "У Antigravity может быть только один аккаунт",
      projection_needs_confirm:
        "Подтвердите, что другие программы не пишут в эту папку",
      home_fixed:
        "Antigravity работает только со своей стандартной папкой ~/.gemini/antigravity-cli",
      in_use:
        "Аккаунт используют работающие терминалы. Завершите их и повторите.",
      install_running: (program: string | undefined) =>
        `Установка ${program ?? "программы"} уже идёт`,
      install_elevated:
        "adehq запущен с правами администратора и не станет запускать установщик. Запустите adehq от своего пользователя.",
      client_installed: (program: string | undefined) =>
        program
          ? `${program} уже установлен`
          : "Программа агента уже установлена",
      profile_retired:
        "Эту папку уже заняла другая запись аккаунта. Уберите лишнюю запись.",
    },
    start: {
      title: "Аккаунты для запуска",
      missing: (client: string) => `Нет аккаунта ${client}`,
      add: "Добавить",
      account: (client: string, label: string, by: string) =>
        `${client}: «${label}», ${by}`,
      none: (client: string) =>
        `Для ${client} нет аккаунта. Программа возьмёт папку из вашего окружения.`,
      notInstalled: (client: string, button: string) =>
        `${client} не установлен. Кнопка «${button}» не сможет запустить программу.`,
      unusable: (client: string, label: string, reason: string) =>
        `Вкладка откроется без аккаунта «${label}» для ${client}. Причина: ${reason}. Программа возьмёт папку из вашего окружения.`,
      hint: {
        account: (label: string, by: string) => `«${label}», ${by}`,
        none: "Аккаунта нет. Программа возьмёт папку из вашего окружения.",
        notInstalled: "Программа не установлена.",
        unusable: (label: string, reason: string) =>
          `Вкладка откроется без аккаунта «${label}». Причина: ${reason}. Программа возьмёт папку из вашего окружения.`,
        failed: "Не удалось узнать аккаунт.",
      },
      resolvedBy: {
        explicit: "выбран для запуска",
        role: "аккаунт роли",
        project: "аккаунт проекта",
        client_default: "по умолчанию",
      },
      reasons: {
        home_missing: "папки аккаунта нет",
        home_changed: "папку аккаунта заменили",
        own_home: "это ваша собственная папка OpenCode",
        signed_out: "вход не выполнен",
        expired: "вход истёк",
        client_not_installed: "программа не установлена",
      } as Partial<Record<string, string>>,
      unknownAccount: "аккаунт удалён",
      failed: (client: string) => `${client}: не удалось узнать аккаунт`,
    },
    tab: (entries: string) => `Аккаунты вкладки: ${entries}`,
    tabEntry: (client: string, label: string) => `${client} «${label}»`,
    /** The tab row's control and its list (ADE-73 review B2). */
    tabToggle: "Аккаунты",
    tabTitle: "Аккаунты вкладки",
    tabNone: (client: string) =>
      `Вкладка открыта без аккаунта ${client}. Программа использует папку из вашего окружения.`,
    tabSkipped: (client: string, label: string, reason: string) =>
      `${client}: без аккаунта. «${label}» пропускается, ${reason}`,
    tabLater: (client: string, label: string) =>
      `${client}: без аккаунта. Новая вкладка получит «${label}»`,
  },
  catalogue: {
    title: "Навыки и MCP",
    intro:
      "Один набор навыков, правил и MCP-серверов для агентов всех проектов. Ваши Rulesync и Basic Memory остаются главными, adehq добавляет своё.",
    demo: "Демо-данные: выбор живёт до перезагрузки и ничего не записывает.",
    /** Onboarding recommendations: each adds a few catalogue items. */
    bundles: {
      dev: "Разработка",
      design: "Дизайн и Figma",
      games: "Игры",
      reports: "Отчёты и язык",
    } as Record<string, string>,
    found: {
      title: "Найдено на компьютере",
      rulesync: (version: string | null) =>
        version ? `Rulesync ${version}` : "Rulesync, версия неизвестна",
      rulesyncText: (source: string, homes: string) =>
        `Источник ${source}, пишет ${homes}.`,
      noRulesync: "Rulesync не найден",
      noRulesyncText:
        "Навыки и правила adehq пишет только в папки аккаунтов, которые создал сам.",
      memory: (version: string | null) =>
        version ? `Basic Memory ${version}` : "Basic Memory, версия неизвестна",
      memoryText: (dir: string, projects: number) =>
        `Настройки ${dir}, проектов: ${String(projects)}.`,
      unverified:
        "Проверена только версия 1.1.0, поэтому память будет во встроенной копии. Вашу adehq не обновляет и не меняет.",
      noMemory: "Basic Memory не найден",
      noMemoryText: "Память будет во встроенной копии adehq.",
      ownServer: (name: string, homes: string) =>
        `Ваш сервер ${name} в ${homes}`,
      ownServerText:
        "Остаётся как есть: adehq его не выключает и не меняет. Агенты увидят и его, и память adehq.",
      layerShort: {
        off: "слой выключен",
        shown: "строка ждёт вас",
        written: "слой подключён",
      },
      memoryShort: {
        owner: "память в нём",
        bundled: "память во встроенной копии",
      },
      noMemoryShort: "память во встроенной копии",
    },
    setup: {
      title: "Первая настройка",
      intro:
        "Ваши Rulesync и Basic Memory остаются главными. adehq ничего не ставит, пока вы не ответите.",
      layerTitle: "Навыки и правила adehq",
      layer: {
        layer: {
          title: "Слоем в ваш Rulesync",
          text: "Ваш Rulesync сам запишет навыки adehq в ваши папки при следующем запуске. Ваш навык с тем же именем побеждает.",
        },
        keep: {
          title: "Не трогать мой Rulesync",
          text: "Навыки adehq будут только в папках аккаунтов, которые adehq создал сам.",
        },
      },
      memoryTitle: "Память проектов",
      modes: { owner: "Ваш Basic Memory", bundled: "Встроенная копия" },
      memory: {
        owner: {
          title: "В вашем Basic Memory",
          text: "Отдельный проект памяти на каждый проект adehq. Перед первым включением adehq покажет команду, папку и что запишет Basic Memory.",
        },
        bundled: {
          title: "Во встроенной копии adehq",
          text: "Своя копия Basic Memory 1.1.0, ваши настройки и заметки не меняются.",
        },
      },
      closed: "Недоступно для этой версии.",
      next: "Дальше",
      progress: (current: number, total: number) =>
        `Вопрос ${String(current)} из ${String(total)}`,
      questions: {
        work: {
          title: "Чем вы занимаетесь?",
          hint: "Отметьте подходящее. adehq включит навыки и серверы для этого.",
          options: {
            dev: "Разработка",
            design: "Дизайн",
            games: "Игры",
          },
        },
        memory: {
          title: "Включать память в новых проектах?",
          hint: "Общая память для всех агентов проекта в любой программе. Каждый проект может потом выбрать свои настройки.",
          options: { on: "Включать" },
        },
      } as Record<
        string,
        { title: string; hint: string; options: Record<string, string> }
      >,
      bundle: (name: string, count: number) => `${name} (${String(count)})`,
      adds: (names: string) => `Добавит: ${names}`,
      memoryAdds: "память в новых проектах",
      add: "Добавить",
      skip: "Пропустить",
      back: "Назад",
      done: "Готово",
      finished: "Готово. Каталог ниже, всё можно поменять в любой момент.",
      again: "Пройти первую настройку ещё раз",
    },
    items: {
      skills: "Навыки",
      rules: "Правила",
      summary: (on: number, total: number, own: number) =>
        `Включено ${String(on)} из ${String(total)}${own > 0 ? ` · ваших ${String(own)}` : ""}`,
      file: "Файл",
      shadowed: "У вас есть свой с таким именем, работает ваш.",
      own: (count: number) => `Из вашего Rulesync: ${String(count)}`,
      ownMark: "из вашего Rulesync",
      ownText: "Их решает ваш файл, не эти переключатели.",
    },
    servers: {
      title: "Память и MCP-серверы",
      summary: (memory: boolean, on: number, total: number) =>
        `Память в новых проектах ${memory ? "вкл" : "выкл"} · серверов включено ${String(on)} из ${String(total)}`,
      memory: "Память в новых проектах",
      memoryHint: "Каждый проект может решить по-своему.",
      place: (name: string) => `Где ${name}`,
      places: { projects: "По проектам", everywhere: "Везде" },
      projectsOn: "Во всех проектах, кроме выключивших.",
      projectsOff: "Выключен, проект может включить у себя.",
      everywhereOn: "Во всех проектах, без выбора в проекте.",
      everywhereOff: "Выключен.",
      codexOauth: "В Codex только «Везде»: ему нужен собственный вход.",
      ownWins: (homes: string) =>
        `В ${homes} есть ваш с таким именем, там работает ваш.`,
      own: (count: number) => `Ваши серверы: ${String(count)}`,
      ownHomes: (homes: string) => `ваш, в ${homes}`,
      ownText: "Их решают ваши файлы, adehq их не меняет.",
    },
    homes: {
      title: "Папки аккаунтов",
      revision: "Версия",
      layer: "Слой",
      state: "Состояние",
      chips: {
        ok: "записана",
        never: "не записывалась",
        waiting: "ждёт",
        paused: "пауза",
        failed: "не записалась",
        external: "ваш Rulesync",
      },
      counts: {
        paused: "на паузе",
        failed: "не записались",
        waiting: "ждут",
        never: "не записывались",
        ok: "записаны",
        external: "ваших",
      },
      count: (label: string, count: number) => `${label}: ${String(count)}`,
      noRevision: "ещё не записана",
      noLayer: "нет, слоя здесь нет",
      current: (revision: string) => `${revision}, текущая`,
      older: (revision: string, current: string) =>
        `${revision}, есть новее ${current}`,
      layerNotNeeded: "не нужен, папку пишет adehq",
      layerOff: "выключен",
      layerAll: (total: number) => `на месте все ${String(total)}`,
      layerPresent: (present: number, total: number) =>
        `на месте ${String(present)} из ${String(total)}`,
      layerMissing: (count: number) =>
        `ждут запуска вашего Rulesync: ${String(count)}`,
      layerChanged: (count: number) => `изменены: ${String(count)}`,
      layerUnverified: (count: number) => `не проверить: ${String(count)}`,
      external: "ведёт ваш Rulesync",
      ok: "записана",
      never: "ещё не записывалась",
      waiting: (running: number, program: string | undefined) =>
        `ждёт завершения работы ${program ?? "программы"} (агентов: ${String(running)})`,
      paused: (path: string) => `пауза: ${path} изменён вне adehq`,
      pausedNoPath: "пауза: папку изменили вне adehq",
      failed: "не записалась",
    },
    layer: {
      title: "Слой adehq в вашем Rulesync",
      open: "Слой",
      state: {
        off: "Слой выключен",
        shown: "Строка показана, ждёт, что вы её добавите",
        written: "Слой подключён, файл создан",
      },
      text: "Ваш Rulesync остаётся единственным, кто пишет ваши папки. adehq кладёт свои навыки и правила в отдельную папку и ставит её первой в список источников, поэтому ваше с тем же именем побеждает.",
      file: "Новый файл",
      fileManual: "Строка для нового файла",
      conditions: "adehq создаёт файл сам, только когда",
      condition: {
        no_local: "файла rulesync.local.jsonc ещё нет",
        own_roots:
          "источники заданы в файле абсолютными путями, а базовый файл в папке один",
        no_global: "ни в одном файле нет ключа global",
        version: "версия Rulesync известна и не ниже 43.18.1",
      },
      blocker: {
        no_root_key:
          "В файле нет inputRoots и inputRoot: источник зависит от папки запуска.",
        invalid_roots: "Источники записаны не списком путей.",
        relative_entry: (entry: string) => `Путь ${entry} относительный.`,
        second_base_file: (file: string) =>
          `Рядом есть ещё один базовый файл: ${file}.`,
        existing_local_file:
          "Файл rulesync.local.jsonc уже есть, adehq не открывает его на запись.",
        global_key: (local: boolean) =>
          `В ${local ? "rulesync.local.jsonc" : "rulesync.jsonc"} есть ключ global. Сначала перенесите его в командную строку: rulesync generate --global.`,
        version_below: (version: string) => `Версия ${version} старше 43.18.1.`,
        version_unknown: "Версию Rulesync узнать не удалось.",
        layer_named: "Ваши источники уже называют папку слоя.",
      },
      manual: "adehq не будет создавать файл. Добавьте строку сами.",
      assumes: (base: string, folder: string) =>
        `Строка верна, только если ваши запуски Rulesync используют ${base} и начинаются в ${folder}.`,
      removed:
        "Выключенный навык или правило уходит из слоя, но не из ваших папок: копия остаётся до запуска вашего Rulesync с delete или пока вы её не удалите. Правило в AGENTS.md Codex уйдёт при следующем запуске.",
      remnants: "Копии, о которых знает adehq:",
      folded: "уйдёт при следующем запуске",
      write: "Создать файл",
      shown: "Я добавлю сам",
      copy: "Скопировать строку",
      copied: "Строка скопирована.",
      copyFailed: "Не удалось скопировать: выделите строку вручную.",
      disable: "Отключить слой",
      disableText:
        "adehq очистит папку слоя и удалит созданный им файл, если вы его не меняли. Иначе покажет строку, которую нужно убрать.",
      cancel: "Отмена",
      close: "Закрыть",
    },
    project: {
      title: "Навыки и MCP",
      memory: "Память проекта",
      memoryNow: (on: boolean, inherit: boolean, catalogue: boolean) =>
        `Сейчас ${on ? "включена" : "выключена"}${inherit ? ", как в каталоге" : `, в каталоге ${catalogue ? "включена" : "выключена"}`}.`,
      memoryConsent:
        "Ждёт вашего согласия: проекта в вашем Basic Memory ещё нет, агенты памяти не получают.",
      memoryUnset:
        "Не подключается: в каталоге не выбрано, где хранить память.",
      consentOpen: "Посмотреть и включить",
      serverNow: (on: boolean, inherit: boolean, catalogue: boolean) =>
        `Сейчас ${on ? "включён" : "выключен"}${inherit ? ", как в каталоге" : `, в каталоге ${catalogue ? "включён" : "выключен"}`}.`,
      ownServers: (names: string) => `Ваш ${names} остаётся как есть.`,
      where: "Где хранится",
      owner: (name: string) => `В вашем Basic Memory, проект ${name}`,
      whereUnset: "Не выбрано: выберите в каталоге",
      ownerPending: "В вашем Basic Memory, после вашего согласия",
      bundled: "Во встроенной копии adehq",
      scope: "Кто видит память",
      scopeOwn: "Только этот проект",
      scopeShared: (name: string, projects: string) => `${name}: ${projects}`,
      choices: { inherit: "Как в каталоге", on: "Вкл", off: "Выкл" },
      choiceLabel: (name: string) => `${name} в этом проекте`,
      ownerHere: (homes: string) =>
        `В ${homes} работает ваш с таким именем, в остальных папках этот выбор.`,
      everywhere: (names: string) => `Везде, без выбора в проекте: ${names}`,
      skills: "Навыки и правила",
      skillsText: (skills: number, rules: number) =>
        `Общие для папки аккаунта: включено навыков ${String(skills)}, правил ${String(rules)}. Навыки только этого проекта лежат в нём самом.`,
      openCatalogue: "Открыть каталог",
      apply: "Работающие агенты получат изменения после перезапуска.",
    },
    consent: {
      title: "Память в вашем Basic Memory",
      text: "adehq один раз запустит вашу программу, без терминала и с выключенным обновлением:",
      folder: "Заметки будут в папке",
      projectRoot: "Папку задаёт ваш project_root.",
      writesTitle: "Что запишет Basic Memory",
      writes: (config: string) => [
        "создаст эту папку",
        `добавит проект в ${config}/config.json`,
        "добавит проект в свою базу и проиндексирует заметки, которые уже лежат в папке (в новой папке их нет)",
        "при запуске, как всегда, обновит свою базу до своей версии и сверит проекты из config.json с базой",
        "запишет свой журнал basic-memory.log",
      ],
      later:
        "Потом каждая сессия памяти adehq при запуске делает то же, пишет заметки в эту папку и индексирует их в вашей базе.",
      nothingElse:
        "Ваши заметки adehq не открывает и других команд не запускает. Если выключить память, проект и заметки останутся, adehq покажет команду для удаления.",
      confirm: "Включить память",
      cancel: "Отмена",
    },
  },
  phonePairing: {
    title: "Подключить устройство",
    lead: "Откройте удалённый доступ в adehq на компьютере. Отсканируйте QR-код или вставьте ссылку для подключения.",
    scan: "Сканировать QR-код",
    cancelScan: "Закрыть камеру",
    camera: "Камера для сканирования QR-кода",
    cameraFailed: "Не удалось открыть камеру. Вставьте ссылку для подключения.",
    link: "Ссылка для подключения",
    openLink: "Открыть ссылку",
    connecting: "Подключаемся к adehq…",
    invalidLink:
      "Откройте или вставьте новую ссылку для подключения с компьютера.",
    invalidSecret:
      "Ссылка устарела или уже использована. Покажите новый QR-код на компьютере.",
    incompatible:
      "Версии страницы и adehq на компьютере различаются. Обновите adehq на компьютере.",
    insecure:
      "Откройте защищённую страницу adehq, чтобы подключить устройство.",
    storage: "Разрешите странице хранить данные и подключите устройство снова.",
  },
  // control.md section 10: approvals, consents, sessions and role sets.
  control: {
    sets: {
      pm: "ПМ",
      lead: "Лид",
      duty: "Дежурный",
      worker: "Исполнитель",
      reviewer: "Ревьюер",
      agent: "Один агент",
    } satisfies Record<Common_ControlSet, string>,
    setHints: {
      pm: "Ведёт проект: запускает, останавливает и убирает любые роли",
      lead: "Раздаёт работу исполнителям и проверяет её",
      duty: "Возвращает роли после лимита или сбоя, ничего не запускает",
      worker: "Читает свою вкладку и делает свою задачу",
      reviewer: "Читает свою вкладку и проверяет чужую работу",
      agent: "Единственный агент проекта без команды",
    } satisfies Record<Common_ControlSet, string>,
    waiting: {
      label: "Запросы на разрешение",
      cli: "Командная строка",
      session: (name: string) => `Сессия «${name}»`,
      agent: "агента",
      promotion: {
        what: (role: string) => `Сделать ${role} лидом?`,
        explanation: (task?: string) =>
          "Лид раздаёт задачи исполнителям и проверяет их работу. Разговор продолжится в той же вкладке." +
          (task ? ` Задача ${task} перейдёт этой роли.` : ""),
      },
      what: {
        "agent.start": (role: string) => `Запустить «${role}»`,
        "agent.relaunch": (role: string) => `Перезапустить «${role}»`,
        "agent.stop": (role: string) => `Остановить «${role}»`,
        "role.remove": (role: string) => `Убрать роль «${role}»`,
        "role.keep": (role: string) => `Оставить роль «${role}»`,
        "role.reap": () => "Убрать агентов, закончивших работу",
        "terminal.send": (role: string) => `Написать во вкладку «${role}»`,
        "worktree.create": () => "Создать worktree",
        "worktree.remove": () => "Удалить worktree",
        "control.session.open": () => "Открыть сессию командной строки",
      } as Record<string, (role: string) => string>,
      removeFolder: (folder: string) => `Удалить worktree ${folder}`,
      reapNamed: (names: string, more: number) =>
        more > 0
          ? `Убрать закончивших: ${names} и ещё\u00a0${String(more)}`
          : `Убрать закончивших: ${names}`,
      reapList: "Кого убрать",
      reasons: {
        api_account: "аккаунт с оплатой за использование",
        overage_account: paidWork.title,
        unmeasured_limit:
          "расход подписки не измерить, а у проекта стоит предел",
        standing_role: "новая постоянная роль",
        external_worktree: "папка вне раскладки adehq",
        ignored_files: "в папке есть игнорируемые файлы",
        cli_write: "запрос из командной строки без сессии",
        local_server: "ваш сервер моделей",
        cli_session: "доступ из командной строки на неделю",
        strictness: "меняет, как строго работают агенты",
      } satisfies Record<
        Exclude<Common_ControlApprovalReason, "payer_unknown">,
        string
      >,
      /** The reasons as the closed row names them, beside who asks. */
      tags: {
        api_account: "оплата за использование",
        payer_unknown: "неизвестно, кто платит",
        overage_account: paidWork.title,
        unmeasured_limit: "расход не измерить",
        standing_role: "постоянная роль",
        external_worktree: "папка вне adehq",
        ignored_files: "игнорируемые файлы",
        cli_write: "без сессии",
        local_server: "ваш сервер моделей",
        cli_session: "сессия на неделю",
        strictness: "строгость",
      } satisfies Record<Common_ControlApprovalReason, string>,
      why: (reasons: readonly string[]) => {
        const said = reasons.join(", ");
        return said.charAt(0).toLocaleUpperCase(locale) + said.slice(1);
      },
      facts: {
        project: "Проект",
        why: "Почему спрашивает",
        requester: "Кто просит",
        set: "Набор операций",
        client: "Программа агента",
        account: "Аккаунт",
        kind: "Оплата",
        model: "Модель",
        effort: "Усилие",
        folder: "Папка",
        branch: "Ветка",
        ignored: "Игнорируемые файлы",
        session: "Сессия",
        sessionEnds: "Сессия до",
        replaces: "Заменяет",
        strictnessNow: "Сейчас",
        strictnessNext: "Станет",
        strictnessChecks: "Останутся проверки",
        task: "Задача",
        reviewerMaker: "Проверит модель",
      },
      sameMaker: {
        what: (key: string) => `Проверка ${key} моделью того же поставщика`,
        why: "строгость просит проверку моделью другого поставщика, а свободного аккаунта с ней нет",
        words: "Почему не подождать, со слов агента",
      },
      strictness: {
        what: (branch: string, step: string) =>
          `Строгость ветки «${branch}»: ${step}`,
        steps: {
          draft: "Черновик",
          fast: "Быстро",
          usual: "Обычно",
          careful: "Тщательно",
          maximum: "Максимум",
          own: "Свои настройки",
        } satisfies Record<Common_StrictnessStep, string>,
        none: "не выбрана",
        asProject: (step: string) => `как у проекта (${step})`,
        task: {
          title: "Изменить строгость задачи?",
          what: (key: string, step: string) =>
            `Строгость задачи ${key}: ${step}`,
          /** The task, or what it inherits, changed while the request waited. */
          withdrawn: (key: string) => `Задача ${key} изменилась, запрос снят.`,
          noChecks: "нет",
        },
        words: "Ваши слова, как их передал агент",
        /** The step of the branch changed while the request waited. */
        withdrawn: (branch: string) =>
          `Строгость ветки «${branch}» уже другая, запрос снят.`,
        loose:
          "Агенты в этой ветке без вопроса сделают то, что вы назвали, в том числе с деньгами и данными, и данные могут пропасть. adehq не знает, с какой базой и с какими ключами оплаты там работают.",
      },
      byClient: (program: string | undefined) =>
        `по умолчанию в ${program ?? "программе"}`,
      noProject: "Без проекта",
      ignored: (count: number, groups: string) =>
        `${counted(count, { one: "файл", few: "файла", many: "файлов", other: "файла" })}: ${groups}`,
      ignoredMore: "и другие",
      replaces: (at: string, tasks: number) =>
        `сессия с тем же именем, открыта ${at}; открытых задач: ${numbers.format(tasks)}`,
      text: "Текст задания",
      textMore: "Показать весь текст",
      textLess: "Свернуть текст",
      truncated: "Агент прислал больше: здесь первые 2 000 знаков.",
      asked: (minutes: number) => ago(minutes),
      expires: (at: string) => `Ждёт ответа до ${moment(at)}`,
      open: "Подробнее",
      approve: "Разрешить",
      deny: "Отклонить",
      allowInProject: "Разрешить платную работу после лимита",
      allowHint: (account: string) =>
        `Вы разрешите этот запрос и платную работу после лимита для «${account}» в этом проекте. ${paidWork.revokeHint}`,
      approved: (what: string) => `Разрешено: ${what}.`,
      denied: (what: string) => `Отклонено: ${what}.`,
      // The yes to an agent whose command had ended (control.md 5.2).
      letter: {
        woken: "Разрешено. Агент получил письмо и повторит команду.",
        stopped:
          "Разрешено. Агент сейчас не запущен, повторит команду после запуска.",
        unwoken:
          "Разрешено. Напишите агенту, чтобы он продолжил: сам он письмо не заметит.",
        later: "Разрешено. Агент прочитает письмо, когда продолжит работу.",
      },
      allowed: (what: string, account: string) =>
        `Разрешено: ${what}. Платная работа после лимита для «${account}» в проекте разрешена.`,
      gone: "Запрос уже решён или истёк.",
      consentFailed:
        "Разрешение не сохранено, запрос не разрешён. Попробуйте ещё раз.",
      // What became of the request after its consent was saved.
      keptOutcome: {
        refused: ", а сам запрос не разрешён.",
        unknown:
          ". Ответ на сам запрос пропал вместе со связью: разрешён ли он, станет видно, когда связь с ядром вернётся.",
        allowed: ", и сам запрос разрешён.",
        waiting: ", а сам запрос ещё ждёт ответа.",
        forgotten:
          ". Ядро больше не знает этот запрос, поэтому разрешён ли он, неизвестно.",
      },
      consentKept: (account: string, outcome: string) =>
        `Разрешение на платную работу после лимита для «${account}» сохранено${outcome} ${paidWork.revokeHint}`,
      consentKeptIn: (account: string, project: string, outcome: string) =>
        `${project}: разрешение на платную работу после лимита для «${account}» сохранено${outcome} ${paidWork.revokeHint}`,
      keptSaid: (account: string) =>
        `Разрешение для «${account}» сохранено, а запрос не разрешён.`,
      keptUnsure: (account: string) =>
        `Разрешение для «${account}» сохранено; разрешён ли запрос, пока неизвестно.`,
      keptDismiss: "Понятно",
      termsMetered: "работа на этом аккаунте может стоить денег",
      termsChanged: (account: string, overage: string) =>
        `Условия изменились после запроса: у «${account}» теперь «${overage}». По этому запросу запуск уже не пройдёт. Отклоните его. Если запуск ещё нужен, попросите отправить новый запрос: в нём будут текущие условия.`,
      now: (value: string) => `сейчас: ${value}`,
      unknownAccount: "аккаунт не найден",
      allProjects: "Все проекты",
    },
    role: {
      set: "Набор",
      startedBy: {
        owner: "Запустили вы",
        cli: "Запущен из командной строки",
        role: (title: string) => `Запустил «${title}»`,
        removed: "Запустила удалённая роль",
      },
      keep: (until: string | null) =>
        until ? `Не убирать до ${moment(until)}` : "Не убирать",
      unverified: "Запуск не подтверждён",
      unverifiedText: {
        no_report: (program: string | undefined) =>
          `За 30 секунд от ${program ?? "программы агента"} не пришло подтверждение, что задание получено. Возможно, вкладка ждёт ответа на вопрос о доверии к папке.`,
        no_source: (program: string | undefined) =>
          program
            ? `${program} сообщает о работе только после первого хода. Запуск пока не подтверждён.`
            : "Программа агента сообщает о работе только после первого хода. Запуск пока не подтверждён.",
      },
      openTab: "Открыть вкладку",
      openTabLabel: (title: string) => `Открыть вкладку «${title}»`,
      changeSet: "Права в adehq",
      save: "Сохранить",
      cancel: "Отмена",
      close: "Закрыть",
      setChanged: (title: string, set: string) =>
        `У «${title}» теперь права роли «${set}».`,
      compactionSettings: "Память после длинного разговора",
      rereadAfterCompaction: "Возвращать файлы после пересказа",
      contextUsed: (percent: number) => `Контекст ${percentOf(percent)}`,
      restartPath: "Где остановился: текущие дела",
      restartPathHelp: "Файл, куда агент записывает, что сделано и что дальше",
      correctionsPath: "Ваши замечания",
      correctionsPathHelp:
        "Файл, куда агент записывает ошибки, на которые вы указали, чтобы их не повторять",
      rereadHint: "Подействует после перезапуска роли.",
      bothMemoryFiles:
        "Укажите оба файла: где агент остановился и ваши замечания.",
      rereadSaved: "Настройки памяти сохранены.",
      rereadMissed: (time: string) =>
        `${capitalized(at(time))} после пересказа разговора агент не получил выбранные файлы. Проверьте, что они на месте, и попросите агента их прочитать.`,
      rereadPartial: (time: string, settings: string) =>
        `${capitalized(at(time))} после пересказа разговора агент получил выбранные файлы не полностью. Какой-то файл не удалось открыть или часть текста не поместилась. Проверьте файлы в меню роли «${settings}».`,
    },
    memoryDiscovery: {
      advanced: "Дополнительно",
      foundProject:
        "Нашли файлы команды. Выберите, какие вернуть после пересказа.",
      foundRole:
        "Нашли файлы этой роли. Выберите, какие вернуть после пересказа.",
      empty:
        "Файлы памяти не найдены. Это не обязательно: агент работает и без них.",
      setup: "Завести файлы памяти",
      setupConsent:
        "При создании adehq запишет эти файлы и подключит их до запуска агентов. Git покажет их как неотслеживаемые.",
      states: {
        suggested: "",
        connected: "Подключён",
        sensitive:
          "Похоже, в файле есть ключ или пароль. adehq не передаёт его агенту.",
        unavailable: "Файл недоступен. Агент продолжит работу без него.",
        too_large:
          "Файл слишком большой для проверки. Проверьте его сами перед добавлением в разделе «Дополнительно».",
      },
      pair: "Выберите файл замечаний и файл текущих дел роли.",
      confirm: "Подключить выбранные файлы",
      finding: "Ищем файлы памяти…",
      saving: "Сохраняем выбранные файлы…",
      readFailed: "Не удалось проверить, есть ли файлы памяти.",
      saveFailed: "Не удалось подключить файлы. Проверьте их ещё раз.",
      continue: "Перейти к проекту",
      kinds: {
        rules: "Правила команды",
        decisions: "Решения",
        corrections: "Ваши замечания",
        restart: "Текущие дела роли",
      },
    },
    projectCompaction: {
      afterSummary:
        "Claude Code сжимает длинный разговор в краткий пересказ. adehq может вернуть агенту эти файлы после него.",
      skipFiles:
        "Файлы можно не подключать. Claude Code сам перечитывает CLAUDE.md из корня рабочей папки.",
      intro:
        "Когда разговор с агентом становится слишком длинным, программа сжимает его в краткий пересказ, и часть договорённостей может потеряться. Если память включена, после пересказа adehq передаёт Claude Code выдержки из выбранных файлов, чтобы агент вспомнил правила и то, на чём остановился.",
      optional:
        "Эти поля можно оставить пустыми. Claude Code сам перечитывает CLAUDE.md из корня рабочей папки.",
      optionalRole:
        "Память можно оставить выключенной. Claude Code сам перечитывает CLAUDE.md из корня рабочей папки.",
      chooseFolder: "Выбрать…",
    },
    recovery: {
      menu: "Восстановление",
      title: "Восстановление без вас",
      lead: "adehq сам запустит эту роль снова в той же вкладке и сессии, пока вас нет. Каждый переключатель выключен, пока вы его не включите.",
      onReboot: "После перезагрузки или перезапуска adehq",
      onReset: "После сброса лимита",
      onCrash: "После сбоя",
      crashHint:
        "Не больше трёх восстановлений после сбоя в сутки, потом роль ждёт вас.",
      account:
        "Восстановление идёт на аккаунте роли: подписке без трат сверх неё, с выполненным входом и свежими данными о лимите, где есть место.",
      pm: "Кому сообщать об итоге",
      pmDefault: "ПМ проекта",
      authority: "Кто возвращает роль",
      dutyRole: "Какая дежурная роль",
      dutyDefault: "Дежурная роль проекта",
      drained:
        "Запуск вне adehq и его перезапуск после сбоев выключены, уже начатые ими запуски закончились, и все запущенные ими процессы этой роли завершились",
      drainedHint:
        "Затем adehq проверяет, что видит сессию, и только тогда забирает её, чтобы её не запустили два места сразу.",
      authorities: {
        none: "Никто",
        ade: "adehq",
        duty: "Дежурная роль",
        outside: "Запуск вне adehq",
      },
      /** A switch is on while «Никто» stands (ADE-1103). */
      nobodyReturns: "Пока выбрано «Никто», adehq эту роль не вернёт.",
      authorityHints: {
        none: "Роль возобновляете только вы.",
        ade: "adehq ждёт, пока на аккаунте появится место, и сам возобновляет сессию.",
        duty: "После остановки, которую вы выбрали восстанавливать, дежурная роль просит adehq возобновить роль; сам adehq её не запускает.",
        outside:
          "adehq не запускает эту сессию, даже по вашей просьбе. Сначала остановите роль.",
      },
      states: {
        idle: "Восстанавливать нечего",
        waiting: "Ждёт",
        starting: "Запускается",
        verifying: "Проверяет сессию",
        watching: "Наблюдает за возобновлённой сессией",
      },
      waiting: {
        limit: "сброса лимита",
        reading: "свежих данных о лимите",
        gate: "места под потолком или пределом проекта",
        repository: "репозитория",
        busy: "пока роль освободится",
        no_resume_account: "подходящего аккаунта для продолжения разговора",
        settling: "конца старого процесса",
        duty: "просьбы дежурной роли",
        sign_in_check: "проверки входа в аккаунт",
        extra_charges_unanswered: "ответа о доплате",
        antigravity_subscription_unverified: "проверки подписки Antigravity",
        key_locked: "разблокировки хранилища ключей",
        sign_in: "входа в аккаунт",
        account_held: "конца паузы аккаунта",
        model_overloaded: "пока модель у поставщика освободится",
        project_paused: "снятия паузы проекта",
        invalid_pick_policy: "исправления правил выбора моделей",
        session_open: "пока разговор не завершат в терминале проекта",
      } as Record<string, string>,
      /** A reason that is a clause takes a comma: «Ждёт, пока роль освободится». */
      waitingFor: (reason: string) =>
        `Ждёт${reason.startsWith("пока ") ? "," : ""} ${reason}`,
      /** `waiting.sign_in` with the name of the account. */
      waitingCopyApprovalShort: "Ждёт вашего разрешения",
      waitingCopyApproval: (account?: string) =>
        account
          ? `Ждёт вашего разрешения перенести разговор на «${account}»`
          : "Ждёт вашего разрешения перенести разговор на другой аккаунт",
      waitingSignIn: (account: string) => `входа в аккаунт «${account}»`,
      /** The one try by time failed: nothing is waited for. */
      tryFailed: "попытка не удалась, запустите агента",
      /** In place of a stopped agent's state (ADE-750). */
      comesBack: {
        waitingForCharges: (program: string) =>
          `Агент вернётся, когда ${program} ответит, есть ли доплата.`,
        chargesUnchecked:
          "Не удалось проверить, возможна ли доплата. Запустите агента сами.",
        starting: "adehq запускает агента снова",
        next: (at: string) =>
          `adehq запустит агента снова, следующая попытка: ${moment(at)}`,
        nextOn: (account: string, reset: string) =>
          `adehq запустит агента снова, следующая попытка на «${account}»: ${moment(reset)}`,
        /** The time of the next try has come. */
        later: "adehq запустит агента снова",
        /** The same beside the agent's mark in the list of projects. */
        short: "adehq запустит снова",
        failed: "Запустить агента снова не удалось",
        because: (reason: string) => `Причина: ${reason}.`,
        /** What only the person can do, by the reason. */
        act: {
          project_paused: "Снимите паузу проекта.",
          invalid_pick_policy: "Исправьте правила выбора моделей.",
          session_open: "Закройте этот разговор в терминале проекта.",
          sign_in: "Войдите в аккаунт.",
        } as Record<string, string>,
        /** `act.sign_in` with the name of the account. */
        signInTo: (account: string) =>
          `Войдите в аккаунт «${account}»: «Настройки», «Аккаунты».`,
        installMissingProgram: (name: string | undefined, button: string) =>
          name
            ? `${name} не найден на компьютере. Установите его и нажмите «${button}».`
            : `Программа агента не найдена на компьютере. Установите её и нажмите «${button}».`,
        /** `button` is the name of the tab's own button. */
        press: (button: string) => `Нажмите «${button}».`,
      },
      nextCheck: (at: string) => `следующая проверка ${moment(at)}`,
      causes: {
        reboot: "после перезагрузки",
        reset: "после сброса лимита",
        crash: "после сбоя",
      },
      outcomes: {
        recovered: "Восстановлена",
        failed: "Не восстановлена",
        cancelled: "Восстановление отменено",
      },
      reasons: {
        attempts: "три попытки не удались",
        deadline: "прошло восемь дней",
        no_evidence: "сутки нет данных о лимите",
        project_paused: "проект на паузе",
        invalid_pick_policy: "правила выбора моделей не читаются",
        opencode_model_not_chosen: "для OpenCode не выбрана модель",
        opencode_model_not_found: "OpenCode не нашёл модель",
        opencode_model_not_confirmed: "OpenCode не подтвердил модель",
        opencode_content_unreadable:
          "не прочитаны настройки OpenCode в переменной окружения",
        crash_budget: "три восстановления после сбоя за сутки",
        possible_survivors: "старый процесс может ещё работать",
        session_open: "разговор открыт в терминале",
        unverified: "сессия не подтверждена",
        lease_held: "сессия ещё занята другим запуском",
        client_not_installed: "{client} не найден на компьютере",
        policy_removed: "настройка перезапуска удалена",
        role_removed: "роль убрана",
        tab_missing: "вкладка роли недоступна",
        binding_changed: "сессия сменилась",
        not_resumable: "сессию нельзя возобновить",
        unsupported_resume: "программа агента не может возобновить эту сессию",
        handover_transcript_unavailable:
          "прежний разговор не удалось прочитать",
        no_account: "у роли нет аккаунта",
        no_resume_account:
          "ни один подходящий аккаунт не смог продолжить разговор",
        account_policy: "аккаунт здесь не разрешён",
        account_removed: "аккаунт удалён",
        key_spending_off: "adehq пока не запускает агентов на этом ключе",
        key_spending_restored:
          "траты на ключе выключены после восстановления из копии",
        key_spending_replaced: "траты на ключе выключены после замены ключа",
        key_missing: "на этом устройстве нет ключа",
        key_locked: "хранилище ключей закрыто",
        key_rejected: "поставщик отклонил ключ",
        metered: "работа на этом аккаунте может стоить денег",
        extra_charges_unchecked: "не удалось проверить, возможна ли доплата",
        sign_in: "аккаунту нужен вход",
        checkout: "рабочей копии больше нет",
        identity_mismatch: "ответила другая сессия",
        stopped: "вы остановили роль",
        removed: "роль убрана",
        reaped: "роль убрана при уборке",
        superseded: "роль запустили снова",
        authority_changed: "сменился ответственный",
        policy_off: "переключатель выключен",
        billing_route: "не удалось подтвердить оплату по подписке",
        home: "папка аккаунта недоступна",
        outside_authority: "сессией владеет запуск вне adehq",
        core_restart: "adehq перезапустился во время проверки",
        ended: "роль завершилась",
      } as Record<string, string>,
      missingAgentProgram: "программа агента не найдена на компьютере",
      last: (
        outcome: string,
        cause: string,
        reason: string | null,
        at: string,
      ) => `${outcome} ${cause}${reason ? `: ${reason}` : ""}, ${moment(at)}`,
      successorAccountNames: ({
        names,
        more,
      }: {
        names: string[];
        more: number;
      }) => {
        const quoted = names.map((name) => `«${name}»`);
        return more ? `${quoted.join(", ")} и ещё ${more}` : quoted.join(" и ");
      },
      successorCharges: (possible: string, unchecked: string) => {
        const details = !possible
          ? `возможна ли доплата на ${unchecked}, не проверено`
          : unchecked
            ? `на ${possible} возможна доплата, на ${unchecked} она не проверена`
            : `на ${possible} возможна доплата`;
        return `Агент не восстановлен: не удалось подтвердить, что за прежний разговор платит подписка, а ${details}. Запустите агента сами.`;
      },
      freshSession: {
        sameProgram: "Прежний разговор не удалось продолжить.",
        switched: (program: string) =>
          `При переходе на ${program} прежний разговор не продолжен.`,
        withContext:
          "Начата новая сессия, контекст ей передан. Прежний сохранён.",
      },
      unreadableConversation:
        "Не восстановлен: прежний разговор не удалось прочитать. Перезапустите агента с новой сессией.",
      freshAfterBilling: {
        withContext:
          "Прежний разговор не продолжен: не удалось подтвердить, что за него платит подписка. Начата новая сессия, контекст ей передан. Прежний сохранён.",
        withoutContext:
          "Прежний разговор не продолжен: не удалось подтвердить, что за него платит подписка. Начата новая сессия без контекста. Прежний сохранён.",
      },
      restarted: (at: string) =>
        `adehq перезапустил роль после сброса лимита, ${moment(at)}`,
      saved: (title: string) => `«${title}»: восстановление сохранено.`,
    },
    mode: {
      title: "Режим проекта",
      single: "Один агент",
      team: "Команда",
      singleHint: "Работает одна роль agent, без команды.",
      teamHint: "Можно запускать ПМ, лида, исполнителей и ревьюеров.",
      changed: (mode: string) => `Режим проекта: ${mode}.`,
      severalRoles:
        "Сначала остановите и уберите лишние роли: в режиме «Один агент» живёт одна роль.",
    },
    consents: {
      title: paidWork.title,
      paidWork,
      empty:
        "Разрешений нет. Перед запуском на аккаунте, где такая оплата включена или adehq этого не знает, adehq спросит вас.",
      since: (at: string, active: boolean) =>
        active
          ? `Разрешено с\u00a0${datedMoment(at)}`
          : `Было разрешено с\u00a0${datedMoment(at)}`,
      notInForceBadge: "Не действует",
      notInForceWhy: "Условия аккаунта изменились после разрешения.",
      removedAccount: "Аккаунт удалён",
      revoke: "Запретить",
      revokeLabel: (account: string) =>
        `Запретить платную работу после лимита для «${account}»`,
      revoked: (account: string) =>
        `Платная работа после лимита для «${account}» запрещена.`,
      failed: "Не удалось прочитать разрешения.",
      retry: "Повторить",
    },
    sessions: {
      title: "Доступ из командной строки",
      sectionText: "Сессии ade вне вкладок ролей",
      lead: "Команда ade вне вкладки роли читает без спроса, а каждое изменение ждёт вашего разрешения. Сессия, которую вы разрешили один раз, действует неделю с набором операций своей роли.",
      empty: "Открытых сессий нет.",
      emptyText:
        "Сессия появится здесь, когда вы разрешите запрос ade session open.",
      project: "Проект",
      set: "Набор",
      ends: (at: string) => `до ${moment(at)}`,
      end: "Завершить",
      endLabel: (name: string) => `Завершить сессию «${name}»`,
      ended: (name: string) => `Сессия «${name}» завершена.`,
      unavailable: {
        no_containment:
          "Управление ролями из командной строки и подтверждённые сессии здесь недоступны. Запускайте роли и управляйте ими в окне adehq.",
        platform:
          "Управление ролями выключено: на этой системе adehq пока не умеет отделять процессы вкладок ролей от ваших.",
        unknown: "Управление ролями выключено на этом ядре adehq.",
      },
    },
  },
  // ADE-281: the action registry and the command palette.
  actions: {
    groups: {
      recent: "Недавние",
      here: (name: string) => `Здесь: ${name}`,
      app: "Приложение",
      commands: "Команды",
      agents: "Агенты",
      tasks: "Задачи",
      mail: "Почта",
      found: "Задачи и почта",
      projects: "Проекты",
      sections: "Разделы",
      settings: "Настройки",
      actionsOf: (name: string) => `Действия с «${name}»`,
      targets: (label: string) => `${label}: где`,
      navigation: "Навигация",
      project: "Проект",
      agent: "Агент",
      terminal: "Терминал",
    },
    scopes: {
      label: "Где искать",
      all: "Все",
      commands: "Команды",
      projects: "Проекты",
      agents: "Агенты",
      tasks: "Задачи",
      mail: "Почта",
    },
    placeholder: "Проект, агент или команда",
    hint: "Введите название проекта, агента, команды или настройки.",
    nothing: (query: string) => `По запросу «${query}» ничего не найдено.`,
    more: (count: number) => `Ещё ${numbers.format(count)}`,
    allActions: (count: number) => `Все действия: ${numbers.format(count)}`,
    actionsFor: (name: string) => `Действия: ${name}`,
    back: "Назад",
    footer: {
      select: "выбрать",
      open: "открыть",
      actions: "действия",
      back: "назад",
      close: "закрыть",
    },
    fix: (label: string) => `Enter: ${label}`,
    onComputer: "на компьютере",
    details: {
      project: "Проект",
      agent: (state: string) => `Агент · ${state}`,
      page: "Страница настроек",
      setting: (page: string) => `Настройки › ${page}`,
      projectSetting: (project: string) => `Настройки проекта · ${project}`,
      model: (model: string, effort: string) =>
        effort
          ? `Сейчас ${model}, ${effort.toLocaleLowerCase("ru")}`
          : `Сейчас ${model}`,
      account: (label: string) => `Сейчас «${label}»`,
      terminal: (state: string) => `Терминал · ${state}`,
      /** «Запустить» whose command the owner has not confirmed yet. */
      runAsks: "Сначала спросит подтверждение",
      runLive: "Выполняется",
      task: (key: string, state: string) => `${key} · ${state}`,
      mail: (kind: string, from: string | null) =>
        from ? `${kind} · ${from}` : kind,
    },
    reasons: {
      running: "Агент уже работает.",
      computerOnly: "Открывается только на компьютере.",
      noNotices: "Новых уведомлений нет.",
      sandboxExists: "Песочница уже есть в списке проектов.",
      stillRunning: "Терминал ещё работает.",
      notReady: "Папка проекта недоступна.",
      noRecent: "Недавних пока нет.",
      checkingClient: (program: string | undefined) =>
        program
          ? `Проверяем, установлен ли ${program}.`
          : "Проверяем, установлена ли программа агента.",
      checkingRun: "Проверяю, какая команда привязана к «Запустить».",
      editorUnsupported: "Эта версия adehq не открывает папки в редакторе.",
      runUnbound:
        "Команду для «Запустить» ещё не выбрали. Выберите её в настройках проекта.",
      foundOffline: "Нет связи с adehq.",
      foundUnsupported:
        "Эта версия adehq на компьютере не ищет задачи и почту.",
      foundFailed: "adehq не ответил на поиск. Попробуйте ещё раз.",
      foundMore:
        "Задачу по точному ключу поиск находит в любом случае. Более старые задачи и их сообщения на вкладке «Задачи» проекта.",
    },
    labels: {
      settingsPage: (page: string) => `Настройки › ${page}`,
      projectRemove: "Убрать проект из списка…",
      sandboxRemove: "Удалить песочницу…",
      terminalNew: "Новый терминал",
      terminalRespawn: "Запустить снова",
      terminalClose: "Закрыть терминал",
      roleTerminal: "Открыть терминал агента",
      roleDialogue: "Открыть диалог",
      roleStart: "Запустить агента",
      roleStop: "Остановить агента",
      roleResume: "Продолжить сессию",
      roleRestart: "Перезапустить с новой сессией",
      roleModel: "Сменить модель…",
      roleAccount: "Сменить аккаунт…",
      roleRemove: "Удалить роль…",
      accountAdd: "Добавить аккаунт…",
      notices: "Уведомления",
      clearRecent: "Очистить недавние",
      /** The project's «Настройки» tab, told from the app's. */
      projectSettings: "Настройки проекта",
      /** The project's «Запустить» (ADE-269), by its bound command. */
      projectRun: "Запустить",
      projectRunBound: (label: string) => `Запустить: ${label}`,
      projectRunStop: (label: string) => `Остановить: ${label}`,
      foundOff: "Задачи и почта сейчас не ищутся",
      foundMore: "Поиск идёт по последним 5\u00a0000 задачам и сообщениям",
    },
    keywords: {
      project: ["проект", "открыть"],
      projectNew: ["создать", "добавить", "новый"],
      projectExisting: ["репозиторий", "папка", "существующий"],
      sandbox: ["песочница", "демо", "попробовать"],
      remove: ["убрать", "удалить"],
      terminal: ["терминал", "шелл", "консоль", "вкладка"],
      start: ["запустить", "старт", "пуск"],
      stop: ["остановить", "стоп", "прервать"],
      restart: ["перезапустить", "рестарт", "перезапуск", "новая сессия"],
      resume: ["продолжить", "возобновить"],
      sameSession: ["перезапустить", "та же сессия"],
      compaction: [
        "память",
        "длинный разговор",
        "пересказ",
        "сжатие",
        "контекст",
        "перечитать",
        "перечитывать после сжатия",
      ],
      recovery: ["восстановление", "перезагрузка", "сбой"],
      model: ["модель", "усилие"],
      account: ["аккаунт", "сменить", "перенести"],
      replace: ["заменить", "передать"],
      dialogue: ["диалог", "чат", "сообщения"],
      settings: ["настройки", "параметры", "опции"],
      notices: ["уведомления", "оповещения"],
      run: ["команда", "кнопка", "привязать"],
      editor: ["редактор", "папка", "код"],
      task: ["задача"],
      mail: ["почта", "письмо", "сообщение"],
    },
    taskStates: {
      open: "открыта",
      closed: "закрыта",
      archived: "в архиве",
    },
    mailKinds: {
      note: "Сообщение",
      question: "Вопрос",
      answer: "Ответ",
      notice: "Уведомление",
    },
    mailView: {
      from: (sender: string) => `От: ${sender}`,
      reading: "Читаю сообщение целиком…",
      partial: "Удалось прочитать только первую строку.",
      openAgent: "Открыть агента",
      openProject: "Открыть проект",
      close: "Закрыть",
    },
  },
};
