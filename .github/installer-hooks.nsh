; Up to build 37 the installer also put test tools next to Tarn. An update only
; adds and replaces files, so take them away here.
!macro NSIS_HOOK_POSTINSTALL
  Delete "$INSTDIR\playcheck.exe"
  Delete "$INSTDIR\probe.exe"
  Delete "$INSTDIR\soak.exe"
!macroend
