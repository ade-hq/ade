import type { Language } from "../strings";
import type { SetupGitResult, SetupPlatform } from "./setup-checks";

interface Copy {
  title: string;
  check: string;
  recheck: string;
  refresh: string;
  refreshHelp: string;
  refreshUnconfirmed: string;
  skip: string;
  disconnected: string;
  git: string;
  clients: string;
  accounts: string;
  state: Record<SetupGitResult | "checking", string>;
  gitHelp: Record<SetupPlatform, string>;
  clientHelp: Record<SetupPlatform, string>;
  clientCannotStart: string;
  restartCore: string;
  accountsHelp: string;
  accountsLink: string;
  desktopHelp: string;
  windowsHelp: string;
}

export const setupCopy: Record<Language, Copy> = {
  en: {
    title: "Setup checks",
    check: "Check setup",
    recheck: "Check again",
    refresh: "Refresh environment and check",
    refreshHelp:
      "New terminals will use the refreshed environment. Running terminals keep their environment.",
    refreshUnconfirmed: "Could not confirm Git after the environment refresh.",
    skip: "Skip",
    disconnected: "Setup checks are unavailable while adehq is disconnected.",
    git: "Git",
    clients: "Agent clients",
    accounts: "Accounts",
    state: {
      checking: "Checking…",
      ready: "Found",
      missing: "Missing",
      unavailable: "Unavailable",
      unknown: "Unknown",
      reportedReady: "Last reported available",
      reportedUnavailable: "Last reported unavailable",
    },
    gitHelp: {
      linux: "Install Git with your distribution’s package manager if needed.",
      macos: "Run xcode-select --install in Terminal if Git is missing.",
      windows:
        "Install Git for Windows and verify git --version in PowerShell.",
      other:
        "On the computer running adehq, verify git --version in a terminal.",
    },
    clientHelp: {
      linux:
        "Install a client such as Codex or Claude Code and make it available on your login shell’s PATH.",
      macos:
        "Install a client such as Codex or Claude Code and make it available on your login shell’s PATH.",
      windows:
        "Install a client such as Codex or Claude Code and verify it starts from PowerShell.",
      other:
        "Install a supported client on the computer running adehq and verify it starts from a terminal.",
    },
    clientCannotStart:
      "The program is there but cannot start: Node.js is missing, its npm package is incomplete, or a package manager other than npm installed it. Check node --version in PowerShell, then install the client again with npm or the vendor’s installer.",
    restartCore: "Restart the adehq core if you changed PATH or installed Git.",
    accountsHelp: "Add an account for the client you want to use.",
    accountsLink: "Open Accounts",
    desktopHelp: "Check setup in the adehq desktop app.",
    windowsHelp: "This build cannot check programs on Windows.",
  },
  ru: {
    title: "Проверка настройки",
    check: "Проверить",
    recheck: "Проверить снова",
    refresh: "Обновить окружение и проверить",
    refreshHelp:
      "Новые терминалы получат обновлённое окружение. Запущенные сохранят своё окружение.",
    refreshUnconfirmed:
      "Не удалось подтвердить состояние Git после обновления окружения.",
    skip: "Пропустить",
    disconnected: "Проверка недоступна без подключения к ядру adehq.",
    git: "Git",
    clients: "Клиенты агентов",
    accounts: "Аккаунты",
    state: {
      checking: "Проверяем…",
      ready: "Найдено",
      missing: "Не найдено",
      unavailable: "Недоступно",
      unknown: "Не удалось узнать",
      reportedReady: "Ранее был доступен",
      reportedUnavailable: "Ранее был недоступен",
    },
    gitHelp: {
      linux:
        "Если Git не установлен, установите его через менеджер пакетов дистрибутива.",
      macos:
        "Если Git не установлен, выполните xcode-select --install в Терминале.",
      windows:
        "Установите Git для Windows и проверьте git --version в PowerShell.",
      other: "Выполните git --version в терминале на компьютере с adehq.",
    },
    clientHelp: {
      linux:
        "Установите Codex, Claude Code или другой поддерживаемый клиент. Проверьте, что клиент доступен в PATH оболочки.",
      macos:
        "Установите Codex, Claude Code или другой поддерживаемый клиент. Проверьте, что клиент доступен в PATH оболочки.",
      windows:
        "Установите Codex, Claude Code или другой поддерживаемый клиент и проверьте его запуск из PowerShell.",
      other:
        "Установите поддерживаемый клиент на компьютере с adehq и проверьте, что он запускается из терминала.",
    },
    clientCannotStart:
      "Программа есть, но не запускается: нет Node.js, её пакет npm неполный или её поставил другой менеджер пакетов, не npm. Проверьте node --version в PowerShell и установите клиент заново через npm или установщиком поставщика.",
    restartCore:
      "Перезапустите ядро adehq, если изменили PATH или установили Git.",
    accountsHelp: "Добавьте аккаунт для клиента, которым хотите пользоваться.",
    accountsLink: "Открыть аккаунты",
    desktopHelp: "Проверьте настройку в настольном приложении adehq.",
    windowsHelp: "Эта сборка не умеет проверять программы в Windows.",
  },
};
