<#
.SYNOPSIS
    Castle -- the test unit: check a file or folder for malware in a throwaway, offline unit.
.DESCRIPTION
    Hand it something you do not trust (a download, an installer, a folder off a USB
    stick). It starts a unit that exists for this one check, reads every file in it,
    writes a report, and the unit is gone. Nothing in the sample is ever run, and the
    unit has no network, so nothing in it can call out or reach the rest of the house.

    Two engines, one scanner (docker/testunit/castle-scan), the same report from both:

      container   The quick one, and the default when Docker is here. No network, a
                  read-only system, no capabilities, an unprivileged account; the
                  sample is mounted read-only where it lies (nothing is copied) and the
                  container is removed when the check ends. Up in a second or two.
      vm          The strong one. A QEMU machine with a kernel of its own, no network
                  card, its system disk a snapshot. The sample goes in as a read-only
                  disk (a tar archive of it, so it is copied once, and that takes as
                  long as copying it does). The first use builds the VM's disk from
                  Debian's cloud image (about five minutes, needs the internet once).
                  A container shares the computer's kernel; this does not. Use it for
                  anything you actually fear.

    What the scanner does: SHA-256 and real type of every file, a reading of every
    Windows program (imports, packers, signature, overlay), a search for the text
    malware carries (miner addresses, commands that switch Defender off, ...), Inno
    Setup installers unpacked and read the same way, and ClamAV over all of it.

    What it cannot do: say that a program is safe. It reads; it does not run. A new
    piece of malware that no signature knows and that hides its text passes as
    "nothing found". The report says this too.

    ClamAV's signatures are fetched when the image or the VM disk is built, because a
    unit has no network. They are fetched again when they are more than a week old
    (CASTLE_TESTUNIT_MAX_AGE_DAYS), or with -Update; -NoUpdate never fetches.

    Exit code: 0 nothing found, 2 suspicious, 3 known malware, 1 the check did not run.
.EXAMPLE
    .\testunit.ps1 C:\Users\me\Downloads\setup.exe
    .\testunit.ps1 D:\some-folder -Engine vm
    .\testunit.ps1 -SelfTest                 # known-bad test files made inside the unit
    .\testunit.ps1 -SelfTest -Engine vm
    .\testunit.ps1 -Build -Engine vm         # build the VM disk now, check nothing
    .\testunit.ps1 -Update                   # fresh signatures
    .\testunit.ps1 .\file.zip -Json          # only the report, as JSON, on standard output
    .\testunit.ps1 -Remove                   # delete the image and the VM disk (reports stay)
#>
param (
    [Parameter(Position = 0)]
    [string]$Path,
    # auto: the container when Docker is here, else the VM. docker and qemu are accepted too.
    [ValidateSet("auto", "container", "vm", "docker", "qemu")]
    [string]$Engine = "auto",
    # Where the report is written (JSON). Default: app/data/clonewars/testunit/reports/.
    [string]$Report,
    # Print only the report, as JSON, on standard output; progress goes to standard error.
    [switch]$Json,
    # Make known-bad test files inside the unit and check that they are caught.
    [switch]$SelfTest,
    [switch]$Build,
    [switch]$Update,
    [switch]$NoUpdate,
    [switch]$Remove,
    [int]$MemoryGB = 0,
    [int]$Cores = 0,
    [int]$TimeoutMin = 0
)

$ErrorActionPreference = "Stop"
$ModuleRoot = Join-Path $PSScriptRoot "modules"
. (Join-Path $ModuleRoot "quiet.ps1")
. (Join-Path $ModuleRoot "containers.ps1")
. (Join-Path $ModuleRoot "hardware.ps1")
. (Join-Path $ModuleRoot "launch.ps1")

$DataDir = if ($env:CASTLE_CLONEWARS_DATA) { $env:CASTLE_CLONEWARS_DATA } else { Join-Path (Join-Path (Split-Path $PSScriptRoot -Parent) "data") "clonewars" }
$UnitDir = Join-Path $DataDir "testunit"
$Folder = Join-Path (Join-Path $PSScriptRoot "docker") "testunit"
$Tag = Get-CastleImageTag -Kind "testunit" -Folder $Folder
$Recipe = $Tag.Split(":")[1]
$Label = "net.wearedogs.castle.testunit"
$Mark = "CASTLE-REPORT:"
$MaxAgeDays = if ($env:CASTLE_TESTUNIT_MAX_AGE_DAYS -as [int]) { [int]$env:CASTLE_TESTUNIT_MAX_AGE_DAYS } else { 7 }
$OnLinux = ($PSVersionTable.OS -like "*Linux*") -or ($IsLinux -eq $true)
$Id = -join ((1..8) | ForEach-Object { "{0:x}" -f (Get-Random -Maximum 16) })
if ($Engine -eq "docker") { $Engine = "container" }
if ($Engine -eq "qemu") { $Engine = "vm" }

