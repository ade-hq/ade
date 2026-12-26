import type { Language } from "../strings";
import type {
  SetupClientResult,
  SetupGitResult,
  SetupPlatform,
} from "./setup-checks";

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
  state: Record<SetupGitResult | SetupClientResult | "checking", string>;
  gitHelp: Record<SetupPlatform, string>;
  clientHelp: Record<SetupPlatform, string>;
  clientCannotStart: (program: string | undefined) => string;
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
    clients: "Agent programs",
    accounts: "Accounts",
    state: {
      checking: "Checking…",
      ready: "Found",
      missing: "Missing",
      cannotStart: "Does not start",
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
        "Install Codex, Claude Code, or another supported agent program. Make sure it is on your login shell’s PATH.",
      macos:
        "Install Codex, Claude Code, or another supported agent program. Make sure it is on your login shell’s PATH.",
      windows:
        "Install Codex, Claude Code, or another supported agent program and check that it starts from PowerShell.",
      other:
        "Install a supported agent program on the computer running adehq and check that it starts from a terminal.",
    },
    clientCannotStart: (program) =>
      `adehq found ${program ?? "the agent program"}, but it cannot start. Run node.exe --version in PowerShell on the computer running adehq. If it returns no output, install Node.js. If it responds, reinstall the program using npm or the vendor’s installer.`,
    restartCore: "Restart the adehq core if you changed PATH or installed Git.",
    accountsHelp: "Add an account for the program you want to use.",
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
    clients: "Программы агентов",
    accounts: "Аккаунты",
    state: {
      checking: "Проверяем…",
      ready: "Найдено",
      missing: "Не найдено",
      cannotStart: "Не запускается",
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
        "Установите Codex, Claude Code или другую поддерживаемую программу агента. Проверьте, что она доступна через PATH оболочки.",
      macos:
        "Установите Codex, Claude Code или другую поддерживаемую программу агента. Проверьте, что она доступна через PATH оболочки.",
      windows:
        "Установите Codex, Claude Code или другую поддерживаемую программу агента и проверьте, что она запускается из PowerShell.",
      other:
        "Установите поддерживаемую программу агента на компьютере с adehq и проверьте, что она запускается из терминала.",
    },
    clientCannotStart: (program) =>
      `${program ? `adehq нашёл ${program}, но программа не запускается.` : "adehq нашёл программу агента, но она не запускается."} Выполните node.exe --version в PowerShell на компьютере с adehq. Если ответа нет, установите Node.js. Если команда ответила, переустановите программу через npm или установщик поставщика.`,
    restartCore:
      "Перезапустите ядро adehq, если изменили PATH или установили Git.",
    accountsHelp:
      "Добавьте аккаунт для программы, которой хотите пользоваться.",
    accountsLink: "Открыть аккаунты",
    desktopHelp: "Проверьте настройку в настольном приложении adehq.",
    windowsHelp: "Эта сборка не умеет проверять программы в Windows.",
  },
};
