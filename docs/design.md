# The first version of master-mixer

Draft of 1 January 2027, waiting for the owner's word. No code is written before it. Assignment, findings and the answers of the linked projects: ticket 1.

## 1. What it is

A program in the place of the master Ableton Live at the front of house: it takes the microphones, the band's mix, the computer graphics and the outside console, mixes them, and sends the sound to the loudspeakers and to everybody who takes it today. fohmixer stays the surface; nobody works at the mixer itself.

Measure of success: the hall sounds as before, the microphones are not later than today, and no fault of one program makes the hall silent.

## 2. What stays and what goes

Counted from the set, the connections and 14 service days of fohmixer's log (8.11. to 31.12.2026).

| Stays | Why |
|---|---|
| four hand-held microphones: trim, dfb, equaliser, gate, compressor, fader | dfb is wanted on all four (fohmixer's ticket 372) |
| computer graphics, band, outside console | the hall's sources |
| the sum with its fader, the room's equaliser with its choice of place, loudspeakers, subwoofer | in use in every service |
| the ceiling's feed with its compressors and limiter, taken before the sum's fader | in use; also feeds the wall's songs |
| direct outputs of microphones and computer graphics, the sync feed | smixer, the presenter's computer, the intercom, the in-ear mixer take them |
| the review player, the pilot tone, listening, REC VOICE, loudness | fohmixer and dasio need them |

| Goes | Why |
|---|---|
| nine backing tracks | switched off in the set |
| the second computer-graphics way | last moved in the middle of November |
| reverb of the third microphone | muted |
| interpreters' feed, ears' feed, two stereo ways to stream and ears, solo outputs | no receiver now, and none in any saved scene |
| second device chains of the microphones, nine MIDI assignments | switched off; no controller left |

What goes is not built. It can come later by a ticket.

## 3. Where it runs

**Proposed: a Linux computer of its own, as iemmixer's.** The owner decides (asked on 1.1.2027).

| | Own Linux computer | The hall's Windows computer |
|---|---|---|
| Delay to the rack without dfb | 1.0 to 1.33 ms, as iemmixer today | 3.6 ms, as today |
| With dfb | about 4 ms, calculated | about 4.9 ms, as today |
| Processors | its own | none free beside two Lives |
| One computer fails | Ableton on the other one is the spare | the hall and the band are silent together |
| Pro-Q 4 | no | possible |
| Cost | one computer, stronger than iemmixer's four cores | none |

The type of computer is proposed after dfb has measured four microphones at once.

## 4. Two processes

```
Dante  ->  [ desk-io: the Dante device, the emergency sum ]  ->  Dante
                     |  blocks over shared memory  ^
                     v                             |
           [ engine: graph, equalisers, dynamics, dfb ]  <->  [ server: protocol, log, page ]
```

- **desk-io** is small and changes rarely. It owns the Dante device, hands each block to the engine and waits for the answer until a deadline, never on a lock.
- **The emergency sum** is computed in every block, so the change to it is a short fade between two ready signals. It has the last levels and mutes, the fixed part of the equalisers, and a lower level for each microphone that had dfb: without the filter the same gain could howl.
- **The engine** does all the rest. A new version starts beside the old one and takes over at a block's edge.
- **The server** speaks the protocol with fohmixer and writes every move with who made it.

The owner's rule for Dante (1.11.2026) is that each application carries its device in its own process. This is one application of two processes and a departure from the letter of that rule; it is named here so that the owner decides it.

| What fails | What the hall hears |
|---|---|
| the engine crashes or is exchanged | a short fade to the emergency sum and back; microphones, band and graphics go on |
| the server or the network to the tablet | nothing; the levels stay |
| desk-io | silence of 2 to 2.3 s with our own receivers by dstack's code, about 8 s when a receiver's first try is missed; bought receivers not measured |
| the whole computer | silence until dcontroller's scene moves the receivers to Ableton's card; the gap is not measured |

## 5. Which part comes from where

| Part | From | State |
|---|---|---|
| graph: inputs, buses, outputs at a named place, "each as early as it can" | astack, new crate; smixer is its second user | new |
| equaliser: 13 bands, steep cuts, high cut, dynamic bands | astack-eq | to be extended |
| gate, compressor, limiter | astack-dynamics, measured against Live's | there |
| multiband and glue compressor (ceiling only) | astack-dynamics | new |
| loudness, pan, delay, ramps | astack | there |
| dfb | dfb as a library at a fixed version | dfb moves the parts around `dfb-core` into a crate |
| Dante device | dstack, its low-latency profile | there |
| shared memory between two processes | dasio's crate `shm` | there for Windows; for Linux to be added, and where it lives to be agreed |
| isolated processors, real-time kernel, read-only system, watch over a stalled engine | iemmixer's provisioning | there; to be shared, not copied |
| protocol between a surface and a mixer | wstack, new crate; agreed with fohmixer on ticket 1 | new |
| listening, login, HTTPS, look, state | wstack | there |
| recorder and comparison of two mixes | smixer (`sx-record`) | there |
| names, connections, lock, scenes | dcontroller | there |
| **written here** | desk-io, the emergency sum, the set-up file, the server's glue, the page with state and version | new |

`sx-host` is not used: a plug-in's chain adds four blocks. Nothing of Live is imitated.

## 6. Delay

Each path is as short as it can be and nobody waits for the slowest. Block size 16, 32 or 64 samples at 96 kHz, chosen by measuring the change between the two processes. dfb works in steps of 128 samples in threads of its own and costs 2.67 ms in such blocks. A guard in CI and on the computer fails when a path grows, as in iemmixer.

## 7. The trial and the way back

1. **On recordings.** The same recorded inputs through both mixers, compared in numbers per output.
2. **Along, unheard.** The computer receives the same inputs and the old mixer's outputs during whole services; nobody subscribes to it. The day before, dcontroller reads whether the senders have flows free.
3. **In the empty hall,** under dcontroller's lock: a scene moves the receivers there and back, and the gap is measured. Engine, desk-io and computer are stopped on purpose.
4. **A service,** with Ableton running beside it as the spare. The way back is one scene.
5. **The end of the spare** is the owner's decision, after several services.

How the spare keeps the present levels (fohmixer writing each move to both) is to be agreed with fohmixer before step 4.

## 8. What is not known yet

- The load of four dfb at once (dfb measures it).
- The change between two processes in time at 16, 32 and 64 samples.
- How soon the rack and the in-ear mixer ask again after a break, and whether they hold 0.25 ms from this computer as they do from iemmixer's.
- The gap when a scene moves the receivers.
- Whether our equaliser equals Pro-Q 4's dynamic bands closely enough; the comparison on recordings tells.

## 9. Rejected

- One program with smixer, or a copy of its engine: ticket 1, the decision of 1.1.2027.
- Plug-ins in processes of their own on the way to the loudspeakers: 5.3 ms at 128 samples.
- A second computer that takes over by itself: a receiver follows a device's name and address, so it has to be subscribed anew.
- Imitating Live for fohmixer: smixer did and is removing it.
