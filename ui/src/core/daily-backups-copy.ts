import { language } from "../strings";
import type { DailyCopy } from "./daily-backups";

const en = {
  title: "Daily backups",
  retention: "ADE keeps the seven newest verified daily backups.",
  upgrades: "Backups made before upgrades are kept separately.",
  browse: "List daily backups",
  refresh: "Refresh list",
  verified: "Verified date",
  schema: "Database schema",
  copyNumber: (position: number) => `Copy ${position}`,
  reading: "Checking daily backups…",
  empty: "There are no verified daily backups.",
  unsupported:
    "Daily backup recovery is unavailable on Windows because ADE cannot safely hold the core stopped during a restore.",
  mismatch:
    "The desktop and core builds or the selected backup no longer match. Check the backup status again.",
  startupMismatch:
    "The desktop cannot check daily backups because its build does not match the core build.",
  busy: "The backup helper is busy. Check again after it finishes.",
  unavailable: "The matching desktop backup helper is unavailable.",
  failed: "ADE could not read daily backup information.",
  recovery: "Daily backup recovery",
  skip: "Skip to daily backup recovery",
  pending:
    "A restore was interrupted. You can retry the pending copy before the database opens.",
  restoring: "Restoring the confirmed daily backup…",
  uncertain:
    "ADE could not confirm the restore outcome. The helper may still be working.",
  cleared:
    "The helper reports no pending restore. It cannot identify which copy is installed.",
  restart_failed:
    "The verified backup was restored. The core could not start after the restore.",
  waiting:
    "The verified backup was restored. Waiting for a new connection to the core.",
  connected:
    "The verified backup was restored and ADE reconnected to the core.",
  recheck: "Check backup status",
  dismiss: "Dismiss",
  choose: "Review restore",
  retry: "Review pending restore",
  confirmTitle: "Restore this daily backup?",
  retryTitle: "Retry this pending restore?",
  warning:
    "ADE stops the core and interrupts sessions. It replaces stored state with this copy and keeps the prior store.",
  restore: "Restore backup",
  confirmRetry: "Retry restore",
  cancel: "Cancel",
};

const ru: typeof en = {
  title: "Ежедневные резервные копии",
  retention: "ADE хранит семь последних проверенных ежедневных копий.",
  upgrades: "Копии перед обновлениями хранятся отдельно.",
  browse: "Показать ежедневные копии",
  refresh: "Обновить список",
  verified: "Дата проверенной копии",
  schema: "Схема базы данных",
  copyNumber: (position) => `Копия ${position}`,
  reading: "Проверяем ежедневные копии…",
  empty: "Проверенных ежедневных копий пока нет.",
  unsupported:
    "Восстановление из ежедневной копии недоступно в Windows. ADE не может гарантировать, что ядро останется остановленным во время восстановления.",
  mismatch:
    "Версии приложения и ядра или выбранная копия больше не совпадают. Проверьте состояние восстановления.",
  startupMismatch:
    "Не удалось проверить ежедневные копии: версии приложения и ядра не совпадают.",
  busy: "Вспомогательная программа занята. Повторите проверку, когда она закончит работу.",
  unavailable: "Вспомогательная программа для резервных копий недоступна.",
  failed: "ADE не удалось получить сведения о ежедневных копиях.",
  recovery: "Восстановление из ежедневной копии",
  skip: "Перейти к восстановлению из копии",
  pending:
    "Восстановление прервалось. Его можно повторить с той же копией до открытия базы данных.",
  restoring: "Восстанавливаем данные из подтверждённой копии…",
  uncertain:
    "ADE не удалось подтвердить результат восстановления. Вспомогательная программа ещё может работать.",
  cleared:
    "Вспомогательная программа не обнаружила незавершённого восстановления. Она не может определить, какая копия установлена.",
  restart_failed:
    "Данные из проверенной копии восстановлены. После этого ядро не запустилось.",
  waiting:
    "Данные из проверенной копии восстановлены. Ждём нового подключения к ядру.",
  connected:
    "Данные из проверенной копии восстановлены. ADE снова подключилась к ядру.",
  recheck: "Проверить состояние восстановления",
  dismiss: "Закрыть",
  choose: "К подтверждению восстановления",
  retry: "Продолжить восстановление",
  confirmTitle: "Восстановить данные из этой копии?",
  retryTitle: "Повторить восстановление из этой копии?",
  warning:
    "ADE остановит ядро и прервёт сессии. Данные будут заменены данными из этой копии. Прежняя база сохранится.",
  restore: "Восстановить из копии",
  confirmRetry: "Повторить восстановление",
  cancel: "Отмена",
};

export const dailyBackupsText = () => (language() === "ru" ? ru : en);

export function dailyCopyDate(copy: DailyCopy): string {
  return new Intl.DateTimeFormat(language(), {
    dateStyle: "medium",
    timeZone: "UTC",
  }).format(new Date(`${copy.date}T00:00:00Z`));
}
