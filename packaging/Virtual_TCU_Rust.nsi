; Virtual TCU Rust — NSIS Windows Installer Script
Unicode True
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "FileFunc.nsh"

!define APP_NAME "Virtual TCU Rust"
!define APP_EXE "Virtual_TCU_Rust.exe"
!define APP_VERSION "1.0.0.0"
!define APP_DISPLAY_VERSION "v1.0.0"
!define APP_PUBLISHER "henry-flynn"
!define UNINST_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\VirtualTCURust"

Name "${APP_NAME}"
OutFile "..\desktop-rs\target\release\Virtual_TCU_Rust_v1.0.0_Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Virtual_TCU_Rust"
InstallDirRegKey HKCU "${UNINST_REG_KEY}" "InstallLocation"
RequestExecutionLevel user

VIProductVersion "${APP_VERSION}"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "FileDescription" "${APP_NAME} 安装程序"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "ProductVersion" "${APP_DISPLAY_VERSION}"
VIAddVersionKey "LegalCopyright" "GNU AGPL-3.0"

!define MUI_ICON "..\desktop-rs\assets\icon.ico"
!define MUI_UNICON "..\desktop-rs\assets\icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "立即运行 Virtual TCU Rust"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"

Section "Virtual TCU Rust 主程序（必选）" SecMain
  SectionIn RO

  DetailPrint "正在检查并关闭运行中的 ${APP_EXE}..."
  nsExec::ExecToLog 'taskkill /F /IM "${APP_EXE}"'
  Pop $0
  Sleep 600

  SetOutPath "$INSTDIR"
  File "..\desktop-rs\target\release\Virtual_TCU_Rust.exe"
  File "..\LICENSE"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0

  WriteRegStr HKCU "${UNINST_REG_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "DisplayVersion" "${APP_DISPLAY_VERSION}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_REG_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_REG_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_REG_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINST_REG_KEY}" "EstimatedSize" $0
SectionEnd

Section "创建开始菜单快捷方式" SecStartMenu
  CreateDirectory "$SMPROGRAMS\Virtual TCU Rust"
  CreateShortcut "$SMPROGRAMS\Virtual TCU Rust\Virtual TCU Rust.lnk" "$INSTDIR\${APP_EXE}"
  CreateShortcut "$SMPROGRAMS\Virtual TCU Rust\卸载 Virtual TCU Rust.lnk" "$INSTDIR\Uninstall.exe"
SectionEnd

Section "创建桌面快捷方式" SecDesktop
  CreateShortcut "$DESKTOP\Virtual TCU Rust.lnk" "$INSTDIR\${APP_EXE}"
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} "安装 Virtual TCU Rust 主程序与开源许可证文件。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartMenu} "在开始菜单创建启动与卸载快捷方式。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "在桌面创建启动快捷方式。"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  nsExec::ExecToLog 'taskkill /F /IM "${APP_EXE}"'
  Pop $0
  Sleep 600

  Delete "$DESKTOP\Virtual TCU Rust.lnk"
  Delete "$SMPROGRAMS\Virtual TCU Rust\Virtual TCU Rust.lnk"
  Delete "$SMPROGRAMS\Virtual TCU Rust\卸载 Virtual TCU Rust.lnk"
  RMDir "$SMPROGRAMS\Virtual TCU Rust"

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINST_REG_KEY}"
SectionEnd