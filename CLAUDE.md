# master-mixer

Our own mixer for the sound of the hall in Spišská. It takes the place of the master Ableton Live at the front of house (`win-ableton-foh` in the fleet), as smixer took the place of the Ableton that mixed the stream (owner, 1.1.2027, zbynekdrlik/airuleset#1652). Until the change-over the master Ableton stays as it is, and fohmixer drives it. Assignment and state: #1.

## Nothing is written a second time

The owner's rule: what two projects need is kept in one place. Before a part is written here, look where it is:

- What is done to the sound (equaliser, dynamics, loudness, panning, delay): zbynekdrlik/astack.
- The page, its look, faders, login, HTTPS, listening, tray: zbynekdrlik/wstack.
- Dante: zbynekdrlik/dstack inside a program, zbynekdrlik/dasio as the sound card of the computer.
- The engine, the host for plug-ins, the recorder and the comparison of two mixes: zbynekdrlik/smixer (`sx-engine`, `sx-host`, `sx-dante`, `sx-probe`). A copy of them here is wrong: they are shared, and where they have to live for that is the first decision of the project (#1).

A part that is missing there is asked for there by a ticket; a part written here that another project needs moves there, and the copy here is deleted.

## What the owner decided (1.1.2027, #1)

- **The bought plug-ins stay.** No step away from one that is in the set (Pro-Q 4, true:level) without the owner's explicit approval for that very plug-in, on Windows or on Linux. Don't propose our own equaliser in its place.
- The first phase runs on `win-ableton-foh` in the master Ableton's place, through the Yamaha card. A Linux computer comes later, then with `dstack`'s low-delay profile as in iemmixer, not `dlink`.
- What the set can do and is not in use today is used at events: it is postponed with a ticket, never dropped.
- Ableton is the way back for one or two events, then it is no longer used.

The design: `docs/design.md`.

## Where the current state is described

- What the master Ableton does, how it is driven, its lock: zbynekdrlik/fohmixer (`CLAUDE.md` and the rules it names), zbynekdrlik/dcontroller (the lock "Master Ableton", names, bookings, the plan of events).
- What this computer does badly to sound: zbynekdrlik/dasio, `.claude/rules/`.
- The filter on the preacher's microphone: zbynekdrlik/dfb.
- How such a change-over went: zbynekdrlik/smixer, tickets 1, 9 and 48, and zbynekdrlik/fohmixer, ticket 314.

Public repository: no names of tracks or people from the set, no addresses, no `.als` files or plug-in settings.

Ask the linked projects with `peer_send`; `peers` lists them with the topic of each link. Messages to the owner in Slovak; code, commits and docs in English.
