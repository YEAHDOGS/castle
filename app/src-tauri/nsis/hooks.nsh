; Castle's own steps in the Windows installer (tauri.windows.conf.json:
; bundle.windows.nsis.installerHooks).
;
; Uninstalling Castle from a computer that hosts a castle. The Castle service (CastleBox,
; castled/src/winservice.rs) is not in the app's folder: it is its own copy of castled in
; %ProgramFiles%\Castle Box, started by Windows, and it would go on running a castle whose
; settings nobody can reach any more. So the uninstaller removes it first, with the castled the
; app ships: `castled service remove`, what Settings > Storage > STOP HOSTING runs, through one
; Windows permission prompt (the uninstaller itself runs without one).
;
; - Only when the service is there (its registry key). Otherwise nothing runs, nothing is asked.
; - Never during an update. The app updating itself runs the installer with /UPDATE, which runs
;   this uninstaller with /UPDATE: the castle keeps running across updates. A passive run (/P)
;   that is not an update is how the installer replaces an older Castle with no questions, so
;   the service is left there as well.
; - Asked first when someone is there to answer: a newer Castle installed by hand over this one
;   runs this uninstaller too, and that must not stop the castle. A silent uninstall (/S) takes
;   Yes.
; - The vault is never touched. `service remove` stops and deletes the service and removes
;   %ProgramFiles%\Castle Box and the service's log; a folder that holds the vault is left
;   (winservice.rs, plan_remove). Nothing here deletes a file itself.
; - It never stops the uninstall: permission not given, or the service still there for any other
;   reason, is said once and the uninstall carries on.

!include LogicLib.nsh

!define CASTLE_SERVICE_KEY "SYSTEM\CurrentControlSet\Services\CastleBox"

!macro NSIS_HOOK_PREUNINSTALL
  Push $0
  ${If} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
    ClearErrors
    ReadRegStr $0 HKLM "${CASTLE_SERVICE_KEY}" "ImagePath"
    ${IfNot} ${Errors}
    ${AndIf} ${FileExists} "$INSTDIR\castled.exe"
    ${AndIf} ${Cmd} `MessageBox MB_YESNO|MB_ICONQUESTION "This computer is a castle: Castle runs on it as a Windows service, day and night.$\n$\nRemove the service too? The castle stops. Its files stay where they are.$\n$\nChoose No if you are only installing a newer Castle." /SD IDYES IDYES`
      DetailPrint "Removing the Castle service"
      ; Elevated (Windows asks), hidden, and waited for. A refusal sets the error flag: read below.
      ClearErrors
      ExecShellWait "runas" "$INSTDIR\castled.exe" "service remove" SW_HIDE
      ; Still there, and not on its way out (Windows marks a service it removes once the last
      ; program looking at it lets go): say so.
      ClearErrors
      ReadRegStr $0 HKLM "${CASTLE_SERVICE_KEY}" "ImagePath"
      ${IfNot} ${Errors}
        ClearErrors
        ReadRegDWORD $0 HKLM "${CASTLE_SERVICE_KEY}" "DeleteFlag"
        ${If} ${Errors}
          DetailPrint "The Castle service was not removed"
          MessageBox MB_OK|MB_ICONEXCLAMATION "The Castle service is still on this computer: Windows was not given permission to remove it.$\n$\nTo remove it later, install Castle again and choose Settings > Storage > STOP HOSTING." /SD IDOK
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ClearErrors
  Pop $0
!macroend
