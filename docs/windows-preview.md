## Windows 11 x64 preview

Download the **setup.exe** asset below. This is an unsigned development build.
Windows may show a SmartScreen warning. Verify the SHA-256 against the attached
`SHA256SUMS.txt` before deciding whether to install it. In PowerShell, from
the folder containing both downloads, run the following command.

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath ((Get-Content -LiteralPath .\SHA256SUMS.txt -Raw).Trim() -split '  ', 2)[1]
```

Open OpenDive and press **Alt+Space**. If Windows has reserved that shortcut,
the welcome screen shows the active alternative. Select **Preview a shortcut**
to see an example without sending any input. The first local commands need
no model or API key. Voice requires a configured speech engine such as Hex.

This preview includes browser shortcuts, Google search by default, a Live
pointer with adjustable speed, and preliminary transcription during quiet
pauses with auto-discovered Hex. Check **Settings → General** for the Windows
emergency shortcut. Stop is also available from the system tray.

This is a prerelease. End-to-end testing with a Windows microphone and real
desktop applications is pending. Save your work before trying desktop control.
