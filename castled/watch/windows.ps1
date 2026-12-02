# windows.ps1 -- what was installed, updated, removed or set to start on this Windows PC,
# and when, where, how and by whom, as far as the PC itself recorded it.
#
# Read-only: it reads event logs, the registry, Google's updater log and Windows' own lists,
# and changes nothing. castled runs it with no window (castled/src/watch.rs) and passes
# CASTLE_WATCH_SINCE (ms since 1970; 0 for the first look, which reads 30 days back).
# Only cmdlets and .NET are used, never another program, so no console window can open.
#
# Prints one row per line, cells separated by tabs (watch.rs reads them):
#   M  name  system  account                       this machine
#   E  at  kind  source  what  from  to  how  why  who  where  detail
#                                                  something that happened, with its time
#   I  type  key  label  value  detail             something present now (program, service,
#                                                  scheduled task, startup entry), compared
#                                                  with the previous look by castled
#   N  note                                        something this look could not read
$ErrorActionPreference = 'SilentlyContinue'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)

$sinceMs = 0
[void][int64]::TryParse([string]$env:CASTLE_WATCH_SINCE, [ref]$sinceMs)
if ($sinceMs -le 0) {
    $since = (Get-Date).AddDays(-30)
} else {
    # An overlap with the last look: castled drops what it already has.
    $since = [DateTimeOffset]::FromUnixTimeMilliseconds($sinceMs).LocalDateTime.AddHours(-6)
}
$epoch = New-Object DateTime 1970, 1, 1, 0, 0, 0, ([DateTimeKind]::Utc)

function Clean($text, [int]$max = 400) {
    if ($null -eq $text) { return '' }
    $t = (([string]$text) -replace '[\t\r\n]+', ' ').Trim()
    if ($t.Length -gt $max) { $t = $t.Substring(0, $max) }
    return $t
}
function Ms([datetime]$when) { return [int64]($when.ToUniversalTime() - $epoch).TotalMilliseconds }
function Row([string[]]$cells) { [Console]::Out.WriteLine((($cells | ForEach-Object { Clean $_ 1200 }) -join "`t")) }
function Ev($at, $kind, $source, $what, $from, $to, $how, $why, $who, $where, $detail) {
    Row @('E', (Ms $at), $kind, $source, $what, $from, $to, $how, $why, $who, $where, (Clean $detail 600))
}
function Item($type, $key, $label, $value, $detail) { Row @('I', $type, $key, $label, $value, $detail) }
function Note($text) { Row @('N', $text) }

$accounts = @{}
function Account($sid) {
    if ($null -eq $sid) { return '' }
    $key = [string]$sid
    if (-not $accounts.ContainsKey($key)) {
        $name = $key
        try { $name = (New-Object System.Security.Principal.SecurityIdentifier($key)).Translate([System.Security.Principal.NTAccount]).Value } catch { }
        $accounts[$key] = $name
    }
    return $accounts[$key]
}
function Events([hashtable]$filter) {
    $filter['StartTime'] = $since
    return @(Get-WinEvent -FilterHashtable $filter -ErrorAction SilentlyContinue | Sort-Object TimeCreated, RecordId)
}
function FirstLine($text) { return (([string]$text) -split "`r?`n")[0] }

# ---- This machine --------------------------------------------------------------------
$os = Get-CimInstance Win32_OperatingSystem
Row @('M', $env:COMPUTERNAME, "$($os.Caption) $($os.Version)", "$env:USERDOMAIN\$env:USERNAME")

# ---- Windows Installer (MSI): installs, removals, repairs, failures ------------------
# 1040 says which package file a transaction runs; the install or removal after it is from it.
$package = ''
foreach ($e in (Events @{ LogName = 'Application'; ProviderName = 'MsiInstaller'; Id = 1033, 1034, 1035, 1040, 11708 })) {
    $p = $e.Properties
    if ($e.Id -eq 1040) { $package = [string]$p[0].Value; continue }
    $who = Account $e.UserId
    $how = 'Windows Installer (msiexec)'
    $why = "Started by $who"
    if ($package -match '\\WinGet\\') {
        $how = 'winget, the Windows package manager, downloaded the package and ran Windows Installer'
        $why = "Someone or a script ran winget as $who"
    } elseif ($package -match '\\WindowsApps\\') {
        $how = 'A Microsoft Store app package ran Windows Installer while it was being installed or updated'
        $why = 'Part of a Store app install or update'
    } elseif ($package -match '\\(Temp|SystemTemp)\\') {
        $how = 'An installer unpacked itself to a temporary folder and ran Windows Installer'
    } elseif ($package -match '\\Installer\\[0-9a-f]+\.msi$') {
        $how = 'Windows Installer ran its own cached copy of the package (a repair, change or removal)'
    }
    switch ($e.Id) {
        # A failed install is also logged as 1033 with a non-zero status; 11708 tells it once.
        1033 { if ([string]$p[3].Value -eq '0') { Ev $e.TimeCreated 'install' 'Windows Installer' $p[0].Value '' $p[1].Value $how $why $who $package "$($p[4].Value); status $($p[3].Value)" } }
        1034 { Ev $e.TimeCreated 'remove' 'Windows Installer' $p[0].Value $p[1].Value '' $how $why $who $package "$($p[4].Value); status $($p[3].Value)" }
        1035 { Ev $e.TimeCreated 'change' 'Windows Installer' $p[0].Value '' $p[1].Value $how $why $who $package "Reconfigured; $($p[4].Value); status $($p[3].Value)" }
        11708 { Ev $e.TimeCreated 'failed' 'Windows Installer' ((FirstLine $e.Message) -replace '^Product: ', '' -replace ' -- Installation failed\.?$', '') '' '' $how $why $who $package (FirstLine $e.Message) }
    }
    $package = ''
}

