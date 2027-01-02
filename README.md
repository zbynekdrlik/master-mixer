# master-mixer

Our own mixer for the sound of the hall, in place of Ableton Live.

What it is and why: [docs/design.md](docs/design.md). How its parts belong together: `crates/mm-mixer/src/lib.rs`.

## Installed on Windows

A release is a zip with the program and the scripts of [`wstack-install`](https://github.com/zbynekdrlik/wstack). Before the first installation there has to be in `C:\ProgramData\master-mixer`:

- `site\computer.toml`, what is so on this computer:

  ```toml
  port = 8500
  card = { asio = "the name of its driver" }
  [plugins]
  "a name in the set-up file" = 'C:\where\it\is.vst3'
  ```

- `site\hall.toml`, the set-up file: which strips there are, what they hear and where they go;
- `data\settings.json`, the settings: `mm-import` takes them out of a copy of the set. The mixer never writes it: each version writes a file of its own beside it (`settings.0.3.2.json`) and begins with the newest of them all that it can use, so one that is put back finds something;
- `site\keys.json`, who is let in: `{"write": "…", "read": "…"}`.

It runs as the desktop's user, as plug-ins have windows, so it is silent after a restart until that user is logged on: Windows has to do that by itself (`AutoAdminLogon`).

Then `install.ps1` in the unpacked zip, as administrator. It looks for a newer release at night and goes back to the version before when the new one does not answer, or is not heard where the one before was.

**A new one is switched off**, as another program plays in the hall until then. On the computer itself, or from elsewhere with the key that may write (`Authorization: Bearer …`):

```powershell
Invoke-RestMethod http://127.0.0.1:8500/api/on -Method Post      # it opens the card and plays
Invoke-RestMethod http://127.0.0.1:8500/api/off -Method Post     # answered when the card is free again
Invoke-RestMethod http://127.0.0.1:8500/api/status               # version, on, plays and why not, the strips whose plug-ins are not heard, the plug-ins whose window did not give its settings, why what was set last is not on the disk, which settings it began with, how often the sound crashed, and how many blocks were late
```

It stays on or off over every end and every update.

An import into a mixer that is installed already has to be the newest file, and the mixer must not write meanwhile:

```powershell
Disable-ScheduledTask -TaskPath '\master-mixer\' -TaskName server      # it starts the mixer every minute
Invoke-RestMethod http://127.0.0.1:8500/api/stop -Method Post
while (Get-Process mm-mixer -ErrorAction SilentlyContinue) { Start-Sleep -Milliseconds 200 }
$to = 'C:\ProgramData\master-mixer\data\settings.json'
Copy-Item settings.json $to
(Get-Item $to).LastWriteTime = Get-Date
Enable-ScheduledTask -TaskPath '\master-mixer\' -TaskName server | Start-ScheduledTask
(Invoke-RestMethod http://127.0.0.1:8500/api/status).settings      # as soon as it answers; file: settings.json, written: just now, in UTC
```

Beside it lies `mm-hand.exe`, a surface for the command line. It finds the port and the key of the
mixer on the same computer by itself:

```powershell
cd C:\ProgramData\master-mixer\app\0.3.2
.\mm-hand.exe show                                # how each strip stands
.\mm-hand.exe set pa mute=true                    # one value: fader=-6, trim=2, pan=0.1, device=gate on=false
.\mm-hand.exe record --seconds 60 --into D:\here hand1@in pa@after-fader     # a WAV for each place
```

A recording is the sound as the mixer has it, in 32 bit, also where a mute shuts the way out. It
fails when a sample is missing, also because the sound crashed and began anew; what is there by then
is called `.wav.part`.

The same callers open the window of a plug-in, to show and work it elsewhere, and close it:
`POST /api/window/open` and `/api/window/close` with `{"strip": "…", "device": "…"}` as JSON. Opening
answers with `{"handle": …, "process": …}`, the window and the process that it belongs to. One
window is open at a time: opening another one closes it, whatever strip that is of. Who shows one
sends the same to `/api/window/keep` every few seconds, because 10 seconds after the last word it is
closed. The answer is that of opening, or 410 when it is not open any more.

What somebody turned in a window is in the mixer's settings once the window is closed, whoever
closed it, and also when the mixer is switched off or ended while it is open. It is loaded with them
from then on. A crash of the plug-ins while it is open loses it. `unasked` in the status has the
plug-ins that did not say how they are set. When the mixer was ended, only its log has them.

A strip with `player = true` in the set-up file is one that a surface plays into, at the rate of the
set-up file and with two channels (`play` of `wstack-mixer`).
