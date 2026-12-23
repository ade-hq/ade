; What Tauri's installer does not know of adehq: the core, which runs without a window, its task
; and login entry, and the person's data (platform.md 9.4). The core does the work itself, as
; `ade-core --installer <verb>` (crates/ade-core/src/installer.rs); this file says when, and what
; the person reads. Tauri includes it before its own variables and macros, so everything that uses
; those is a macro, inserted later.

!include LogicLib.nsh

!define ADE_CORE_SOURCE "${TAURIDIR}\binaries\ade-core-x86_64-pc-windows-msvc.exe"
!define ADE_LANG_RUSSIAN 1049
; Under the installer's own key: an uninstaller that ran for an update found start at login on.
!define ADE_LOGIN_MARK "StartAtLogin"
; Longer than the core's own limit for a stop, 45 s, so the core's answer comes first.
!define ADE_VERB_LIMIT 90000

Var AdePreviousDir
Var AdeBuild
Var AdeCoreWorks
Var AdeResult
Var AdeText
Var AdeFile
Var AdeTries

; A LangString cannot be made inside a section, so the language is chosen when the text is shown.
!macro AdeText english russian
  ${If} $LANGUAGE = ${ADE_LANG_RUSSIAN}
    StrCpy $AdeText "${russian}"
  ${Else}
    StrCpy $AdeText "${english}"
  ${EndIf}
!macroend

!macro AdeShow icon
  DetailPrint "$AdeText"
  ${If} ${Silent}
    !insertmacro WriteErrorToConsole "${PRODUCTNAME}: $AdeText$\n"
  ${ElseIf} $PassiveMode <> 1
    MessageBox MB_OK|${icon} "$AdeText"
  ${EndIf}
!macroend

; Only before the first change: the installer ends here with exit code 2.
!macro AdeGiveUp english russian
  !insertmacro AdeText "${english}" "${russian}"
  !insertmacro AdeShow MB_ICONSTOP
  Abort "$AdeText"
!macroend

; $AdeResult is the exit code, or a word when the program did not start or did not end.
!macro AdeCore program verb
  nsExec::ExecToLog /TIMEOUT=${ADE_VERB_LIMIT} '"${program}" --installer ${verb}'
  Pop $AdeResult
!macroend

; Waits up to 10 s until `file` can be replaced; $AdeResult is 0 then. Windows lets go of a program
; a moment after its end, and an agent's hook runs the core's program for a second or two.
!macro AdeWaitForFile file
  StrCpy $AdeTries 0
  ${Do}
    StrCpy $AdeResult 0
    ${IfNot} ${FileExists} "${file}"
      ${ExitDo}
    ${EndIf}
    ClearErrors
    FileOpen $AdeFile "${file}" a
    ${IfNot} ${Errors}
      FileClose $AdeFile
      ${ExitDo}
    ${EndIf}
    StrCpy $AdeResult 1
    IntOp $AdeTries $AdeTries + 1
    Sleep 250
  ${LoopUntil} $AdeTries >= 40
!macroend

; Without this, a silent install would skip a program in use and leave two versions side by side.
!macro AdeNeedFile file
  !insertmacro AdeWaitForFile "${file}"
  ${If} $AdeResult <> 0
    !insertmacro AdeGiveUp \
      "${file} is in use, so nothing was changed. Close the programs that use it and try again." \
      "Файл ${file} занят, поэтому ничего не изменено. Закройте программы, которые его используют, и попробуйте снова."
  ${EndIf}
!macroend

!macro AdeStopCore program
  ${If} $LANGUAGE = ${ADE_LANG_RUSSIAN}
    DetailPrint "Завершение работы ${PRODUCTNAME}"
  ${Else}
    DetailPrint "Stopping ${PRODUCTNAME}"
  ${EndIf}
  !insertmacro AdeCore "${program}" stop
!macroend

!macro AdeCoreStillRuns
  !insertmacro AdeGiveUp \
    "${PRODUCTNAME} did not stop in time, so nothing was changed. Try again in a minute." \
    "${PRODUCTNAME} не завершил работу вовремя, поэтому ничего не изменено. Попробуйте снова через минуту."
!macroend