# With -Json standard output carries the report and nothing else.
function Say {
    param ([string]$Text = "", [string]$Color = "White")
    if ($Json) { [Console]::Error.WriteLine($Text) } else { Write-Host $Text -ForegroundColor $Color }
}
function Invoke-Calm {
    # The shared modules print with Write-Host; with -Json that must not reach standard output.
    param ([scriptblock]$Block)
    if ($Json) { & $Block 6>$null } else { & $Block }
}
function Stop-Unit {
    param ([string]$Text)
    Say "  [FAIL] $Text" Red
    Exit 1
}

# What the unit said, line by line, whichever engine it ran in.
$Script:Packed = $null
$Script:Failure = $null
$Script:BuildOk = $null
function Receive-UnitLine {
    param ([string]$Line)
    $Line = $Line.TrimEnd("`r")
    if (-not $Line) { return }
    if ($Line.StartsWith($Mark)) { $Script:Packed = $Line.Substring($Mark.Length).Trim(); return }
    if ($Line.StartsWith("CASTLE-UNIT-FAILED") -or $Line.StartsWith("CASTLE-BUILD-FAILED")) { $Script:Failure = $Line; return }
    if ($Line.StartsWith("CASTLE-BUILD-OK")) { $Script:BuildOk = $Line.Substring(15).Trim(); return }
    if ($Line -match '^\[(scan|unit|build)\] ') { Say "    | $Line" DarkGray }
}

function Start-Hidden {
    # A program with no window of its own, its output ours to read (see modules/quiet.ps1).
    param ([string]$FilePath, [string[]]$Arguments)
    $Psi = [System.Diagnostics.ProcessStartInfo]::new()
    $Psi.FileName = $FilePath
    foreach ($A in $Arguments) { [void]$Psi.ArgumentList.Add([string]$A) }
    $Psi.UseShellExecute = $false
    $Psi.CreateNoWindow = $true
    $Psi.RedirectStandardOutput = $true
    $Psi.RedirectStandardError = $true
    return [System.Diagnostics.Process]::Start($Psi)
}

function ConvertFrom-Packed {
    # base64 of gzip of JSON, as castle-scan prints it.
    param ([string]$Text)
    $In = [System.IO.MemoryStream]::new([Convert]::FromBase64String($Text))
    $Gz = [System.IO.Compression.GZipStream]::new($In, [System.IO.Compression.CompressionMode]::Decompress)
    $Reader = [System.IO.StreamReader]::new($Gz, [System.Text.Encoding]::UTF8)
    try { return $Reader.ReadToEnd() } finally { $Reader.Dispose() }
}