# ---- Services installed (System 7045) -------------------------------------------------
foreach ($e in (Events @{ LogName = 'System'; ProviderName = 'Service Control Manager'; Id = 7045 })) {
    $p = $e.Properties
    Ev $e.TimeCreated 'service' 'Service Control Manager' $p[0].Value '' '' "A new service was registered: $($p[2].Value), $($p[3].Value), runs as $($p[4].Value)" "Installed by $(Account $e.UserId)" (Account $e.UserId) $p[1].Value "Starts: $($p[3].Value); account: $($p[4].Value)"
}

# ---- Windows Update (System 19 installed, 20 failed) ----------------------------------
foreach ($e in (Events @{ LogName = 'System'; ProviderName = 'Microsoft-Windows-WindowsUpdateClient'; Id = 19, 20 })) {
    $title = [string]$e.Properties[0].Value
    if ($e.Id -eq 19) {
        Ev $e.TimeCreated 'update' 'Windows Update' $title '' '' 'Windows Update downloaded and installed it' 'Windows Update installs updates on its own schedule' 'SYSTEM' '' ''
    } else {
        Ev $e.TimeCreated 'failed' 'Windows Update' $title '' '' 'Windows Update tried to install it' 'Windows Update installs updates on its own schedule' 'SYSTEM' '' (FirstLine $e.Message)
    }
}

# ---- App packages (Store and MSIX): added, registered, removed -------------------------
foreach ($e in (Events @{ LogName = 'Microsoft-Windows-AppXDeploymentServer/Operational'; Id = 400 })) {
    $m = [regex]::Match([string]$e.Message, 'Deployment (\w+) operation .*? on Package (\S+?) from')
    if (-not $m.Success) { continue }
    $op = $m.Groups[1].Value
    $full = $m.Groups[2].Value
    $parts = $full -split '_'
    $kind = @{ Add = 'install'; Register = 'install'; Remove = 'remove'; Update = 'update' }[$op]
    if (-not $kind) { continue } # Stage and DeStage only move files ready for one of these
    $did = @{ Add = 'added the package'; Register = 'registered the package for an account'; Remove = 'removed the package'; Update = 'updated the package' }[$op]
    $from = if ($kind -eq 'remove') { $parts[1] } else { '' }
    $to = if ($kind -eq 'remove') { '' } else { $parts[1] }
    Ev $e.TimeCreated $kind 'App packages' $parts[0] $from $to "Windows' app installer $did""Asked for by $(Account $e.UserId) (the Store, winget or an app's own updater)" (Account $e.UserId) $full ''
}

# ---- Restarts and crashes ----------------------------------------------------------------
foreach ($e in (Events @{ LogName = 'System'; Id = 1074, 6008, 41 })) {
    $p = $e.Properties
    switch ($e.Id) {
        1074 { Ev $e.TimeCreated 'system' 'Windows' "A $($p[4].Value) was asked for"'' '' "Asked for by $($p[0].Value)" "Reason given: $($p[2].Value) $($p[5].Value)" $p[6].Value '' '' }
        6008 { Ev $e.TimeCreated 'system' 'Windows' 'Shut down without warning' '' '' 'The last shutdown was not clean' 'Power loss, a crash or a forced power-off' '' '' (FirstLine $e.Message) }
        41 { Ev $e.TimeCreated 'system' 'Windows' 'Restarted without shutting down cleanly' '' '' 'The system stopped responding, crashed or lost power' 'Kernel-Power 41' '' '' '' }
    }
}