; A program that was opened between the check above and the copy stays the old one: NSIS offers to
; skip it, and a silent install skips it by itself and goes on. The installer then ends here with
; exit code 3. /MBCS, because nsExec may take so short a line for UTF-16.
!macro AdeNeedBuild program name
  nsExec::ExecToStack /TIMEOUT=${ADE_VERB_LIMIT} /MBCS '"${program}" --version'
  Pop $AdeResult
  Pop $AdeText
  ${If} $AdeText != "${name} $AdeBuild"
    !insertmacro AdeText \
      "${PRODUCTNAME} is not fully installed, because one of its programs was in use. Close ${PRODUCTNAME} and run the installer again." \
      "${PRODUCTNAME} установлен не полностью, потому что одна из его программ была занята. Закройте ${PRODUCTNAME} и запустите установщик снова."
    !insertmacro AdeShow MB_ICONEXCLAMATION
    SetErrorLevel 3
    Abort "$AdeText"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  ReadRegStr $AdePreviousDir SHCTX "${MANUPRODUCTKEY}" ""
  ${If} $AdePreviousDir == $INSTDIR
  ${OrIfNot} ${FileExists} "$AdePreviousDir\ade-core.exe"
    StrCpy $AdePreviousDir ""
  ${EndIf}

  ; The window goes first, because an open one starts the core again.
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  ${If} $AdePreviousDir != ""
    !insertmacro CheckIfAppIsRunning "$AdePreviousDir\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  ${EndIf}

  ; The new core does the asking, so an older one need not know the verb.
  InitPluginsDir
  File "/oname=$PLUGINSDIR\ade-core.exe" "${ADE_CORE_SOURCE}"
  !insertmacro AdeStopCore "$PLUGINSDIR\ade-core.exe"
  ${If} $AdeResult != "0"
    !insertmacro AdeCoreStillRuns
  ${EndIf}

  !insertmacro AdeNeedFile "$INSTDIR\ade-core.exe"
  !insertmacro AdeNeedFile "$INSTDIR\${MAINBINARYNAME}.exe"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Before the task names the new programs and before the old folder is emptied.
  nsExec::ExecToStack /TIMEOUT=${ADE_VERB_LIMIT} /MBCS '"$PLUGINSDIR\ade-core.exe" --version'
  Pop $AdeResult
  Pop $AdeBuild
  ; Without the 9 characters of "ade-core ".
  StrCpy $AdeBuild $AdeBuild "" 9
  !insertmacro AdeNeedBuild "$INSTDIR\ade-core.exe" "ade-core"
  !insertmacro AdeNeedBuild "$INSTDIR\${MAINBINARYNAME}.exe" "ade-desktop"

  ReadRegStr $AdeText SHCTX "${MANUPRODUCTKEY}" "${ADE_LOGIN_MARK}"
  ${If} $AdeText == "1"
    !insertmacro AdeCore "$INSTDIR\ade-core.exe" register-at-login
  ${Else}
    !insertmacro AdeCore "$INSTDIR\ade-core.exe" register
  ${EndIf}
  ${If} $AdeResult == "0"
    DeleteRegValue SHCTX "${MANUPRODUCTKEY}" "${ADE_LOGIN_MARK}"
  ${Else}
    !insertmacro AdeText \
      "${PRODUCTNAME} is installed, but Windows did not accept its start at login. Check it in the settings of ${PRODUCTNAME}." \
      "${PRODUCTNAME} установлен, но Windows не приняла его запуск при входе. Проверьте его в настройках ${PRODUCTNAME}."
    !insertmacro AdeShow MB_ICONEXCLAMATION
  ${EndIf}

  ; Installed into another folder: the task now names the new one, so the old programs can go.
  ${If} $AdePreviousDir != ""
    !insertmacro AdeWaitForFile "$AdePreviousDir\ade-core.exe"
    Delete "$AdePreviousDir\ade-core.exe"
    Delete "$AdePreviousDir\${MAINBINARYNAME}.exe"
    Delete "$AdePreviousDir\uninstall.exe"
    RMDir "$AdePreviousDir"
  ${EndIf}
!macroend

