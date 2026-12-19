; Tauri NSIS 安装器钩子(tauri.conf.json bundle.windows.nsis.installerHooks)。
; 在模板顶部 !include:LogicLib 已由 MUI2 引入,可用 ${If};宏在 !insertmacro
; 处展开,运行期 $INSTDIR / $UpdateMode 可直接引用。
; 内嵌 CLI 落 resources/<triple>/,triple 随构建变,经 cmd for 通配一层目录定位;
; 失败只写安装日志,不让安装失败——首启引导门会兜底。
; 本文件含中文,须保持 UTF-8 BOM(makensis 无 BOM 时按系统码页读源)。
Var RemoveDaemon

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "Installing background service planet-portd..."
  nsExec::ExecToLog 'cmd /c for %d in ("$INSTDIR\resources\*") do @"%d\planet-port.exe" install --yes --no-downgrade --json'
  Pop $0
  ${If} $0 != 0
    DetailPrint "planet-portd install did not complete (exit $0); open Planet Port to retry"
  ${EndIf}
!macroend

; 升级(模板把 /UPDATE 传入卸载器)时不动 daemon,新安装器的 POSTINSTALL 会按需
; 升级;真正卸载则弹确认框,默认「是」= 移除服务(数据目录保留),静默卸载取 /SD 默认
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    StrCpy $RemoveDaemon 1
    MessageBox MB_YESNO|MB_DEFBUTTON1|MB_ICONQUESTION "同时移除后台服务 planet-portd？数据目录将保留。$\r$\nAlso remove the background service planet-portd? Your data directory is kept." /SD IDYES IDYES +2 IDNO +1
    StrCpy $RemoveDaemon 0
    ${If} $RemoveDaemon = 1
      DetailPrint "Removing background service planet-portd..."
      nsExec::ExecToLog 'cmd /c for %d in ("$INSTDIR\resources\*") do @"%d\planet-port.exe" uninstall --json'
      Pop $0
      ${If} $0 != 0
        DetailPrint "planet-portd removal did not complete (exit $0); run: planet-port uninstall"
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend
