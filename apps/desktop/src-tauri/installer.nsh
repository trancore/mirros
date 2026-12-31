!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="mirrors LAN HTTPS" program="$INSTDIR\mirrors.exe"'
  Pop $0
  nsExec::ExecToLog 'netsh advfirewall firewall add rule name="mirrors LAN HTTPS" dir=in action=allow program="$INSTDIR\mirrors.exe" enable=yes profile=private protocol=TCP localport=8443 remoteip=LocalSubnet edge=no'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "mirrors could not add the required private-network firewall rule. Contact your Windows administrator."
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="mirrors LAN HTTPS" program="$INSTDIR\mirrors.exe"'
  Pop $0
!macroend
