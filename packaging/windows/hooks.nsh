; Steps that Impulse adds to Tauri's installer.

!macro NSIS_HOOK_PREINSTALL
  ; The installer replaces files, but never removes any. So keep the list of
  ; what the version before brought, and Impulse removes the difference.
  IfFileExists "$INSTDIR\files.txt" 0 +2
    CopyFiles /SILENT "$INSTDIR\files.txt" "$INSTDIR\files.old.txt"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; An update shouldn't ask anything. It starts Impulse next, whose window may
  ; only come to the front if the program that the user clicked in lets it: -1
  ; is any program.
  StrCmp $UpdateMode "1" 0 not_update
  System::Call 'user32::AllowSetForegroundWindow(i -1)'
  Goto eapo_done
not_update:

  ; Equalizer APO applies the EQ. If it isn't there, offer to download its own
  ; installer from SourceForge and run it. It writes this in the 64-bit view.
  SetRegView 64
  ReadRegStr $0 HKLM "SOFTWARE\EqualizerAPO" "InstallPath"
  SetRegView lastused
  StrCmp $0 "" 0 eapo_done

  MessageBox MB_YESNO|MB_ICONQUESTION \
    "Impulse uses Equalizer APO to process system audio, and it is not installed.$\r$\n$\r$\nDownload and install it now (~10 MB from SourceForge)?$\r$\nA reboot will be needed once after its installation." \
    /SD IDNO IDNO eapo_done

  DetailPrint "Downloading Equalizer APO..."
  nsExec::ExecToLog 'powershell -NoProfile -ExecutionPolicy Bypass -Command \
    "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
     Invoke-WebRequest -UseBasicParsing -Uri \
     ''https://sourceforge.net/projects/equalizerapo/files/latest/download'' \
     -OutFile ''$TEMP\EqualizerAPO-Setup.exe''"'
  Pop $1
  StrCmp $1 "0" 0 eapo_download_failed

  DetailPrint "Running the Equalizer APO installer..."
  ExecWait '"$TEMP\EqualizerAPO-Setup.exe"'
  Delete "$TEMP\EqualizerAPO-Setup.exe"
  Goto eapo_done

eapo_download_failed:
  MessageBox MB_OK|MB_ICONEXCLAMATION \
    "Could not download Equalizer APO. Impulse will guide you through installing it on first launch."

eapo_done:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Delete "$INSTDIR\files.old.txt"
!macroend
