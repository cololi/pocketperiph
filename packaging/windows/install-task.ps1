# Registers a per-user scheduled task that starts pocketperiphd at logon (hidden)
# and restarts it if it exits. No administrator rights needed.
$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA 'PocketPeriph'
$exe = Join-Path $dir 'pocketperiphd.exe'
if (-not (Test-Path $exe)) { throw "Copy pocketperiphd.exe to $dir first (see docs/SETUP-windows.md)." }
$log = Join-Path $dir 'pocketperiphd.log'
# conhost --headless (Windows 10 1809+) runs the console program without a window;
# cmd.exe sets the log level and appends output to the log file.
$action = New-ScheduledTaskAction -Execute 'conhost.exe' `
    -Argument "--headless cmd.exe /c set RUST_LOG=info&& `"$exe`" >> `"$log`" 2>&1" -WorkingDirectory $dir
$trigger = New-ScheduledTaskTrigger -AtLogOn -User "$env:USERDOMAIN\$env:USERNAME"
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1)
$principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName 'PocketPeriph' -Action $action -Trigger $trigger -Settings $settings `
    -Principal $principal -Description 'PocketPeriph desktop daemon' -Force | Out-Null
Start-ScheduledTask -TaskName 'PocketPeriph'
Write-Host "PocketPeriph registered and started. Log: $log"
