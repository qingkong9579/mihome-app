; 米家设备（MiHome Device）Windows 安装程序 —— NSIS 脚本
; 学习 Argus / Tauri 的打包思路：MUI2 向导 + 卸载器 + 开始菜单快捷方式 + 注册表卸载项，
; 支持静默安装（/S）供应用内自动更新调用。
;
; 与 Argus 的差异（有意为之）：Argus 装到 C:\Program Files（需管理员）；本应用装到
; %LOCALAPPDATA%\Programs\mihome-gpui（per-user，免 UAC），这样自动更新能全程静默、
; 不弹权限框。安装目录用 /D=<dir> 覆盖，portable 运行也能就地升级。
;
; 构建（CI 或本地）：
;   makensis -DVERSION=0.5.1 -DSTAGE=installer-stage installer.nsi
; 其中 STAGE 目录需包含：mihome-gpui.exe、assets\brand\*、assets\tools\*（含 go2rtc.exe）、
; LICENSE、README.md，以及 icons\icon.ico（图标）。

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

Unicode true

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef STAGE
  !define STAGE "."
!endif
!define APPNAME "米家设备"
!define APPNAME_EN "MiHome Device"
!define PUBLISHER "mihome-app"
!define APP_EXE "mihome-gpui.exe"
!define WEBSITE "https://github.com/qingkong9579/mihome-app"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPNAME_EN}"

Name "${APPNAME} ${VERSION}"
OutFile "mihome-gpui-setup-${VERSION}.exe"
InstallDir "$LOCALAPPDATA\Programs\mihome-gpui"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
SetCompressorDictSize 64

; ---- 界面 ----
!define MUI_ICON "${STAGE}\icons\icon.ico"
!define MUI_UNICON "${STAGE}\icons\icon.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "欢迎安装 ${APPNAME}"
!define MUI_WELCOMEPAGE_TEXT "本向导会把 ${APPNAME}（非官方米家桌面客户端）安装到你的电脑上。$\r$\n$\r$\n数据只保存在本机，不会自动上传任何账号或设备信息。"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "立即启动 ${APPNAME}"
!define MUI_FINISHPAGE_SHOWREADME "${WEBSITE}"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "在 GitHub 查看项目"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

; ---- 安装 ----
Section "主程序" SecMain
  SectionIn RO
  SetOutPath "$INSTDIR"
  File "${STAGE}\${APP_EXE}"
  File "${STAGE}\LICENSE"
  File "${STAGE}\README.md"

  SetOutPath "$INSTDIR\assets\brand"
  File /r "${STAGE}\assets\brand\*.*"
  SetOutPath "$INSTDIR\assets\tools"
  File /r "${STAGE}\assets\tools\*.*"

  ; 开始菜单快捷方式（不强制桌面图标，避免 clutter）
  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortCut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortCut "$SMPROGRAMS\${APPNAME}\卸载 ${APPNAME}.lnk" "$INSTDIR\uninstall.exe"

  ; 卸载器 + 控制面板注册表项
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr   HKCU "${UNINST_KEY}" "DisplayName"     "${APPNAME}"
  WriteRegStr   HKCU "${UNINST_KEY}" "DisplayVersion"  "${VERSION}"
  WriteRegStr   HKCU "${UNINST_KEY}" "Publisher"       "${PUBLISHER}"
  WriteRegStr   HKCU "${UNINST_KEY}" "URLInfoAbout"    "${WEBSITE}"
  WriteRegStr   HKCU "${UNINST_KEY}" "DisplayIcon"     "$INSTDIR\${APP_EXE}"
  WriteRegStr   HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr   HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr   HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1

  ; 估算安装大小（KB），供控制面板显示
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

; ---- 卸载 ----
Section "Uninstall"
  ; 先尝试结束正在运行的实例，避免文件占用
  nsExec::ExecToLog 'taskkill /F /IM ${APP_EXE}'
  Sleep 500

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\README.md"
  RMDir /r "$INSTDIR\assets"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\卸载 ${APPNAME}.lnk"
  RMDir "$SMPROGRAMS\${APPNAME}"

  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
