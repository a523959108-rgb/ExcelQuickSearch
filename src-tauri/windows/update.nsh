; Declare this page before Tauri's welcome page. The hook is included before
; Tauri defines VERSION and its variables, so emit the functions in the later
; top-level PREFINISHPAGE hook. Keep the standard NSIS install/uninstall logic.
Page custom EqsOfferUpdate EqsAcceptUpdate

!macro NSIS_HOOK_PREFINISHPAGE
  LangString eqsUpdate 2052 "更新"
  LangString eqsUpdate 1033 "Update"
  LangString eqsTitle 2052 "更新 ${PRODUCTNAME}"
  LangString eqsTitle 1033 "Update ${PRODUCTNAME}"
  LangString eqsVersion 2052 "已安装 $ExistingVersion 版，可更新至 ${VERSION} 版。"
  LangString eqsVersion 1033 "Version $ExistingVersion is installed. Update to ${VERSION}."
  LangString eqsFolder 2052 "更新将使用原安装目录"
  LangString eqsFolder 1033 "The existing installation folder will be used"
  LangString eqsInfo 2052 "更新会关闭正在运行的 ${PRODUCTNAME}，保留数据库、图钉和设置。请先保存工作，等待同步或导出完成。$\r$\n$\r$\n更新完成后，安装窗口会自动关闭。请从原快捷方式打开软件。"
  LangString eqsInfo 1033 "The update closes ${PRODUCTNAME} and keeps your databases, pins and settings. Save your work and wait for any sync or export to finish.$\r$\n$\r$\nSetup closes when done. Reopen the app from your usual shortcut."
  LangString eqsDowngrade 2052 "已安装 $ExistingVersion 版，无法降级到 ${VERSION} 版。请使用相同或更新的安装包。"
  LangString eqsDowngrade 1033 "Version $ExistingVersion is already installed. Please use an installer for that version or later."

  Function EqsOfferUpdate
    ; Tauri's .onInit handles unattended installs, including downgrade checks.
    ${If} $PassiveMode = 1
    ${OrIf} $UpdateMode = 1
      Abort
    ${EndIf}
    ReadRegStr $ExistingVersion SHCTX "${UNINSTKEY}" "DisplayVersion"
    ${IfThen} $ExistingVersion == "" ${|} Abort ${|}
    nsis_tauri_utils::SemverCompare "${VERSION}" $ExistingVersion
    Pop $VersionCompareResult
    ${If} $VersionCompareResult = -1
      MessageBox MB_ICONSTOP|MB_OK "$(eqsDowngrade)"
      SetErrorLevel 2
      Quit
    ${EndIf}
    ; Leave same-version maintenance and incomplete registrations to Tauri.
    ${If} $VersionCompareResult != 1
    ${OrIf} $PreviousInstallDir == ""
    ${OrIfNot} ${FileExists} "$PreviousInstallDir\${MAINBINARYNAME}.exe"
      Abort
    ${EndIf}

    !insertmacro MUI_HEADER_TEXT "$(eqsTitle)" "$(eqsVersion)"
    nsDialogs::Create 1018
    Pop $0
    ${IfThen} $0 == error ${|} Abort ${|}
    ${NSD_CreateLabel} 0 5u 100% 12u "$(eqsFolder)"
    Pop $0
    ${NSD_CreateLabel} 0 20u 100% 35u "$PreviousInstallDir"
    Pop $0
    ${NSD_CreateLabel} 0 62u 100% 75u "$(eqsInfo)"
    Pop $0
    GetDlgItem $0 $HWNDPARENT 1
    SendMessage $0 ${WM_SETTEXT} 0 "STR:$(eqsUpdate)"
    nsDialogs::Show
  FunctionEnd

  Function EqsAcceptUpdate
    ; As with /P /UPDATE, skip uninstall, keep shortcuts and let Tauri's
    ; Restart Manager close only the app running from this installation.
    StrCpy $INSTDIR $PreviousInstallDir
    StrCpy $UpdateMode 1
    StrCpy $PassiveMode 1
  FunctionEnd
!macroend
