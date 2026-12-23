# Installs Kalam like a customer, uses it, breaks it, removes it. Run on a throw-away Windows only.
param([Parameter(Mandatory)][string]$Setup, [string]$Shots = "smoke")
$ErrorActionPreference = "Stop"
$exe = "$env:LOCALAPPDATA\Programs\Kalam\Kalam.exe"
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$task = "Kalam keep-alive"
New-Item -ItemType Directory -Force $Shots | Out-Null
$script:failed = @()

function Check([string]$what, [scriptblock]$test, [int]$seconds = 15) {
    $until = (Get-Date).AddSeconds($seconds)
    do {
        $ok = try { & $test } catch { $false }
        if ($ok) { Write-Host "ok    $what"; return }
        Start-Sleep -Milliseconds 250
    } while ((Get-Date) -lt $until)
    Write-Host "FAIL  $what"
    $script:failed += $what
}
# Kalam itself, not the short-lived check of the keep-alive task.
function Kalam {
    Get-CimInstance Win32_Process -Filter "Name = 'Kalam.exe'" |
        Where-Object { $_.ExecutablePath -eq $exe -and $_.CommandLine -notmatch "--(keep-alive|quit)" } |
        ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }
}
# Into a file and into the log, so that it can be looked at without downloading anything.
function Shot([string]$name) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $area = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $picture = New-Object System.Drawing.Bitmap $area.Width, $area.Height
    [System.Drawing.Graphics]::FromImage($picture).CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $file = Join-Path (Resolve-Path $Shots) "$name.jpg"
    $picture.Save($file, [System.Drawing.Imaging.ImageFormat]::Jpeg)
    $text = [Convert]::ToBase64String([IO.File]::ReadAllBytes($file))
    $parts = [Math]::Ceiling($text.Length / 8000)
    for ($i = 0; $i -lt $parts; $i++) {
        Write-Host "@@IMG $name.jpg $i $parts $($text.Substring($i * 8000, [Math]::Min(8000, $text.Length - $i * 8000)))"
    }
}

Start-Process $Setup "/S" -Wait
Check "installed" { Test-Path $exe }
Check "shortcut in the Start menu" { Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Kalam.lnk" }
Check "listed under installed apps" { (Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Kalam").DisplayName -eq "Kalam" }

Start-Process $exe
Check "runs" { @(Kalam).Count -eq 1 }
Start-Sleep 8
Shot "1-first-start"
Check "starts with Windows" { (Get-ItemProperty $run).Kalam -like "*Kalam.exe*--hidden*" }
Check "keep-alive task is there" { (Get-ScheduledTask -TaskName $task).State -ne "Disabled" }
Check "survives battery and long runs" {
    $s = (Get-ScheduledTask -TaskName $task).Settings
    -not $s.StopIfGoingOnBatteries -and -not $s.DisallowStartIfOnBatteries
}

Start-Process $exe
Start-Sleep 2
Check "a second start does not open a second Kalam" { @(Kalam).Count -eq 1 }

$first = (Kalam).Id
Stop-Process -Id $first -Force
Check "gone after being killed" { @(Kalam).Count -eq 0 }
Start-ScheduledTask -TaskName $task
Check "comes back by itself" { @(Kalam).Count -eq 1 -and (Kalam).Id -ne $first } 30

Start-Sleep 5
$memory = Kalam
$memory.Refresh()
"{0,-6}memory: {1:N1} MB private, {2:N1} MB working set, {3} threads, {4} handles" -f "", ($memory.PrivateMemorySize64 / 1MB), ($memory.WorkingSet64 / 1MB), $memory.Threads.Count, $memory.HandleCount | Write-Host
$before = $memory.TotalProcessorTime
Start-Sleep 10
$memory.Refresh()
$used = ($memory.TotalProcessorTime - $before).TotalMilliseconds
Write-Host ("      processor while idle: {0:N0} ms in 10 s" -f $used)
Check "costs nothing while idle" { -not $memory.HasExited -and $used -lt 200 } 0
Check "stays small" { $memory.PrivateMemorySize64 -gt 1MB -and $memory.PrivateMemorySize64 -lt 30MB } 0

Start-Process $exe "--quit" -Wait
Check "quits when told to" { @(Kalam).Count -eq 0 }
Start-ScheduledTask -TaskName $task
Start-Sleep 5
Check "stays closed after Quit" { @(Kalam).Count -eq 0 } 0

Start-Process $exe "--hidden"
Check "runs again" { @(Kalam).Count -eq 1 }
Start-Process $Setup "/S" -Wait
Check "an update replaces a running Kalam" { Test-Path $exe }
Start-Process $exe "--hidden"
Check "runs after the update" { @(Kalam).Count -eq 1 }
Start-Sleep 2

Get-ChildItem "$env:APPDATA\Kalam", "$env:LOCALAPPDATA\Kalam" -Recurse -Filter kalam.log -ErrorAction SilentlyContinue |
    ForEach-Object { Write-Host "--- $($_.FullName)"; Get-Content $_.FullName -Tail 60; Write-Host "---" }

# _?= keeps the uninstaller in place, so that -Wait really waits.
Start-Process "$env:LOCALAPPDATA\Programs\Kalam\Uninstall.exe" "/S _?=$env:LOCALAPPDATA\Programs\Kalam" -Wait
Check "removed" { -not (Test-Path $exe) -and @(Kalam).Count -eq 0 }
Check "no longer starts with Windows" { -not (Get-ItemProperty $run).Kalam }
Check "no task left" { -not (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) }
Check "history is kept" { Test-Path "$env:APPDATA\Kalam\*" }

if ($failed.Count) { throw "failed: $($failed -join '; ')" }
