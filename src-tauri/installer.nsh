; Hooks for the uninstaller of the Windows installer (tauri.windows.conf.json, D135).

; The calendar links are in the Credential Manager of Windows, so they do not go away with the
; folder. Margin itself knows its entries and deletes them. An update keeps them. So does a new
; setup exe that removes the old version first: it runs the uninstaller in the install folder.
; Windows runs it from a copy in the temporary folder.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
  ${AndIf} $EXEDIR != $INSTDIR
    ; Ask to close Margin first. When the user says no, nothing is deleted.
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --forget-calendar-links'
  ${EndIf}
!macroend
