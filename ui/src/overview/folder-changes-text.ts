import { language, strings } from "../strings";

const number = (value: number) => strings.number(value);

const en = {
  title: "Not saved in Git",
  note: (folder: string) =>
    `These changes exist only in the folder “${folder}”. If it is deleted, they are lost.`,
  branch: (branch: string) => `Branch ${branch}`,
  noBranch: "No branch",
  commit: (id: string) => `last commit ${id}`,
  noCommit: "no commits yet",
  read: (time: string) => `read at ${time}`,
  refresh: "Refresh",
  loading: "Reading the folder…",
  none: "No unsaved changes. Files that Git ignores are not shown here.",
  newCommit: (id: string) =>
    `The last commit has changed since your last look: ${id}.`,
  merging:
    "A merge is in progress, so changes from the other branch are shown too.",
  key_name: "Content hidden: files with this name may hold passwords or keys.",
  folder: (count: number | null) =>
    count === null
      ? "New folder with a very large number of files. The list is not shown."
      : `New folder, files: ${number(count)}. The list is not shown.`,
  repository: "A separate Git repository. Its files are not shown here.",
  outside: "The file is outside this folder, so its content is not shown.",
  unreadable: "The file could not be read.",
  binary: "A binary or very large file. Its content is not shown.",
  cutFile: "Only part of this file's changes is shown.",
  cutList: (shown: number, total: number | null) =>
    total === null
      ? `Files shown: ${number(shown)}. There are more, and the exact number is unknown.`
      : `Files shown: ${number(shown)} of ${number(total)}. See the rest in the folder on the computer.`,
  issues: {
    queueBusy:
      "Git is busy with other work in this project. Refresh in a minute.",
    slow: "The folder could not be read in 10 seconds: it is very large or the disk is busy. Try again.",
    tooMany: "Other changes are being read. Refresh in a few seconds.",
    moved:
      "The commit or branch in the folder changed while we were reading. Refresh.",
    gone: "The folder is no longer there.",
    creating: "The folder is still being created.",
    removing: "The folder is being removed.",
    failedFolder:
      "The folder was not fully created or removed. See the “Worktree” tab.",
    older: "adehq on the computer cannot show unsaved changes yet. Update it.",
  },
  commits: {
    title: "New commits",
    notIn: (target: string) =>
      `These changes are in Git but not in ${target} yet.`,
    afterHandIn:
      "The agent made these changes after the hand-in, and the task does not have them yet.",
    withHandedIn:
      "Changes already handed in are shown too: another branch was merged in after the hand-in.",
    lastCommit:
      "There is nothing to compare with, so only the last commit is shown.",
    allHandedIn: "All commits are handed in. See “Task changes”.",
    none: "No new commits.",
    noFiles: "Together these commits change nothing.",
    noneYet: "No commits yet.",
    detached:
      "There is no branch right now. During a rebase only the commits already moved are shown.",
    count: (commits: number) => `Commits: ${number(commits)}`,
    comparedWith: (id: string) => `compared with ${id}`,
    loading: "Reading commits…",
    slow: "The commits could not be read in 10 seconds. Try again.",
  },
};

const ru: typeof en = {
  title: "Не сохранено в Git",
  note: (folder) =>
    `Эти правки есть только в папке «${folder}». Если её удалить, они пропадут.`,
  branch: (branch) => `Ветка ${branch}`,
  noBranch: "Без ветки",
  commit: (id) => `последний коммит ${id}`,
  noCommit: "коммитов ещё нет",
  read: (time) => `прочитано в ${time}`,
  refresh: "Обновить",
  loading: "Читаем папку…",
  none: "Несохранённых правок нет. Файлы, которые Git игнорирует, здесь не показаны.",
  newCommit: (id) => `С прошлого просмотра последний коммит сменился: ${id}.`,
  merging: "Идёт слияние веток, поэтому здесь видны и правки из другой ветки.",
  key_name:
    "Содержимое скрыто: в файлах с таким именем могут лежать пароли и ключи.",
  folder: (count) =>
    count === null
      ? "Новая папка, файлов очень много. Список не показан."
      : `Новая папка, файлов: ${number(count)}. Список не показан.`,
  repository: "Отдельный Git-репозиторий. Его файлы здесь не показаны.",
  outside: "Файл лежит вне этой папки, содержимое не показано.",
  unreadable: "Файл не удалось прочитать.",
  binary: "Двоичный или очень большой файл, содержимое не показано.",
  cutFile: "Показана только часть изменений этого файла.",
  cutList: (shown, total) =>
    total === null
      ? `Показано файлов: ${number(shown)}. Их больше, точное число неизвестно.`
      : `Показано файлов: ${number(shown)} из ${number(total)}. Остальные смотрите в папке на компьютере.`,
  issues: {
    queueBusy:
      "Git занят другой работой в этом проекте. Обновите через минуту.",
    slow: "За 10 секунд папку прочитать не удалось: она очень большая или диск занят. Попробуйте ещё раз.",
    tooMany:
      "Сейчас читаются другие изменения. Обновите через несколько секунд.",
    moved: "Пока мы читали, в папке сменился коммит или ветка. Обновите.",
    gone: "Папки больше нет на месте.",
    creating: "Папка ещё создаётся.",
    removing: "Папка сейчас удаляется.",
    failedFolder:
      "Папка создана или удалена не до конца. Подробности на вкладке «Worktree».",
    older:
      "adehq на компьютере ещё не умеет показывать несохранённые правки. Обновите его.",
  },
  commits: {
    title: "Новые коммиты",
    notIn: (target) => `Эти правки уже в Git, но в ${target} их ещё нет.`,
    afterHandIn: "Эти правки агент сделал после сдачи, в задаче их ещё нет.",
    withHandedIn:
      "Здесь видны и уже сданные правки: после сдачи в ветку вливали другую.",
    lastCommit: "Сравнить не с чем, поэтому показан только последний коммит.",
    allHandedIn: "Все коммиты сданы. Они в «Изменениях по задаче».",
    none: "Новых коммитов нет.",
    noFiles: "Вместе эти коммиты ничего не меняют.",
    noneYet: "Коммитов ещё нет.",
    detached:
      "Ветки сейчас нет. Если идёт rebase, видны только уже перенесённые коммиты.",
    count: (commits) => `Коммитов: ${number(commits)}`,
    comparedWith: (id) => `сравнение с ${id}`,
    loading: "Читаем коммиты…",
    slow: "За 10 секунд прочитать коммиты не удалось. Попробуйте ещё раз.",
  },
};

export const folderText = () => (language() === "ru" ? ru : en);
