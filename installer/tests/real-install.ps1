<#
.SYNOPSIS
  Installs the mixer on a computer that is thrown away afterwards (a CI runner), with real tasks, and
  changes its version. What holds for every application is tested in wstack; here is what is the mixer's:
  it is off until somebody switches it on, plays again after every end, and does not stay at a version
  that is not heard.
.PARAMETER Package
  The folder that becomes the release: the program, app.ps1 and the scripts of wstack-install.
.PARAMETER Plugin
  The plug-in of the tests, built.
#>
param(
    [Parameter(Mandatory)] [string]$Package,
    [Parameter(Mandatory)] [string]$Plugin
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = 'C:\ProgramData\master-mixer'
if (Test-Path $root) { throw "$root is there already" }
$user = "$env:COMPUTERNAME\$env:USERNAME"
$work = Join-Path $env:TEMP 'master-mixer install test'
$web = Join-Path $work 'web'
$api = 'http://127.0.0.1:8500/api'
Import-Module (Join-Path $Package 'Wstack.Install.psm1') -Force
$app = Read-App $Package $root $user

function Assert([bool]$Is, [string]$What) {
    if (-not $Is) { throw "NOT TRUE: $What" }
    Write-Host "ok: $What"
}
function Wait-Until([string]$What, [scriptblock]$Is, [int]$Seconds = 60) {
    $end = (Get-Date).AddSeconds($Seconds)
    while (-not (& $Is)) {
        if ((Get-Date) -ge $end) { throw "waited in vain: $What" }
        Start-Sleep -Milliseconds 300
    }
    Write-Host "ok: $What"
}
# In a process of its own, as people and the task do it. What it says goes to the screen.
function Invoke-Script([string]$File, [string[]]$Arguments) {
    & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $File $Arguments | Out-Host
    $LASTEXITCODE
}
function Install([string]$Folder) { Invoke-Script "$Folder\install.ps1" '-User', $user }
function Get-Status { try { Invoke-RestMethod "$api/status" -TimeoutSec 3 } catch { $null } }
function Test-Plays { $s = Get-Status; $s -and $s.plays }
# What the installations said since the last time this was asked.
$script:read = 0
function Get-Said {
    $all = @(Get-Content "$root\logs\install.log")
    $new = $all | Select-Object -Skip $script:read
    $script:read = $all.Count
    $new -join "`n"
}

# What the next update finds, in place of a release on GitHub.
function Publish([string]$Folder) {
    $version = Get-BundleVersion $Folder
    $name = "master-mixer-windows-$version.zip"
    Compress-Archive (Join-Path $Folder '*') "$web\$name"
    Set-Content "$web\SHA256SUMS" "$((Get-FileHash "$web\$name").Hash.ToLower())  $name"
    $files = foreach ($file in $name, 'SHA256SUMS') { @{ name = $file; browser_download_url = "http://127.0.0.1:8099/$file" } }
    @{ tag_name = "v$version"; assets = @($files) } | ConvertTo-Json -Depth 4 | Set-Content "$web\latest.json"
}

$python = $null
try {
    New-Item -ItemType Directory -Force $work, $web, "$root\site", "$root\data" | Out-Null
    $vst = "$root\site\astack-testplug.vst3"
    Copy-Item $Plugin $vst
    Set-Content "$root\site\computer.toml" @"
port = 8500
card = { clock = { hears = 0.5 } }
[plugins]
astack-testplug = '$vst'
"@
    Set-Content "$root\site\hall.toml" @'
name = "Test"
rate = 48000
block = 256
[[strip]]
id = "voice"
name = "Voice"
kind = "input"
card = [1]
devices = [{ id = "eq", plugin = "astack-testplug", without_db = -20 }]
[[output]]
name = "Hall"
card = [1, 2]
from = "voice@after-mute"
'@
    Set-Content "$root\site\keys.json" '{"write": "a-key-that-only-this-test-has"}'
    Set-Content "$root\data\settings.json" ('{"strips":{"voice":{"trim_db":0.0,"pan":0.0,"fader_db":0.0,"muted":false,' +
        '"devices":{"eq":{"on":true,"values":{"plugin":"c3h0cOABAAAAAAAAAADQPwAAAAAAAAAAAAAAAAAA8H8="}}}}}}')
    $version = Get-BundleVersion $Package

    Write-Host '=== A new one is off'
    Assert ((Install $Package) -eq 0) 'it is installed'
    $status = Get-Status
    Assert ($status.version -eq $version -and -not $status.on -and -not $status.plays) 'it answers, and is off'
    $page = Invoke-WebRequest ($api -replace '/api$', '/') -UseBasicParsing -TimeoutSec 10
    Assert ($page.Content -match 'mm-page-\w+\.js') 'its page is in the program'
    Assert (@(Get-Ours $app 'mm-mixer.exe').Count -eq 1) 'so there is no sound and no plug-in'
    Wait-Until 'its icon is there' { @(Get-Ours $app 'master-mixer-tray.exe').Count -eq 1 }
    Assert ($app.Update.Release -eq "https://api.github.com/repos/$env:GITHUB_REPOSITORY/releases/latest") 'updates come from the releases of this repository'

    Write-Host '=== Switched on, it plays'
    Assert ((Invoke-RestMethod "$api/on" -Method Post).on) 'it is on'
    Wait-Until 'it plays' { Test-Plays }
    Assert (@(Get-Ours $app 'mm-mixer.exe').Count -ge 3) 'the sound and the plug-in have processes of their own'

    Write-Host '=== Killed, it comes back and plays'
    # The server is the first one. The others have to end with it.
    $before = @(Get-Ours $app 'mm-mixer.exe' | ForEach-Object Process | Sort-Object StartTime)
    Stop-Process -InputObject $before[0] -Force
    Wait-Until 'nothing of it stays' { @($before | Where-Object { -not $_.HasExited }).Count -eq 0 }
    Wait-Until 'its task has started it, and it plays' { Test-Plays } 100

    Write-Host '=== An update to a version that does not run'
    $broken = Join-Path $work 'package 99.0.0'
    Copy-Item $Package $broken -Recurse
    Set-Content (Join-Path $broken 'version.txt') '99.0.0'
    Copy-Item "$env:SystemRoot\System32\whoami.exe" (Join-Path $broken 'mm-mixer.exe') -Force
    Publish $broken
    $python = Start-Process python -ArgumentList '-m', 'http.server', '8099', '--bind', '127.0.0.1', '--directory', "`"$web`"" -PassThru
    Wait-Until 'the release can be fetched' {
        try { (Invoke-WebRequest 'http://127.0.0.1:8099/latest.json' -UseBasicParsing -TimeoutSec 3).StatusCode -eq 200 } catch { $false }
    }
    Get-Said | Out-Null
    $code = Invoke-Script "$root\app\$version\update.ps1" '-Root', $root, '-User', $user, '-Release', 'http://127.0.0.1:8099/latest.json', '-Now'
    Assert ($code -ne 0) 'it is refused'
    $said = Get-Said
    Assert ($said -match 'installing 99\.0\.0' -and $said -match "going back to $([regex]::Escape($version))") 'after it was tried'
    Assert ($said -notmatch 'stopping mm-mixer') 'the mixer ended by itself when it was asked'
    Assert ($said -notmatch 'stopping master-mixer-tray') 'and so did its icon'
    Assert ((Get-CurrentVersion $app) -eq $version) 'the version before is the current one'
    Wait-Until 'and it plays' { Test-Plays }
    Wait-Until 'with one icon' { @(Get-Ours $app 'master-mixer-tray.exe').Count -eq 1 }

    Write-Host '=== What is worse than before'
    # What the status says, and what is kept of it.
    $how = {
        param($Plays, $PassedBy, $Newer, $Version = '1.0.0')
        [pscustomobject]@{
            version = $Version; plays = $Plays; because = 'no card'; passed_by = @($PassedBy)
            settings = [pscustomobject]@{ newer = $Newer }
        }
    }
    $before = {
        param($Plays, $PassedBy, $Version = '1.0.0')
        @{ version = $Version; plays = $Plays; passed_by = @($PassedBy); settings = "settings.$Version.json", 'settings.json' }
    }
    $works = { param($Before, $Now) & $app.Works ([pscustomobject]@{ Before = $Before }) $Now }
    Assert (-not (& $app.Works ([pscustomobject]@{ Before = $null }) (& $how $false))) 'nothing, for the first one'
    Assert (-not (& $works (& $before $false) (& $how $false))) 'nothing, for one that was not heard'
    Assert ((& $works (& $before $true) (& $how $false)) -eq 'it played before, and now: no card') 'silence'
    Assert ((& $works (& $before $true 'b') (& $how $true 'a', 'b')) -match ' in: a$') 'a plug-in less'
    $same = [pscustomobject]@{ Before = (& $before $true 'a', 'b') }
    Assert ((& $app.Works $same (& $how $true 'b')) -match 'not played for 5 s') 'it is looked at for a while'
    $same.WellSince = (Get-Date).AddSeconds(-6)
    Assert (-not (& $app.Works $same (& $how $true 'b'))) 'nothing, when the same plug-ins are missing'
    Assert ((& $app.Works $same (& $how $true 'c')) -match ' in: c$') 'one that fails later'
    Assert ((& $app.Works $same (& $how $true 'b')) -match 'not played for 5 s') 'and the time begins anew'

    $new = { param($Newer, $Version = '2.0.0') & $how $false -Newer $Newer -Version $Version }
    $why = 'settings.1.0.0.json: why'
    Assert ((& $works (& $before $false) (& $new $why)) -eq "it cannot use the last settings: $why") 'older settings, also when it is off'
    Assert ((& $works (& $before $false) (& $new "settings.9.0.0.json: why; $why")) -match 'the last settings') 'also behind others'
    Assert ((& $works (& $before $false) (& $new 'settings.json: why')) -match 'the last settings') 'older ones than the import'
    Assert (-not (& $works (& $before $false) (& $new 'settings.9.0.0.json: why'))) 'nothing, when the one before did not have them either'
    Assert (-not (& $works (& $before $false -Version '11.0.0') (& $new 'settings.11.0.0.json: why'))) 'nothing, for an older version'

    Write-Host '=== A version that plays without a plug-in'
    Rename-Item $vst 'gone.vst3'
    Assert ((Install $Package) -ne 0) 'it does not count as installed'
    Assert ((Get-Said) -match 'not heard any more are in: voice') 'and the log says why'
    Assert (Test-Plays) 'but the rest is heard all the same'
    Rename-Item "$root\site\gone.vst3" 'astack-testplug.vst3'
    Wait-Until 'the plug-in is heard by itself when it is there again' { $s = Get-Status; $s -and $s.plays -and -not $s.passed_by } 120

    Write-Host '=== Switched off, it stays so'
    Assert (-not (Invoke-RestMethod "$api/off" -Method Post).on) 'it is off'
    Assert (@(Get-Ours $app 'mm-mixer.exe').Count -eq 1) 'the sound and the plug-in have ended'
    Assert ((Install $Package) -eq 0) 'it is installed again'
    $status = Get-Status
    Assert (-not $status.on -and -not $status.plays) 'and is off'
    Write-Host '=== All is well'
} catch {
    Get-ScheduledTask -TaskPath '\master-mixer\' -ErrorAction SilentlyContinue | Get-ScheduledTaskInfo |
        Format-Table TaskName, LastRunTime, LastTaskResult | Out-Host
    foreach ($log in Get-ChildItem (Join-Path $root 'logs') -ErrorAction SilentlyContinue) {
        Write-Host "--- $($log.Name)"
        Get-Content $log.FullName -Tail 60 | Out-Host
    }
    throw
} finally {
    if ($python) { Stop-Process -Id $python.Id -Force }
}
