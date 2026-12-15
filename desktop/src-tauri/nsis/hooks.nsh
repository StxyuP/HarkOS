!macro NSIS_HOOK_PREINSTALL
  nsExec::ExecToLog 'taskkill /F /T /IM hark-engine.exe'
  nsExec::ExecToLog 'taskkill /F /T /IM harkos-desktop.exe'
  nsExec::ExecToLog 'taskkill /F /T /IM HarkOS.exe'
  Sleep 400
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog 'taskkill /F /T /IM hark-engine.exe'
  nsExec::ExecToLog 'taskkill /F /T /IM harkos-desktop.exe'
  nsExec::ExecToLog 'taskkill /F /T /IM HarkOS.exe'
  Sleep 400
!macroend
