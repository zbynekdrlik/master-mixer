# What wstack-install installs of the mixer. Plain ASCII, as Windows PowerShell 5.1 reads it.
#   app\<version>  the program, which only administrators may change
#   site           this computer (computer.toml), the set-up file (hall.toml) and the keys (keys.json),
#                  and if there is one, what the computer is called in the rig (machine.json)
#   data           the settings, and whether the mixer is switched on
#   logs           what the program says, and the installation
# A new one is switched off: it is installed beside the program that plays in the hall until then.
@{
    Name = 'master-mixer'
    Programs = @(
        # The sound and the plug-ins are further processes of it, and end with it. It closes the
        # outputs, releases the card and writes the settings before it ends.
        @{
            Task = 'server'; Exe = 'mm-mixer.exe'; Listens = 'LocalSubnet'; GraceS = 15
            Arguments = '--root "{root}"'
        }
        @{
            Task = 'tray'; Exe = 'master-mixer-tray.exe'; Always = $false; End = '--end'
            Arguments = '--root "{root}"'
        }
    )
    Port = @{ File = 'site\computer.toml'; Key = 'port'; Default = 8500 }
    Folders = @{ 'site' = 'User'; 'data' = 'User'; 'logs' = 'User' }
    Prepare = {
        param($App)
        # Also settings that another version has written or put aside, on the way back.
        foreach ($name in 'site\computer.toml', 'site\hall.toml', 'site\keys.json', 'data\settings*') {
            $file = Join-Path $App.Root $name
            if (-not (Test-Path $file)) { throw "there is no $file" }
        }
    }
    # A version that is not heard where the one before was does not work, nor one without plug-ins that
    # were heard. One that was not heard before either, because it is off or has no card, is no worse.
    # One that cannot use the last settings is, also when it is off: the hall would sound as it did before.
    BeforeStop = {
        param($App)
        # It says how it was until now.
        $status = Invoke-RestMethod (Get-Address $App '/api/stop') -Method Post -TimeoutSec 10
        # 0.3.0 does not say with which settings it began, as it knows only one file.
        $began = $status.PSObject.Properties['settings']
        @{
            version = $status.version; plays = [bool]$status.plays; passed_by = @($status.passed_by)
            # The last settings are in one of these: what it has written itself, or what it began with.
            settings = "settings.$($status.version).json", $(if ($began) { $began.Value.file } else { 'settings.json' })
        }
    }
    Works = {
        param($App, $Status)
        if (-not $App.Before) { return }
        # Who goes back to an older one has to expect that.
        $newer = "$($Status.settings.newer)"
        if ([version]$Status.version -gt [version]$App.Before.version -and
            @($App.Before.settings | Where-Object { $newer.Contains("${_}: ") })) {
            return "it cannot use the last settings: $newer"
        }
        if (-not $App.Before.plays) { return }
        $past = @($Status.passed_by | Where-Object { $_ -notin $App.Before.passed_by })
        $worse = if (-not $Status.plays) { "it played before, and now: $($Status.because)" }
        elseif ($past) { "the plug-ins that are not heard any more are in: $($past -join ', ')" }
        # A plug-in may fail at the first sound, and the status says that up to half a second later.
        if ($worse -or -not $App.PSObject.Properties['WellSince']) {
            $App | Add-Member WellSince (Get-Date) -Force
        }
        if ($worse) { return $worse }
        if ((Get-Date) -lt $App.WellSince.AddSeconds(5)) { 'it has not played for 5 s yet' }
    }
    # The plug-ins get 20 s. A card that does not open is tried again after 2, 10, 30 and 60 s, and a
    # new version must not be blamed for a driver that was not ready yet.
    WaitS = 150
    Update = @{
        Release = 'https://api.github.com/repos/zbynekdrlik/master-mixer/releases/latest'
        File = 'master-mixer-windows-{version}.zip'
        Hours = 3, 5
    }
}
