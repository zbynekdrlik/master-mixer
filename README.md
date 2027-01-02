# master-mixer

Our own mixer for the sound of the hall, in place of Ableton Live.

What it is and why: [docs/design.md](docs/design.md). How its parts belong together: `crates/mm-mixer/src/lib.rs`.

## Installed on Windows

A release is a zip with the program and the scripts of [`wstack-install`](https://github.com/zbynekdrlik/wstack). Before the first installation there has to be in `C:\ProgramData\master-mixer`:

- `site\computer.toml`, what is so on this computer:

  ```toml
  port = 8500
  # Its `Description` below HKLM\SOFTWARE\ASIO, which may be another word than the key there.
  card = { asio = "the name of its driver" }
  [plugins]
  "a name in the set-up file" = 'C:\where\it\is.vst3'
  ```

- `site\hall.toml`, the set-up file: which strips there are, what they hear and where they go;
- `data\settings.json`, the settings: `mm-import` takes them out of a copy of the set. The mixer never writes it: each version writes a file of its own beside it (`settings.0.3.2.json`) and begins with the newest of them all that it can use, so one that is put back finds something;
- `site\keys.json`, who is let in: `{"write": "…", "read": "…"}`;
- `site\machine.json`, what the computer is called in the rig: `{"name": "…", "addresses": ["…"]}`. The hall is heard without it too.

It runs as the desktop's user, as plug-ins have windows, so it is silent after a restart until that user is logged on: Windows has to do that by itself (`AutoAdminLogon`).

Then `install.ps1` in the unpacked zip, as administrator. It looks for a newer release at night and goes back to the version before when the new one does not answer, or is not heard where the one before was.

**A new one is switched off**, as another program plays in the hall until then. On the computer itself, or from elsewhere with the key that may write (`Authorization: Bearer …`):

```powershell
Invoke-RestMethod http://127.0.0.1:8500/api/on -Method Post      # it opens the card and plays
Invoke-RestMethod http://127.0.0.1:8500/api/off -Method Post     # answered when the card is free again
Invoke-RestMethod http://127.0.0.1:8500/api/status               # version, on, plays and why not, the strips whose plug-ins are not heard, the plug-ins whose window did not give its settings, why what was set last is not on the disk, which settings it began with, how often the sound crashed, which of their own settings plug-ins did not take, how many blocks were late, and how long the longest took
```

It stays on or off over every end and every update.

`/api/status` also has what dcontroller reads of every program in the rig, by its [contract](https://github.com/zbynekdrlik/dcontroller/blob/main/docs/rig-service-contract.md): `health`, `problems` in the words of the page, `state` and `machine`. It is `bad` when it is on and not heard. It cannot be switched from there.

`http://<the computer>:8500/` is a page for people that says the same in words: whether it plays, what
is not as it should be and what that means for the hall, and the version. It takes no command, so it
needs no key; strips and their values are at the surfaces. Beside the clock of the computer itself is
an icon in the colour of the state: green plays, yellow plays and something is not as it should be, red
is on and not heard, or off and still has the card, or does not answer; grey is off. It opens the page,
and switches the mixer on and off. Hiding it does not end the mixer, and it is there again with
the next logon.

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
cd C:\ProgramData\master-mixer\app\0.3.7
.\mm-hand.exe show                                # how each strip stands
.\mm-hand.exe set pa mute=true                    # one value: fader=-6, trim=2, pan=0.1, device=gate on=false
.\mm-hand.exe set hand1 device=comp value=threshold_db to=-20    # of a device of ours; show has their names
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

What somebody turned in a window is in the mixer's settings five seconds later at most, and once the
window is closed, whoever closed it, and also when the mixer is switched off or ended while it is
open. It is loaded with them from then on. While the plug-in has a dialog open, as to choose a file,
it does not say how it is set, and is asked again. `unasked` in the status has the plug-ins that did
not say it in the end. When the mixer was ended, only its log has them.

A plug-in whose device is off in the mixer is passed by, and works on. Where it has a setting with
which it need not, the set-up file names that with `switch = "…"`, by its title: 1 is on and 0 is off.
`mute = "…"` is the setting that is 1 while the strip is muted, for a plug-in that has to know: the
mute is behind the devices. These two are the mixer's: what somebody turns on them in the window
holds only until the next switch or mute, or until the plug-ins are loaded again. While a plug-in of
the same chain has a dialog open, they arrive when it is closed. `unset` in the status has what a
plug-in did not take, mostly as it has no setting with that title.

Where a set-up file gets a `switch`, the set has to be taken over anew: the import takes from that
setting whether the device is on, and before it took that from Live's own switch of the device, which
may be on while the plug-in rests.

dfb is a part of the mixer, as a device of a strip in the set-up file:

```toml
{ id = "dfb", own = "dfb", key = "pa@after-fader", without_db = -12, processors = [8, 9] }
```

`key` is what the loudspeakers play, and `without_db` how loud the strip is while dfb is not heard,
because it does not keep up or broke down. `processors` are those that its thread may have, best one
physical core that nothing else has; without them it runs on any. The hall's own network is
`site\voice.dfnn`. Another one that is put there is taken while the mixer plays; what is none is
told in the status (`unused_network`), and dfb goes on with what it has.

`mm-import` does not read dfb's settings out of a set, so it wants a set-up file in which dfb is a
plug-in.

The programs are for processors with AVX2 (Intel since 2013, AMD since 2015). On an older one they
end at once without a word.

A strip with `player = true` in the set-up file is one that a surface plays into, at the rate of the
set-up file and with two channels (`play` of `wstack-mixer`).

## Built

`cargo build` makes a mixer whose page is not there. For that it has to be built first, with
[Trunk](https://trunkrs.dev): `trunk build --release` in `crates/mm-page`. The page's tests are in
`e2e/`: `npm ci && npx playwright test`, after `cargo build -p mm-mixer --bins`.