function Get-AgeDays {
    # Days since the date in "ClamAV 1.4.3/27839/Thu Dec  3 09:25:14 2026"; $null when unreadable.
    param ([string]$VersionLine)
    $Parts = $VersionLine.Trim().Split("/")
    if ($Parts.Count -lt 3) { return $null }
    $When = [datetime]::MinValue
    $Text = ($Parts[2] -replace '\s+', ' ').Trim()
    if ([datetime]::TryParseExact($Text, "ddd MMM d HH:mm:ss yyyy", [cultureinfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::None, [ref]$When)) {
        return [math]::Max(0, [int]([datetime]::Now - $When).TotalDays)
    }
    return $null
}

# ==============================================================================
# The container engine
# ==============================================================================

function Build-UnitImage {
    param ([switch]$Fresh)
    $Arguments = @("build", "--progress", "plain", "-t", $Tag, "--label", "$Label=image")
    # A new value makes Docker run the signature layer again instead of reusing it.
    if ($Fresh) { $Arguments += @("--build-arg", "SIGNATURES=$([DateTime]::UtcNow.ToString('s'))") }
    $Arguments += $Folder
    Say "  [DOCKER] Building $Tag (Debian, ClamAV and its signatures: a few minutes the first time)..." Cyan
    $R = if ($Json) { Invoke-Quiet docker $Arguments } else { Invoke-Quiet docker $Arguments -Stream }
    if ($R.ExitCode -ne 0) {
        if ($Json) { [Console]::Error.WriteLine($R.Err) }
        return $false
    }
    # Older builds of the unit are of no use once this one exists.
    foreach ($Old in (Invoke-Docker images "castle/testunit" --format "{{.Repository}}:{{.Tag}}").Lines) {
        if ($Old -ne $Tag -and $Old -notlike "*<none>*") { Invoke-Docker rmi $Old | Out-Null }
    }
    Invoke-Docker image prune -f --filter "label=$Label" | Out-Null
    return $true
}

function Install-UnitImage {
    if (-not (Invoke-Calm { Initialize-DockerEngine })) { Exit 1 }
    $Have = (Invoke-Docker image inspect $Tag).ExitCode -eq 0
    if (-not $Have -or $Update) {
        if (-not (Build-UnitImage -Fresh:$Update)) {
            if (-not $Have) { Stop-Unit "The unit's image could not be built (the first build needs the internet)." }
            Say "  [!] Fresh signatures could not be fetched; the check uses the ones it has." Yellow
        }
        return
    }
    if ($NoUpdate) { return }
    $Version = Invoke-Docker run --rm --network none --entrypoint clamscan $Tag --version
    $Age = Get-AgeDays $Version.Out
    if ($null -ne $Age -and $Age -gt $MaxAgeDays) {
        Say "  [i] ClamAV's signatures are $Age days old; fetching new ones." Yellow
        if (-not (Build-UnitImage -Fresh)) { Say "  [!] They could not be fetched; the check uses the ones it has." Yellow }
    }
}

function Invoke-ContainerUnit {
    param ([string]$Sample, [string]$SampleName, [int]$LimitMin)
    $Name = "castle-testunit-$Id"
    $Memory = if ($MemoryGB -gt 0) { $MemoryGB } else { 3 }
    $Cpu = if ($Cores -gt 0) { [math]::Min($Cores, [Environment]::ProcessorCount) } else { [math]::Min(4, [Environment]::ProcessorCount) }
    # The account inside: nobody. On Linux the person's own number instead, so files only
    # they may read can be read; never root.
    $User = "65534:65534"
    if ($OnLinux) {
        $Uid = (Invoke-Quiet id @("-u")).Out.Trim()
        $Gid = (Invoke-Quiet id @("-g")).Out.Trim()
        if ($Uid -match '^\d+$' -and $Uid -ne "0") { $User = "${Uid}:$Gid" }
    }
    $Arguments = @(
        "run", "--rm", "--name", $Name, "--label", "$Label=$Id",
        "--network", "none",                       # no way out, no way in
        "--read-only",                             # its own system cannot be changed
        "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
        "--pids-limit", "512", "--memory", "${Memory}g", "--memory-swap", "${Memory}g", "--cpus", "$Cpu",
        "--user", $User,
        "--tmpfs", "/tmp:rw,noexec,nosuid,nodev,size=256m",
        "--mount", "type=volume,target=/work"      # scratch space; nameless, so --rm deletes it
    )
    if ($SelfTest) { $Arguments += @($Tag, "--self-test", "--engine", "container") }
    else {
        # docker reads --mount as comma-separated fields: a path with a comma or a quote is quoted.
        $Source = "source=$Sample"
        if ($Source -match '[,"]') { $Source = '"' + ($Source -replace '"', '""') + '"' }
        $Arguments += @("--mount", "type=bind,$Source,target=/sample/item,readonly", $Tag, "/sample/item", "--name=$SampleName", "--engine", "container")
    }
    Say "  [UNIT] Container ${Name}: no network, read-only, removed when it ends." Cyan
    $P = Start-Hidden "docker" $Arguments
    $Errors = $P.StandardError.ReadToEndAsync()
    $Sw = [System.Diagnostics.Stopwatch]::StartNew()
    $Next = $P.StandardOutput.ReadLineAsync()
    $TimedOut = $false
    while ($true) {
        if ($Next.Wait(500)) {
            if ($null -eq $Next.Result) { break }
            Receive-UnitLine $Next.Result
            $Next = $P.StandardOutput.ReadLineAsync()
        }
        elseif (-not $TimedOut -and $Sw.Elapsed.TotalMinutes -gt $LimitMin) {
            $TimedOut = $true
            Invoke-Docker kill $Name | Out-Null
        }
    }
    $P.WaitForExit()
    if ($TimedOut) { Stop-Unit "The check did not finish within $LimitMin minutes and was stopped (-TimeoutMin gives it longer)." }
    if (-not $Script:Packed) {
        $Why = $Errors.GetAwaiter().GetResult().Trim()
        if ($P.ExitCode -eq 137) { $Why = "it ran out of memory ($Memory GB; -MemoryGB gives it more). $Why" }
        Stop-Unit "The unit ended without a report (exit code $($P.ExitCode)). $Why"
    }
}

# ==============================================================================
# The VM engine
# ==============================================================================

function Get-QemuPath { param ([string]$Text) return ($Text -replace ',', ',,') }

function Get-UnitFirmware {
    # The same places modules/launch.ps1 looks: a code image and a template for the variables.
    $Pairs = if ($OnLinux) {
        @(
            @{ Code = "/usr/share/OVMF/OVMF_CODE_4M.fd"; Vars = "/usr/share/OVMF/OVMF_VARS_4M.fd" },
            @{ Code = "/usr/share/OVMF/OVMF_CODE.fd"; Vars = "/usr/share/OVMF/OVMF_VARS.fd" },
            @{ Code = "/usr/share/edk2/x86_64/OVMF_CODE.fd"; Vars = "/usr/share/edk2/x86_64/OVMF_VARS.fd" },
            @{ Code = "/usr/share/edk2/x86_64/OVMF_CODE.4m.fd"; Vars = "/usr/share/edk2/x86_64/OVMF_VARS.4m.fd" },
            @{ Code = "/usr/share/edk2/ovmf/OVMF_CODE.fd"; Vars = "/usr/share/edk2/ovmf/OVMF_VARS.fd" }
        )
    }
    else {
        $Share = Join-Path $Script:QemuDir "share"
        @(
            @{ Code = (Join-Path $Share "edk2-x86_64-code.fd"); Vars = (Join-Path $Share "edk2-i386-vars.fd") },
            @{ Code = (Join-Path $Share "OVMF_CODE.fd"); Vars = (Join-Path $Share "OVMF_VARS.fd") }
        )
    }
    return $Pairs | Where-Object { (Test-Path $_.Code) -and (Test-Path $_.Vars) } | Select-Object -First 1
}

function Invoke-UnitVm {
    <#
        Starts one QEMU machine with no window, follows what it writes to the report port
        until it powers off, and returns $true when it ended by itself. Every machine gets:
        the system disk, UEFI, a console log and the report port. -Online adds a network
        card (the build only); everything else has none.
    #>
    param (
        [string]$Disk, [switch]$Snapshot, [string]$Vars, [string]$WorkDir,
        [switch]$Online, [string[]]$More = @(), [int]$LimitMin
    )
    $Firmware = Get-UnitFirmware
    if (-not $Firmware) { Stop-Unit "UEFI firmware for QEMU was not found (on Linux: the 'ovmf' or 'edk2-ovmf' package)." }
    $Hardware = Get-HostHardwareProfile
    $Memory = if ($MemoryGB -gt 0) { $MemoryGB } else { 3 }
    $Cpu = if ($Cores -gt 0) { [math]::Min($Cores, [Environment]::ProcessorCount) } else { [math]::Min(4, [Environment]::ProcessorCount) }
    $Accel = if ($OnLinux) { "kvm" } else { "whpx" }
    $Console = Join-Path $WorkDir "console.log"
    $ReportLog = Join-Path $WorkDir "report.log"
    Set-Content -LiteralPath $ReportLog -Value "" -NoNewline
    $RootDrive = "file=$(Get-QemuPath $Disk),if=none,id=root,format=qcow2,cache=unsafe,discard=unmap"
    if ($Snapshot) { $RootDrive += ",snapshot=on" }   # writes go to a temporary file QEMU deletes
    $Arguments = @(
        "-accel", $Accel, "-accel", "tcg",
        "-cpu", $Hardware.CpuProfile, "-smp", "$Cpu", "-m", "${Memory}G",
        "-display", "none", "-monitor", "none", "-no-reboot",
        "-drive", "if=pflash,format=raw,readonly=on,file=$(Get-QemuPath $Firmware.Code)",
        "-drive", "if=pflash,format=raw,file=$(Get-QemuPath $Vars)",
        "-drive", $RootDrive, "-device", "virtio-blk-pci,drive=root,bootindex=0",
        "-chardev", "file,id=con,path=$(Get-QemuPath $Console)", "-serial", "chardev:con",
        "-device", "virtio-serial-pci",
        "-chardev", "file,id=rep,path=$(Get-QemuPath $ReportLog)",
        "-device", "virtserialport,chardev=rep,name=castle.report"
    )
    $Arguments += if ($Online) { @("-nic", "user,model=virtio-net-pci") } else { @("-nic", "none") }
    $Arguments += $More

    $Exe = if (-not $OnLinux -and (Test-Path $Script:QemuSystemWindowed)) { $Script:QemuSystemWindowed } else { $Script:QemuSystem }
    $P = Start-Hidden $Exe $Arguments
    $Errors = $P.StandardError.ReadToEndAsync()
    [void]$P.StandardOutput.ReadToEndAsync()
    Say "  [UNIT] QEMU machine started (PID $($P.Id)), $(if ($Online) { 'with a network card for its one-time setup' } else { 'no network card' })." Cyan

    $Sw = [System.Diagnostics.Stopwatch]::StartNew()
    $At = 0L
    $Rest = ""
    $TimedOut = $false
    while ($true) {
        $Done = $P.WaitForExit(700)
        try {
            $Stream = [System.IO.FileStream]::new($ReportLog, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite -bor [System.IO.FileShare]::Delete)
            try {
                if ($Stream.Length -gt $At) {
                    [void]$Stream.Seek($At, [System.IO.SeekOrigin]::Begin)
                    $Bytes = [byte[]]::new($Stream.Length - $At)
                    $Got = $Stream.Read($Bytes, 0, $Bytes.Length)
                    $At += $Got
                    $Rest += [System.Text.Encoding]::UTF8.GetString($Bytes, 0, $Got)
                }
            }
            finally { $Stream.Dispose() }
        }
        catch { }
        while (($Cut = $Rest.IndexOf("`n")) -ge 0) {
            Receive-UnitLine $Rest.Substring(0, $Cut)
            $Rest = $Rest.Substring($Cut + 1)
        }
        if ($Done) { break }
        if ($Sw.Elapsed.TotalMinutes -gt $LimitMin) {
            $TimedOut = $true
            try { $P.Kill() } catch { }   # this machine only: the PID we started
            $P.WaitForExit()
            break
        }
    }
    if ($Rest) { Receive-UnitLine $Rest }
    $Script:VmErrors = $Errors.GetAwaiter().GetResult().Trim()
    $Script:VmSeconds = [int]$Sw.Elapsed.TotalSeconds
    return (-not $TimedOut)
}

function Save-Console {
    # The console of a machine that failed, kept where it can be read.
    param ([string]$WorkDir)
    $From = Join-Path $WorkDir "console.log"
    if (-not (Test-Path -LiteralPath $From)) { return "" }
    $To = Join-Path $UnitDir "last-console.log"
    Copy-Item -LiteralPath $From -Destination $To -Force
    return " The machine's console is in $To."
}

function Get-CloudImage {
    # Debian's own cloud image, the start of the VM disk. start.ps1 debian-x11 uses the same file.
    $File = Join-Path $DataDir "debian-13-generic-amd64.qcow2"
    if (Test-Path -LiteralPath $File) { return $File }
    $Base = "https://cloud.debian.org/images/cloud/trixie/latest"
    $Part = "$File.part"
    Say "  [NET] Downloading Debian 13's cloud image (about 420 MB)..." Cyan
    $Before = $ProgressPreference
    $ProgressPreference = "SilentlyContinue"
    try {
        Invoke-WebRequest -Uri "$Base/debian-13-generic-amd64.qcow2" -OutFile $Part -UseBasicParsing
        $Sums = (Invoke-WebRequest -Uri "$Base/SHA512SUMS" -UseBasicParsing).Content
    }
    catch { Stop-Unit "The image could not be downloaded: $($_.Exception.Message)" }
    finally { $ProgressPreference = $Before }
    if ($Sums -is [byte[]]) { $Sums = [System.Text.Encoding]::ASCII.GetString($Sums) }
    $Want = ($Sums -split "`n" | Where-Object { $_ -match '^([0-9a-f]{128})\s+\*?debian-13-generic-amd64\.qcow2\s*$' } | Select-Object -First 1)
    $Is = (Get-FileHash -LiteralPath $Part -Algorithm SHA512).Hash.ToLower()
    if (-not $Want -or -not $Want.StartsWith($Is)) {
        Remove-Item -LiteralPath $Part -Force
        Stop-Unit "The downloaded image does not match Debian's published SHA-512; it was deleted."
    }
    Move-Item -LiteralPath $Part -Destination $File
    return $File
}

function Get-UnitBase {
    # The built disk of this recipe and the note beside it, or $null when there is none yet.
    $Disk = Join-Path $UnitDir "base-$Recipe.qcow2"
    $Note = Join-Path $UnitDir "base-$Recipe.json"
    if ((Test-Path -LiteralPath $Disk) -and (Test-Path -LiteralPath $Note)) {
        return @{ Disk = $Disk; Vars = (Join-Path $UnitDir "base-$Recipe.vars.fd"); Note = (Get-Content -LiteralPath $Note -Raw | ConvertFrom-Json) }
    }
    return $null
}

function Build-UnitBase {
    if (-not (Invoke-Calm { Test-QemuInstalled })) { Exit 1 }
    $Firmware = Get-UnitFirmware
    if (-not $Firmware) { Stop-Unit "UEFI firmware for QEMU was not found (on Linux: the 'ovmf' or 'edk2-ovmf' package)." }
    $Cloud = Get-CloudImage
    $Work = Join-Path $UnitDir "build-$Id"
    $Seed = Join-Path $Work "seed"
    New-Item -ItemType Directory -Path $Seed -Force | Out-Null
    $Disk = Join-Path $Work "disk.qcow2"
    $Vars = Join-Path $Work "vars.fd"
    try {
        Say "  [DISK] Building the unit's VM disk from $(Split-Path $Cloud -Leaf) (about five minutes, once)..." Cyan
        # A copy of its own: the cloud image stays as it was, and this disk needs nothing beside it.
        $R = Invoke-Quiet $Script:QemuImg @("convert", "-O", "qcow2", $Cloud, $Disk)
        if ($R.ExitCode -ne 0) { Stop-Unit "qemu-img convert failed: $($R.Err.Trim())" }
        $R = Invoke-Quiet $Script:QemuImg @("resize", $Disk, "8G")
        if ($R.ExitCode -ne 0) { Stop-Unit "qemu-img resize failed: $($R.Err.Trim())" }
        Copy-Item -LiteralPath $Firmware.Vars -Destination $Vars -Force

        # cloud-init's instructions: the template, with the package names and the unit's files put in.
        $Read = { param ($Name) ([System.IO.File]::ReadAllText((Join-Path $Folder $Name)) -replace "`r", "") }
        $Packages = (& $Read "castle-packages") -split "`n" | Where-Object { $_ -and $_ -notmatch '^\s*#' } | ForEach-Object { "  - $($_.Trim())" }
        $Files = @(
            @{ Name = "castle-scan"; To = "/usr/local/bin/castle-scan"; Mode = "0755" },
            @{ Name = "castle-testunit-vm"; To = "/usr/local/sbin/castle-testunit-vm"; Mode = "0755" },
            @{ Name = "castle-testunit-build"; To = "/usr/local/sbin/castle-testunit-build"; Mode = "0755" },
            @{ Name = "castle-testunit.service"; To = "/etc/systemd/system/castle-testunit.service"; Mode = "0644" }
        ) | ForEach-Object {
            $Content = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes((& $Read $_.Name)))
            "  - path: $($_.To)`n    permissions: '$($_.Mode)'`n    encoding: b64`n    content: $Content"
        }
        $UserData = (& $Read "castle-vm-user-data").Replace("@@PACKAGES@@", ($Packages -join "`n")).Replace("@@FILES@@", ($Files -join "`n"))
        $Plain = [System.Text.UTF8Encoding]::new($false)
        [System.IO.File]::WriteAllText((Join-Path $Seed "user-data"), $UserData, $Plain)
        [System.IO.File]::WriteAllText((Join-Path $Seed "meta-data"), "instance-id: castle-testunit-$Recipe`nlocal-hostname: castle-testunit`n", $Plain)

        $More = @(
            "-blockdev", "driver=vvfat,node-name=cidata,dir=$(Get-QemuPath $Seed),label=CIDATA,rw=off,read-only=on",
            "-device", "virtio-blk-pci,drive=cidata"
        )
        $Script:BuildOk = $null
        $Script:Failure = $null
        $Ended = Invoke-UnitVm -Disk $Disk -Vars $Vars -WorkDir $Work -Online -More $More -LimitMin 40
        if (-not $Ended -or -not $Script:BuildOk) {
            $Why = if (-not $Ended) { "it did not finish within 40 minutes" } elseif ($Script:Failure) { $Script:Failure } else { "the machine ended without saying it was done. $($Script:VmErrors)" }
            Stop-Unit "The VM disk could not be built: $Why.$(Save-Console $Work)"
        }
        # Only now is it the unit's disk; older recipes go.
        Get-ChildItem -LiteralPath $UnitDir -Filter "base-*" -File -ErrorAction SilentlyContinue | Remove-Item -Force
        Move-Item -LiteralPath $Disk -Destination (Join-Path $UnitDir "base-$Recipe.qcow2")
        Move-Item -LiteralPath $Vars -Destination (Join-Path $UnitDir "base-$Recipe.vars.fd")
        $Note = @{ built = [DateTime]::UtcNow.ToString("s") + "Z"; clamav = $Script:BuildOk; recipe = $Recipe }
        [System.IO.File]::WriteAllText((Join-Path $UnitDir "base-$Recipe.json"), ($Note | ConvertTo-Json), $Plain)
        Say ("  [OK] VM disk built in {0:N0} s ({1})." -f $Script:VmSeconds, $Script:BuildOk) Green
    }
    finally {
        if (Test-Path -LiteralPath $Work) { Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

function Install-UnitBase {
    if (-not (Invoke-Calm { Test-QemuInstalled })) { Exit 1 }
    $Base = Get-UnitBase
    if (-not $Base -or $Update) {
        if ($Base -and $Update) { Say "  [i] Building the VM disk again for fresh signatures." Yellow }
        Build-UnitBase
        return
    }
    if ($NoUpdate) { return }
    $Age = Get-AgeDays ([string]$Base.Note.clamav)
    if ($null -ne $Age -and $Age -gt $MaxAgeDays) {
        Say "  [i] ClamAV's signatures are $Age days old; building the VM disk again for new ones." Yellow
        Build-UnitBase
    }
}

function New-SampleArchive {
    # The sample as one tar file, which the VM reads as a disk. .NET writes it: no outside tool.
    param ([string]$Sample, [string]$SampleName, [string]$Archive)
    Add-Type -AssemblyName System.Formats.Tar -ErrorAction SilentlyContinue
    if ($SelfTest) {
        $Flag = Join-Path (Split-Path $Archive -Parent) ".castle-selftest"
        Set-Content -LiteralPath $Flag -Value "self-test"
        $Sample = $Flag
        $SampleName = ".castle-selftest"
    }
    if (Test-Path -LiteralPath $Sample -PathType Container) {
        [System.Formats.Tar.TarFile]::CreateFromDirectory($Sample, $Archive, $true)
    }
    else {
        $Out = [System.IO.File]::Create($Archive)
        try {
            $Writer = [System.Formats.Tar.TarWriter]::new($Out, [System.Formats.Tar.TarEntryFormat]::Pax, $true)
            try { $Writer.WriteEntry($Sample, $SampleName) } finally { $Writer.Dispose() }
        }
        finally { $Out.Dispose() }
    }
    # A disk is whole sectors; a tar file already is, this only guards the odd case.
    $Odd = (Get-Item -LiteralPath $Archive).Length % 512
    if ($Odd) {
        $Out = [System.IO.File]::Open($Archive, [System.IO.FileMode]::Append)
        try { $Out.Write([byte[]]::new(512 - $Odd), 0, 512 - $Odd) } finally { $Out.Dispose() }
    }
}

function Invoke-VmUnit {
    param ([string]$Sample, [string]$SampleName, [long]$SampleBytes, [int]$LimitMin)
    $Base = Get-UnitBase
    $Work = Join-Path $UnitDir "run-$Id"
    New-Item -ItemType Directory -Path $Work -Force | Out-Null
    $Keep = ""
    try {
        $Archive = Join-Path $Work "sample.tar"
        if (-not $SelfTest) { Say ("  [UNIT] Packing the sample for the VM ({0:N1} MB)..." -f ($SampleBytes / 1MB)) Cyan }
        try { New-SampleArchive -Sample $Sample -SampleName $SampleName -Archive $Archive }
        catch { Stop-Unit "The sample could not be packed: $($_.Exception.Message)" }
        # Room to unpack the sample and whatever its installers hold. Sparse: it takes what is used.
        $Scratch = Join-Path $Work "scratch.qcow2"
        $ScratchGB = [math]::Ceiling(($SampleBytes * 1.2) / 1GB) + 12
        $R = Invoke-Quiet $Script:QemuImg @("create", "-f", "qcow2", $Scratch, "${ScratchGB}G")
        if ($R.ExitCode -ne 0) { Stop-Unit "qemu-img create failed: $($R.Err.Trim())" }
        $Vars = Join-Path $Work "vars.fd"
        Copy-Item -LiteralPath $Base.Vars -Destination $Vars -Force
        $More = @(
            "-drive", "file=$(Get-QemuPath $Archive),if=none,id=sample,format=raw,readonly=on",
            "-device", "virtio-blk-pci,drive=sample,serial=castlesample",
            "-drive", "file=$(Get-QemuPath $Scratch),if=none,id=scratch,format=qcow2,cache=unsafe",
            "-device", "virtio-blk-pci,drive=scratch,serial=castlescratch"
        )
        $Ended = Invoke-UnitVm -Disk $Base.Disk -Snapshot -Vars $Vars -WorkDir $Work -More $More -LimitMin $LimitMin
        if (-not $Script:Packed) { $Keep = Save-Console $Work }
        if (-not $Ended) { Stop-Unit "The check did not finish within $LimitMin minutes and the machine was stopped (-TimeoutMin gives it longer).$Keep" }
        if (-not $Script:Packed) {
            $Why = if ($Script:Failure) { $Script:Failure } else { "the machine ended without a report. $($Script:VmErrors)" }
            Stop-Unit "$Why.$Keep"
        }
    }
    finally {
        Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# ==============================================================================
# What was asked
# ==============================================================================

New-Item -ItemType Directory -Path $UnitDir -Force | Out-Null
# What a check that was cut short (a closed window, a power cut) left behind.
Get-ChildItem -LiteralPath $UnitDir -Directory -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match '^(run|build)-[0-9a-f]{8}$' -and $_.LastWriteTime -lt (Get-Date).AddDays(-1) } |
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue

if ($Remove) {
    if ((Test-DockerCli) -and (Test-DockerEngine)) {
        foreach ($Old in (Invoke-Docker images "castle/testunit" --format "{{.Repository}}:{{.Tag}}").Lines) {
            if ($Old -notlike "*<none>*") { Invoke-Docker rmi $Old | Out-Null }
        }
        Invoke-Docker image prune -f --filter "label=$Label" | Out-Null
        Say "  [OK] The unit's image is removed." Green
    }
    else { Say "  [i] Docker is not running, so its image (if there is one) stays." DarkGray }
    Get-ChildItem -LiteralPath $UnitDir -Filter "base-*" -File -ErrorAction SilentlyContinue | Remove-Item -Force
    Say "  [OK] The unit's VM disk is removed. Reports stay in $(Join-Path $UnitDir 'reports')." Green
    Exit 0
}

if ($Engine -eq "auto") {
    $Engine = if (Test-DockerCli) { "container" } else { "vm" }
}

if (-not $Json) {
    Write-Host ""
    Write-Host "  Castle test unit -- a throwaway, offline unit that reads files for malware" -ForegroundColor Cyan
    Write-Host "  ================================================================" -ForegroundColor DarkGray
}

if ($Build -or $Update) {
    if ($Engine -eq "container") {
        if (-not (Invoke-Calm { Initialize-DockerEngine })) { Exit 1 }
        if (-not (Build-UnitImage -Fresh:$Update)) { Stop-Unit "The unit's image could not be built." }
        Say "  [OK] Image $Tag is built." Green
    }
    else { Build-UnitBase }
    if (-not $Path -and -not $SelfTest) { Exit 0 }
    # The signatures are as fresh as they get: the check below does not fetch again.
    $Update = $false
    $NoUpdate = $true
}

if (-not $Path -and -not $SelfTest) {
    Say "  Give it a file or a folder:   .\testunit.ps1 <path> [-Engine container|vm]" White
    Say "  Or check the unit itself:     .\testunit.ps1 -SelfTest" White
    Exit 1
}

$Sample = ""
$SampleName = "self-test"
$SampleBytes = 0L
if (-not $SelfTest) {
    if (-not (Test-Path -LiteralPath $Path)) { Stop-Unit "There is nothing at $Path." }
    $Item = Get-Item -LiteralPath $Path -Force
    $Sample = $Item.FullName.TrimEnd([char]'\', [char]'/')
    $SampleName = $Item.Name
    $SampleBytes = if ($Item.PSIsContainer) {
        [long](Get-ChildItem -LiteralPath $Sample -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    }
    else { $Item.Length }
}

$What = if ($SelfTest) { "self-test (known-bad test files made inside the unit)" } else { "$Sample ({0:N1} MB)" -f ($SampleBytes / 1MB) }
Say "  Sample: $What" White
Say "  Engine: $Engine" White
# Reading goes at tens of megabytes a second; an hour is the least a check is given.
$LimitMin = if ($TimeoutMin -gt 0) { $TimeoutMin } else { 60 + [int]($SampleBytes / 1GB) * 6 }

$Total = [System.Diagnostics.Stopwatch]::StartNew()
if ($Engine -eq "container") {
    Install-UnitImage
    Invoke-ContainerUnit -Sample $Sample -SampleName $SampleName -LimitMin $LimitMin
}
else {
    Install-UnitBase
    Invoke-VmUnit -Sample $Sample -SampleName $SampleName -SampleBytes $SampleBytes -LimitMin $LimitMin
}

# -- The report -------------------------------------------------------------------
try { $Text = ConvertFrom-Packed $Script:Packed }
catch { Stop-Unit "The unit's report could not be read: $($_.Exception.Message)" }
$Result = $Text | ConvertFrom-Json

if (-not $Report) {
    $Reports = Join-Path $UnitDir "reports"
    New-Item -ItemType Directory -Path $Reports -Force | Out-Null
    $Safe = ($SampleName -replace '[^A-Za-z0-9._-]', '_')
    if ($Safe.Length -gt 60) { $Safe = $Safe.Substring(0, 60) }
    $Report = Join-Path $Reports ("{0}-{1}-{2}.json" -f [DateTime]::UtcNow.ToString("yyyyMMdd-HHmmss"), $Safe, $Engine)
}
[System.IO.File]::WriteAllText($Report, $Text, [System.Text.UTF8Encoding]::new($false))

$Code = switch ($Result.verdict) { "malware" { 3 } "suspicious" { 2 } default { 0 } }
if ($SelfTest) { $Code = if ($Result.selfTest.passed) { 0 } else { 1 } }

if ($Json) {
    [Console]::Out.WriteLine($Text)
    Exit $Code
}

Write-Host ""
Write-Host "  ================================================================" -ForegroundColor DarkGray
if ($SelfTest) {
    foreach ($Check in $Result.selfTest.checks) {
        Write-Host ("  [{0}] {1}" -f $(if ($Check.ok) { "OK" } else { "FAIL" }), $Check.name) -ForegroundColor $(if ($Check.ok) { "Green" } else { "Red" })
    }
    Write-Host ""
    if ($Result.selfTest.passed) { Write-Host "  SELF-TEST PASSED: the unit catches what it should." -ForegroundColor Green }
    else { Write-Host "  SELF-TEST FAILED: do not rely on this unit until it passes." -ForegroundColor Red }
}
else {
    switch ($Result.verdict) {
        "malware" { Write-Host "  KNOWN MALWARE FOUND. Do not open or run this." -ForegroundColor Red }
        "suspicious" { Write-Host "  SUSPICIOUS. No known malware, but signs that malware often shows." -ForegroundColor Yellow }
        default { Write-Host "  NOTHING FOUND. That is not the same as safe (see the note below)." -ForegroundColor Green }
    }
}
$Scanner = $Result.scanner
$Sig = if ($Scanner.signatures) { "ClamAV $($Scanner.clamav), signatures of $($Scanner.signaturesDate)" } else { "no ClamAV" }
Write-Host ("  {0:N0} file(s), {1:N1} MB, read in {2:N0} s ({3:N0} s in all). {4}." -f $Result.sample.files, ($Result.sample.bytes / 1MB), $Result.seconds, $Total.Elapsed.TotalSeconds, $Sig) -ForegroundColor White

if (-not $SelfTest) {
    if ($Result.detections.Count) {
        Write-Host ""
        Write-Host "  Known malware:" -ForegroundColor Red
        foreach ($D in ($Result.detections | Select-Object -First 30)) { Write-Host "    $($D.path)  ->  $($D.signature)" -ForegroundColor Red }
        if ($Result.detections.Count -gt 30) { Write-Host "    ... and $($Result.detections.Count - 30) more in the report" -ForegroundColor Red }
    }
    if ($Result.indicators.Count) {
        Write-Host ""
        Write-Host "  Signs (strongest first; 3 = strong, 1 = honest programs show it too):" -ForegroundColor Yellow
        foreach ($I in ($Result.indicators | Select-Object -First 15)) {
            Write-Host ("    [{0}] {1}: {2}" -f $I.weight, $I.path, $I.detail) -ForegroundColor $(if ($I.weight -ge 3) { "Yellow" } else { "Gray" })
        }
        if ($Result.indicators.Count -gt 15) { Write-Host "    ... and $($Result.indicators.Count - 15) more in the report" -ForegroundColor DarkGray }
    }
    foreach ($U in $Result.unpacked) {
        $Tail = if ($U.error) { " (innoextract: $($U.error))" } else { "" }
        Write-Host ("  Unpacked {0}: {1:N0} file(s) inside{2}" -f $U.path, $U.files, $Tail) -ForegroundColor Gray
    }
}
if ($Result.limits.Count) {
    Write-Host ""
    Write-Host "  Not fully checked:" -ForegroundColor Yellow
    foreach ($L in $Result.limits) { Write-Host "    $L" -ForegroundColor Yellow }
}
Write-Host ""
Write-Host "  Report: $Report" -ForegroundColor White
Write-Host "  $($Result.note)" -ForegroundColor DarkGray
Write-Host ""
Exit $Code