# ---- Microsoft Defender: threats found and protection switched off ----------------------
foreach ($e in (Events @{ LogName = 'Microsoft-Windows-Windows Defender/Operational'; Id = 1116, 1117, 5001 })) {
    $what = @{ 1116 = 'Threat found'; 1117 = 'Action taken on a threat'; 5001 = 'Real-time protection was turned off' }[[int]$e.Id]
    Ev $e.TimeCreated 'security' 'Microsoft Defender' $what '' '' '' '' '' '' ([string]$e.Message)
}

# ---- Google's updater: Chrome and the other Google apps, which Windows does not log ------
$googleApps = @{
    '{8a69d345-d564-463c-aff1-a69d9e530f96}' = 'Google Chrome'
    '{8237e44a-0054-442c-b6b6-ea0509993955}' = 'Google Chrome Beta'
    '{401c381f-e0de-4b85-8bd8-3f3f14fbda57}' = 'Google Chrome Dev'
    '{4ea16ac7-fd5a-47c3-875b-dbf4a2008c20}' = 'Google Chrome Canary'
    '{44fc7fe2-65ce-487c-93f4-edee46eeaaab}' = 'Google Updater'
    '{430fd4d0-b729-4f61-aa34-91526481799d}' = 'Google Updater'
    '{2c7ed102-d237-41b3-9a78-7ec8ca5a4692}' = 'Google Updater (enterprise companion)'
    '{b210701e-ffc4-49e3-932b-370728c72662}' = 'Google Chrome Platform Runtime'
    '{fda5d8b4-5c08-4c5a-b2d7-2b59c1c13c0e}' = 'Google Drive'
}
$policy = Get-ItemProperty 'HKLM:\SOFTWARE\Policies\Google\Update'
$policyWords = if ($null -eq $policy) {
    'No Google Update policy is set on this PC, so it updates whenever it likes.'
} else {
    "Google Update policy: UpdateDefault=$($policy.UpdateDefault), AutoUpdateCheckPeriodMinutes=$($policy.AutoUpdateCheckPeriodMinutes)."
}
$googleLogs = @(
    @{ Path = "${env:ProgramFiles(x86)}\Google\GoogleUpdater\updater.log"; Scope = 'for every account (system-wide)' },
    @{ Path = "$env:ProgramFiles\Google\GoogleUpdater\updater.log"; Scope = 'for every account (system-wide)' },
    @{ Path = "$env:LOCALAPPDATA\Google\GoogleUpdater\updater.log"; Scope = "for $env:USERNAME only" }
)
$seenLogs = @{}
foreach ($log in $googleLogs) {
    foreach ($file in @("$($log.Path).old", $log.Path)) {
        if (-not (Test-Path -LiteralPath $file) -or $seenLogs.ContainsKey($file)) { continue }
        $seenLogs[$file] = $true
        $info = Get-Item -LiteralPath $file
        if ($info.LastWriteTime -lt $since) { continue }
        $command = @{}; $request = @{}; $url = @{}; $periodic = @{}; $pending = @{}
        foreach ($line in [System.IO.File]::ReadLines($file)) {
            $m = [regex]::Match($line, '^\[(\d+):\d+:(\d\d)(\d\d)/(\d\d)(\d\d)(\d\d)\.(\d{3}):[^\]]*\] (.*)$')
            if (-not $m.Success) { continue }
            $proc = $m.Groups[1].Value
            $text = $m.Groups[8].Value
            if ($text.StartsWith('Version: ') -and $text.Contains('command line: ')) { $command[$proc] = $text.Substring($text.IndexOf('command line: ') + 14); continue }
            if ($text -match 'RunPeriodicTasks') { $periodic[$proc] = $true; continue }
            if ($text -match 'Sending Omaha request: (\{.+\})\s*$') { $request[$proc] = $Matches[1]; continue }
            if ($text -match 'url fetcher response started for: (\S+)') { $url[$proc] = $Matches[1]; continue }
            if ($text -match 'Installing update for (\{[0-9a-fA-F-]+\})') {
                $when = New-Object DateTime ($info.LastWriteTime.Year), ([int]$m.Groups[2].Value), ([int]$m.Groups[3].Value), ([int]$m.Groups[4].Value), ([int]$m.Groups[5].Value), ([int]$m.Groups[6].Value), ([int]$m.Groups[7].Value), ([DateTimeKind]::Local)
                if ($when -gt $info.LastWriteTime.AddDays(1)) { $when = $when.AddYears(-1) } # the log has no year
                $pending[$proc] = @{ App = $Matches[1].ToLower(); At = $when; Installer = ''; Url = $url[$proc]; Request = $request[$proc] }
                continue
            }
            if ($text -match 'Running application installer: (.+)$' -and $pending.ContainsKey($proc)) { $pending[$proc].Installer = $Matches[1]; continue }
            if ($text -match 'Installer exit code: (-?\d+)' -and $pending.ContainsKey($proc)) {
                $code = [int]$Matches[1]
                $job = $pending[$proc]
                $pending.Remove($proc)
                if ($job.At -lt $since) { continue }
                $name = $googleApps[$job.App]
                if (-not $name) { $name = "Google app $($job.App)" }
                $to = ([regex]::Match($job.Installer, '(\d+\.\d+\.\d+\.\d+)_')).Groups[1].Value
                $from = ''
                try {
                    $asked = ($job.Request | ConvertFrom-Json).request.apps | Where-Object { $_.appid -eq $job.App } | Select-Object -First 1
                    if ($asked) { $from = [string]$asked.version }
                } catch { }
                $runner = [string]$command[$proc]
                $by = if ($runner -match '--system') { 'SYSTEM, as the Google Updater Windows service' } else { "$env:USERNAME, as Google's per-account updater" }
                $trigger = if ($periodic[$proc]) { "its own timer (it wakes about every five hours, $($log.Scope))" } else { 'a request (Chrome''s About page, or a Google installer asking for it)' }
                $host_ = if ($job.Url) { ([uri]$job.Url).Host } else { 'Google' }
                $exe = Split-Path -Leaf (($job.Installer -split '"')[1])
                if (-not $exe) { $exe = $job.Installer }
                $args_ = ($job.Installer -replace '^".*?"\s*', '')
                $kind = if ($code -eq 0) { 'update' } else { 'failed' }
                Ev $job.At $kind 'Google Updater' $name $from $to "Google Updater downloaded it from $host_ and ran $exe $args_" "Started by $trigger. $policyWords" $by $file "Installer exit code $code; download $($job.Url)"
            }
        }
    }
}

