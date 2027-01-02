# master-mixer: the design

Approved by the owner on 1 January 2027 with changes, which are worked in here (ticket 1, the last ROZHODNUTÉ). Findings and the answers of the linked projects are on ticket 1 too.

## 1. What it is

A program in the place of the master Ableton Live at the front of house. fohmixer stays the surface.

| | First phase | Later |
|---|---|---|
| Computer | the hall's Windows computer; the master Ableton is switched off | a Linux computer of its own |
| Sound in and out | the Yamaha card through ASIO, as Ableton today | Dante inside the program with `dstack`'s low-delay profile, as iemmixer; not `dlink`, which is slower |
| Bought plug-ins | the same as today | the same, under Wine, as smixer has proved |

**The owner's conditions**

1. No step away from a bought plug-in that is in the set without the owner's explicit approval, in any phase.
2. What the set can do and is not in use today is postponed, never dropped: it is used at events, the nearest in a few months.
3. A short silence when the mixer fails is acceptable.
4. Ableton is the way back for one or two events at most. Once the mixer is confirmed, the master Ableton is no longer used.

From 2 and 4 follows: everything postponed is in master-mixer before the first event that needs it, as there is no Ableton to fall back on then.

## 2. What the first phase has, and what comes after it

| At the change-over | Why |
|---|---|
| four hand-held microphones: trim, dfb, Pro-Q 4, gate, compressor, fader | every service |
| computer graphics, band, outside console | the hall's sources |
| the sum, the room's Pro-Q 4 with its choice of place, loudspeakers, subwoofer with its Pro-Q 4 | every service |
| the ceiling's feed with its compressors and limiter, taken before the sum's fader | every service; the wall's songs take it too |
| direct outputs of microphones and computer graphics, the sync feed | smixer, the presenter's computer, the intercom, the in-ear mixer take them |
| review player, pilot tone, listening, REC VOICE, loudness | fohmixer and dasio need them |

| Postponed, before the event that needs it | |
|---|---|
| backing tracks | played from the mixer |
| second computer-graphics way | |
| reverb on a microphone | Live's own device today, so it needs a replacement; which one is the owner's choice |
| interpreters' feed, ears' feed with its Pro-Q 4 | |
| stereo ways to stream and ears, solo outputs | |

## 3. Programs of the first phase

```
Yamaha card -> [ mixer: card, graph, dynamics ] -> Yamaha card
                    |  the same block  ^
                    v                  |
      [ a process for each chain of plug-ins: Pro-Q 4 ]

      [ server: protocol with fohmixer, log, page, plug-in windows, starts the others ]
```

- **The mixer** opens the card with `dstack-asio` and does nothing else but the sound. It starts no process, as a driver may take that badly; the server does.
- **The server owns the settings,** the plug-ins' states among them, and gives them to the mixer when it starts it and whenever one changes, over the pipes of the child. Both are one file. When the server ends, the mixer ends with it: the plug-ins are the server's, and nobody could turn anything.
- **A chain of plug-ins** lives in a process of its own and gets its sound and gives it back **within the same block**. smixer's host adds four blocks today, but the library under it, as smixer changed it, can already wait for a quantum without adding any (`latency` 0 and `patience`, `vendor/README.md` there). Measured on the hall's computer with Ableton closed (1.1.2027, ticket 2): four chains with dfb and Pro-Q 4 at once are there and back within 1005 µs of a block's 1333, today's one dfb within 524, and of 15000 blocks none was missed. Each chain needs two processors of its own for that.
- **A chain that is late or has crashed** is passed by, at a lower level for a microphone: without dfb and the equaliser the same gain could howl. It is started again beside the sound. The same holds for one that cannot be loaded at the start; the sound waits at most 20 s for it, so that no microphone is heard without its filter only because that is still on its way.
- **dfb is a part of the mixer and no plug-in** (owner, 2.1.2027, #18): `mm-dfb` gives each microphone a thread of its own beside the sound (`astack-beside`), all with the weights of one network, and the loudspeakers' feed as the second input. Its state goes to the surfaces with the strip. One that broke down or hangs is replaced while the sound goes on, and one that does not keep up is told as a chain is that does not. It is our own; the bought plug-ins stay hosted.
- **The mixer itself crashes:** silence until it runs again; the server starts it at once with the last settings. The plug-ins go on meanwhile, so they are not loaded again. How long that is, and whether the card's driver opens again at once, is measured in the empty hall.

Left out on purpose: a second engine and an emergency sum. The owner accepts a short silence, so they would be parts nobody asked for.

## 4. Delay

As today: 128 samples at 96 kHz, 3.33 ms in and out by the driver's figure, one step of 1.33 ms more with dfb. Every path is as short as it can be and nobody waits for the slowest. A path that grows fails a check, as in iemmixer.

## 5. Processors

With the master Ableton switched off its processors 8 to 15 are free, and the mixer takes them. The band's Ableton, dasio and the network keep theirs. Before any change of processors on that computer its history is read.

## 6. Which part comes from where

| Part | From | State |
|---|---|---|
| ASIO host for the card | `dstack-asio` | there |
| hosting of plug-ins, each chain in a process, and their windows on a page | astack; today `sx-host` and `sx-window` in smixer | to be moved there; new: within the block, a second input |
| graph: inputs, buses, outputs at a named place, "each as early as it can" | astack; smixer is its second user | new |
| gate, compressor, limiter | `astack-dynamics`, measured against Live's | there |
| glue and multiband compressor (ceiling) | `astack-dynamics`, measured against Live's | new: they are Live's own and cannot leave it |
| loudness, pan, ramps, meters | astack | there |
| protocol between a surface and a mixer | wstack; agreed with fohmixer on ticket 1 | new |
| listening, login, HTTPS, look, state, tray | wstack | there |
| recorder and comparison of two mixes | `sx-record` in smixer | there |
| names, connections, lock, plan of events | dcontroller | there; nothing of it changes, as the card stays |
| **at home** | the mixer as a program, the server, the set-up file, the import of today's settings from the set | new |

Nothing of Live is imitated.

## 7. Settings

The set-up file says what there is (strips, outputs, chains), never how it is set. Settings are saved as they change, survive a crash, and begin once with an import from the set: levels, the plug-ins' own states, the dynamics. Both files are site data and stay outside this repository. Every move is logged with who made it.

## 8. The change-over

1. **On recordings.** The same recorded inputs through Ableton and through the mixer, every output compared in numbers.
2. **In the empty hall,** under dcontroller's lock `master-live`: Ableton is closed, the mixer opens the card. All ways are checked, a plug-in and the mixer are crashed on purpose, fohmixer drives it, and Ableton is brought back once to know how long that takes.
3. **One or two events** with Ableton closed but ready.
4. **Confirmed by the owner:** the master Ableton is no longer used.

Running along unheard during a service, as smixer did, is left out: whether two programs can hold the card at once is not known, and its driver is fragile at opening (dasio on ticket 1).

## 9. What is not known yet

- Whether Pro-Q 4's licence holds for the account the mixer runs under.
- How long the silence is after a crash, and whether the driver opens again.

## 10. Rejected

- An equaliser of ours in place of Pro-Q 4: refused by the owner, 1.1.2027.
- A Linux computer of its own at once: refused by the owner for the first phase, 1.1.2027.
- Plug-ins inside the mixer's process: one crash would silence the hall, and the host in use cannot do it.
- One program with smixer, or a copy of its engine: ticket 1, the first ROZHODNUTÉ.
- Imitating Live for fohmixer: smixer did and is removing it.