; Without a core that runs, nothing here can remove what it registered or wrote: an antivirus took
; the unsigned program away, or the person deleted it.
!macro AdeLeftBehind
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} ${FileExists} "$LOCALAPPDATA\ADE\*.*"
    !insertmacro AdeText \
      "${PRODUCTNAME} is being removed, but ade-core.exe is missing or damaged, so two things stay: the task in Task Scheduler, in the folder ADE (or ADE Core among the startup apps), and your data in $LOCALAPPDATA\ADE. To clear both, install ${PRODUCTNAME} again, then remove it and choose to delete the data." \
      "${PRODUCTNAME} удаляется, но файла ade-core.exe нет или он повреждён, поэтому остаются задание в Планировщике заданий, в папке ADE (или ADE Core в автозагрузке), и ваши данные в $LOCALAPPDATA\ADE. Чтобы убрать и то и другое, установите ${PRODUCTNAME} снова, затем удалите и отметьте удаление данных."
  ${Else}
    !insertmacro AdeText \
      "${PRODUCTNAME} is being removed, but ade-core.exe is missing or damaged, so its task stays in Task Scheduler, in the folder ADE (or ADE Core among the startup apps). To clear it, install ${PRODUCTNAME} again and then remove it." \
      "${PRODUCTNAME} удаляется, но файла ade-core.exe нет или он повреждён, поэтому остаётся задание в Планировщике заданий, в папке ADE (или ADE Core в автозагрузке). Чтобы убрать его, установите ${PRODUCTNAME} снова и затем удалите."
  ${EndIf}
  !insertmacro AdeShow MB_ICONEXCLAMATION
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"

  StrCpy $AdeCoreWorks 0
  ${If} ${FileExists} "$INSTDIR\ade-core.exe"
    !insertmacro AdeStopCore "$INSTDIR\ade-core.exe"
    ; "error": the program did not start. An antivirus may only be reading it, so it is asked again
    ; when it is free.
    ${If} $AdeResult == "error"
      !insertmacro AdeNeedFile "$INSTDIR\ade-core.exe"
      !insertmacro AdeStopCore "$INSTDIR\ade-core.exe"
    ${EndIf}
    ; Still "error": it is damaged or gone. That must not keep ADE installed for ever.
    ${If} $AdeResult == "0"
      StrCpy $AdeCoreWorks 1
    ${ElseIf} $AdeResult != "error"
      !insertmacro AdeCoreStillRuns
    ${EndIf}
    !insertmacro AdeNeedFile "$INSTDIR\ade-core.exe"
  ${EndIf}

  ${If} $UpdateMode <> 1
    ${If} $AdeCoreWorks = 1
      ; The installer runs the uninstaller in its own folder, a person runs a copy of it.
      ${If} $EXEDIR == $INSTDIR
        !insertmacro AdeCore "$INSTDIR\ade-core.exe" starts-at-login
        ${If} $AdeResult == "0"
          WriteRegStr SHCTX "${MANUPRODUCTKEY}" "${ADE_LOGIN_MARK}" "1"
        ${EndIf}
      ${Else}
        DeleteRegValue SHCTX "${MANUPRODUCTKEY}" "${ADE_LOGIN_MARK}"
      ${EndIf}

      !insertmacro AdeCore "$INSTDIR\ade-core.exe" unregister
      ${If} $AdeResult != "0"
        !insertmacro AdeText \
          "Windows did not remove the task of ${PRODUCTNAME}. Delete it in Task Scheduler, in the folder ADE." \
          "Windows не удалила задание ${PRODUCTNAME}. Удалите его в Планировщике заданий, в папке ADE."
        !insertmacro AdeShow MB_ICONEXCLAMATION
      ${EndIf}

      ; Tauri's own box, "Delete the application data"; it is off unless the person ticks it.
      ${If} $DeleteAppDataCheckboxState = 1
        !insertmacro AdeCore "$INSTDIR\ade-core.exe" delete-data
        ${If} $AdeResult != "0"
          !insertmacro AdeText \
            "Some data of ${PRODUCTNAME} is in use and was not deleted. It is in $LOCALAPPDATA\ADE." \
            "Часть данных ${PRODUCTNAME} занята и не удалена. Они лежат в $LOCALAPPDATA\ADE."
          !insertmacro AdeShow MB_ICONEXCLAMATION
        ${EndIf}
      ${EndIf}
    ; Not when the installer runs the uninstaller: it registers the task anew a moment later.
    ${ElseIf} $EXEDIR != $INSTDIR
    ${OrIf} $DeleteAppDataCheckboxState = 1
      !insertmacro AdeLeftBehind
    ${EndIf}
  ${EndIf}
!macroend