# ---- What is there now, for castled to compare with the previous look --------------------
$uninstall = @(
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
)
foreach ($entry in (Get-ItemProperty $uninstall)) {
    if (-not $entry.DisplayName -or $entry.SystemComponent -eq 1 -or $entry.ParentKeyName) { continue }
    $scope = if ($entry.PSPath -match 'HKEY_CURRENT_USER') { "only $env:USERNAME" } else { 'every account' }
    $where = if ($entry.InstallLocation) { $entry.InstallLocation } else { $entry.UninstallString }
    Item 'program' $entry.DisplayName $entry.DisplayName $entry.DisplayVersion "$($entry.Publisher) | for $scope | $where | dated $($entry.InstallDate)"
}
foreach ($app in (Get-AppxPackage)) {
    if ($app.IsFramework -or $app.IsResourcePackage) { continue }
    Item 'app' $app.Name $app.Name ([string]$app.Version) "$($app.Publisher) | $($app.InstallLocation)"
}
foreach ($svc in (Get-CimInstance Win32_Service)) {
    # Per-account services get a new suffix at every sign-in (CDPUserSvc_1a2b3): kept without it.
    $base = $svc.Name -replace '_[0-9a-f]{4,8}$', ''
    Item 'service' $base ($svc.DisplayName -replace '_[0-9a-f]{4,8}$', '') "$($svc.StartMode) as $($svc.StartName): $($svc.PathName)" ''
}
foreach ($task in (Get-ScheduledTask)) {
    $actions = ($task.Actions | ForEach-Object { "$($_.Execute) $($_.Arguments)".Trim() }) -join ' ; '
    $state = if ($task.State -eq 'Disabled') { ' (switched off)' } else { '' }
    Item 'task' "$($task.TaskPath)$($task.TaskName)" "$($task.TaskPath)$($task.TaskName)" "$actions$state" $task.Author
}
foreach ($place in @('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run', 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce', 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run', 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run', 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce')) {
    $values = Get-ItemProperty -LiteralPath $place
    if (-not $values) { continue }
    $short = $place -replace 'SOFTWARE\\(WOW6432Node\\)?Microsoft\\Windows\\CurrentVersion\\', ''
    foreach ($prop in $values.PSObject.Properties) {
        if ($prop.Name -like 'PS*') { continue }
        Item 'startup' "$short\$($prop.Name)" "$($prop.Name) ($short)" ([string]$prop.Value) ''
    }
}
foreach ($folder in @([Environment]::GetFolderPath('Startup'), [Environment]::GetFolderPath('CommonStartup'))) {
    if (-not $folder) { continue }
    foreach ($file in (Get-ChildItem -LiteralPath $folder -File)) {
        Item 'startup' $file.FullName "$($file.Name) (Startup folder)" "$($file.Length) bytes, changed $($file.LastWriteTime.ToString('s'))" ''
    }
}

try { [void](Get-WinEvent -LogName Security -MaxEvents 1 -ErrorAction Stop) } catch {
    Note 'The Security log needs an administrator, so Windows sign-ins and process starts were not read.'
}
