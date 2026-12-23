$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$name = "iCloud Notes - Session Refresh ($env:USERNAME)"
$action = New-ScheduledTaskAction -Execute $env:ICLOUD_NOTES_APP -Argument '--refresh-session'
$interval = New-TimeSpan -Minutes 45
$trigger = New-ScheduledTaskTrigger -Once -At ((Get-Date) + $interval) -RepetitionInterval $interval
$principal = New-ScheduledTaskPrincipal -UserId $identity.User.Value -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -RunOnlyIfNetworkAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
$task = New-ScheduledTask -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Description 'Check an existing iCloud Notes session every 45 minutes while signed into Windows.'
Register-ScheduledTask -TaskName $name -InputObject $task | Out-Null
