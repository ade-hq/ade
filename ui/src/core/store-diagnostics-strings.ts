import { language } from "../strings";

const en = {
  starting: {
    opening: "Opening the database",
    migrating: "Updating the database",
    unknown: "Starting the core",
  },
  startingHint: "Projects will appear when the core is ready.",
  degraded: {
    store_too_new: "This database needs a newer version of ADE",
    migration_failed: "The database update could not finish",
    foreign: "This file is not an ADE database",
    locked: "The database is in use",
    unavailable: "The core could not open the database",
    unknown: "The core cannot use the database",
  },
  recovery: {
    store_too_new:
      "On the computer running the core, open a version of ADE that supports this database.",
    migration_failed:
      "The core could not prepare a migration backup or apply the update. Keep the existing database and backups for recovery.",
    foreign:
      "Keep the file intact and check the database on the computer running the core.",
    locked:
      "Another copy of adehq or another program is holding it. Close it. adehq keeps trying and will open the database when it is free.",
    unavailable:
      "Check storage and database access on the computer running the core before restarting it.",
    unknown: "Check the database on the computer running the core.",
  },
  backup: {
    missing: "The last recorded pre-upgrade database backup file is missing.",
    reported:
      "The core reported a database backup made before an upgrade. Its availability for recovery is unconfirmed.",
    unreported: "The core did not report a pre-upgrade database backup.",
    unknown: "The status of the pre-upgrade database backup is unknown.",
  },
  schemaVersion: "Database schema version",
  projectsUnavailable:
    "The project list is unavailable while the database starts or needs attention.",
  reconnect: "Reconnect",
  export: "Export diagnostics",
  exportTitle: "Database diagnostics",
  copy: "Copy diagnostics",
  copied: "Diagnostics copied.",
  manualCopy:
    "Could not copy automatically. Select and copy the JSON manually.",
  download: "Download JSON",
  close: "Close",
  cancel: "Cancel",
  manualSave:
    "File download is unavailable in this window. Copy the diagnostics below into a local text file.",
};

const ru: typeof en = {
  starting: {
    opening: "Открываем базу данных",
    migrating: "Обновляем базу данных",
    unknown: "Запускаем ядро",
  },
  startingHint: "Проекты появятся, когда ядро будет готово.",
  degraded: {
    store_too_new: "Для этой базы данных нужна более новая версия ADE",
    migration_failed: "Не удалось завершить обновление базы данных",
    foreign: "Этот файл не является базой данных ADE",
    locked: "База данных занята",
    unavailable: "Ядро не смогло открыть базу данных",
    unknown: "Ядро не может использовать базу данных",
  },
  recovery: {
    store_too_new:
      "На компьютере с ядром откройте версию ADE, которая поддерживает эту базу данных.",
    migration_failed:
      "Ядро не смогло подготовить резервную копию или применить обновление. Сохраните базу данных и резервные копии для восстановления.",
    foreign:
      "Оставьте файл без изменений и проверьте базу данных на компьютере с ядром.",
    locked:
      "Её держит другая копия adehq или другая программа. Закройте её. adehq пробует снова сам и откроет базу, когда она освободится.",
    unavailable:
      "Перед перезапуском ядра проверьте диск и доступ к базе данных на компьютере с ядром.",
    unknown: "Проверьте базу данных на компьютере с ядром.",
  },
  backup: {
    missing:
      "Файл последней учтённой копии базы перед обновлением отсутствует.",
    reported:
      "Ядро сообщило о копии базы перед обновлением. Возможность восстановления из неё не подтверждена.",
    unreported: "Ядро не сообщило о копии базы перед обновлением.",
    unknown: "Состояние копии базы перед обновлением неизвестно.",
  },
  schemaVersion: "Версия схемы базы данных",
  projectsUnavailable:
    "Список проектов недоступен до запуска базы данных или устранения проблемы.",
  reconnect: "Подключиться снова",
  export: "Экспорт диагностики",
  exportTitle: "Диагностика базы данных",
  copy: "Скопировать диагностику",
  copied: "Диагностика скопирована.",
  manualCopy:
    "Не удалось скопировать автоматически. Выделите и скопируйте JSON вручную.",
  download: "Скачать JSON",
  close: "Закрыть",
  cancel: "Отмена",
  manualSave:
    "В этом окне скачивание недоступно. Скопируйте диагностику ниже в локальный текстовый файл.",
};

export const storeDiagnosticsText = () => (language() === "ru" ? ru : en);
