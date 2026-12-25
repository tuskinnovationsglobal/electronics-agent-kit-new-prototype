; Setup program hooks (tauri.bundle.conf.json, bundle.windows.nsis.installerHooks). The PATH work is done by
; scripts/install.ps1, embedded here, so the setup program and the one-line installer behave the same.
; scripts/test-nsis-hooks.ps1 compiles and runs these macros in CI.
!define EAK_HOOKS_DIR "${__FILEDIR__}"

!macro EAK_USER_PATH TAKE_OFF
  Push $0
  InitPluginsDir
  File "/oname=$PLUGINSDIR\eak-path.ps1" "${EAK_HOOKS_DIR}\..\..\..\..\scripts\install.ps1"
  System::Call 'kernel32::SetEnvironmentVariable(t "EAK_PATH_ONLY", t "$INSTDIR")'
  System::Call 'kernel32::SetEnvironmentVariable(t "EAK_UNINSTALL", t "${TAKE_OFF}")'
  nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\eak-path.ps1"'
  Pop $0
  DetailPrint "EAK on your user PATH: exit code $0"
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro EAK_USER_PATH "0"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  !insertmacro EAK_USER_PATH "1"
!macroend
