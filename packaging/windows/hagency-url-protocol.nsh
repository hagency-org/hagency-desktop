!ifndef HAGENCY_URL_PROTOCOL_NSH
!define HAGENCY_URL_PROTOCOL_NSH
!include "LogicLib.nsh"

; Insert in the per-user install section after hagency.exe has been installed.
!macro RegisterHagencyUrlProtocol
  WriteRegStr HKCU "Software\Classes\hagency" "" "URL:Hagency"
  WriteRegStr HKCU "Software\Classes\hagency" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\hagency\DefaultIcon" "" '"$INSTDIR\hagency.exe",0'
  WriteRegStr HKCU "Software\Classes\hagency\shell\open\command" "" '"$INSTDIR\hagency.exe" "%1"'
!macroend

; Leave a newer installation's registration intact.
!macro UnregisterHagencyUrlProtocol
  Push $0
  ReadRegStr $0 HKCU "Software\Classes\hagency\shell\open\command" ""
  ${If} $0 == '"$INSTDIR\hagency.exe" "%1"'
    DeleteRegKey HKCU "Software\Classes\hagency"
  ${EndIf}
  Pop $0
!macroend
!endif
