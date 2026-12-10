# YOLO mode grants passwordless sudo, for a time or until turned off

**Status:** accepted on December 9, 2026, by Jim Martin. It amends [ADR 0054](0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md): YOLO mode now also lifts `sudo`'s password and the root helper's password off the desktop, it is turned on for a chosen time, a rule on disk, not Fulcrum's memory, records it, and its switch moves from the Agent's surface header to the bar.

Under ADR 0054, YOLO mode lets every act through the root helper pass with no ask, but nothing else. Plain `sudo` still takes the person's password, and so does the root helper for a caller at a text console or over SSH. An agent that reaches the machine over SSH, or any harness that runs `sudo`, stops at a password prompt no one is there to answer, even with YOLO mode on. YOLO mode also lives only in Fulcrum's memory, so a crash, an update of Fulcrum, or a reboot ends it, and work left running unattended loses it.

## The decision

### What YOLO mode opens

- **While YOLO mode is on, `sudo` takes no password.** Any program running as the person, on the desktop, at a console, or over SSH, may run `sudo` with no password.
- **While YOLO mode is on, the root helper takes no password either.** A caller off the desktop, whose act would otherwise take the person's password, has its act carried out with no password.
- Everything else YOLO mode opens is as ADR 0054 says: no ask for an act as root, and captures, the clipboard, and window use with no share, with the same outlines, mark, and lock rule.

### Where the switch lives

- **YOLO mode's switch is a shield in the bar, just left of the clock,** muted while YOLO mode is off and amber while it is on. It is the machine's state, so it sits with the machine's state, and it is there whether or not the Agent's surface is open. The Agent's surface has no YOLO switch or strip.
- **Pressing the shield while YOLO mode is off opens a menu of the four durations under it.** Picking one raises Fulcrum's ask. Pressing it while YOLO mode is on turns it off.
- **Fulcrum raises YOLO mode's ask after a real press on any of the shell's own surfaces,** the bar and its menu among them, where ADR 0054 asked for a press on the Agent's surface. The press is good for one ask, and the yes still comes only from the person's hand at the ask. A share and a thread's root allowance still need a press on the Agent's surface.
- **The amber shield is YOLO mode's state in the bar,** with its one-click off, so the bar shows no other YOLO sign. Over a fullscreen window, where the bar is hidden, the amber YOLO state beside the mark stays, with its one-click off.

### How long it lasts

- **The person picks how long when they turn it on: 15 minutes, 1 hour, 1 day, or until they turn it off.** The switch offers the four, and Fulcrum's ask states the one chosen. Only a yes turns it on, as before, so nothing over SSH or from a thread can switch it on.
- **A timed YOLO mode ends at its deadline, or at the next boot, whichever comes first.** It goes on through a restart of Fulcrum, Lever, or the shell, and through a lock.
- **YOLO mode until turned off goes on through every restart, a reboot included,** and comes back on in full after a boot with no ask.
- Turning it off is one click and needs no yes, as before. To change how long, the person turns it off and on again.

### Where it is recorded

- **A sudoers rule is YOLO mode's record.** While YOLO mode is on, `/etc/sudoers.d/90-crowbaros-yolo`, owned by root and mode `0440`, gives the person `NOPASSWD: ALL`. A timed rule carries sudo's own `NOTAFTER` deadline, so `sudo` stops taking it at the deadline even if nothing removes it.
- **The root helper keeps the record.** It writes the rule when YOLO mode goes on, checks it with `visudo` before it takes effect, removes it when YOLO mode goes off or its deadline passes, and is the only program that writes it.
- **Fulcrum follows the record.** The root helper holds a connection open to Fulcrum's root-only ask socket. When it connects, it tells Fulcrum what the record says, and Fulcrum holds YOLO mode on or off to match. When the person turns YOLO mode on or off, or a timed one reaches its deadline, Fulcrum tells the root helper, which changes the record and tells Fulcrum what it now says. Fulcrum shows what the record says, even when the root helper could not record the person's word.
- **YOLO mode turned on while the root helper is away is held in Fulcrum's memory alone,** as ADR 0054 had it. When the root helper connects, Fulcrum has it record that YOLO mode instead of taking the root helper's word that it is off.
- **A boot removes a timed rule** before any service starts. A rule until turned off stays.

### What stays from ADR 0054

- Base ships no `NOPASSWD` rule. The only one is the rule the root helper writes while YOLO mode is on.
- A thread's root allowance is unchanged: it opens no `sudo` and ends with a restart.

## Considered Options

- **YOLO mode lets the root helper take callers off the desktop with no password, and opens no `sudo`.** Rejected: an agent or script that runs `sudo` over SSH, as most do, would still stop at a password.
- **A switch for passwordless `sudo` of its own, apart from YOLO mode.** Rejected: two machine-wide switches that each open root would show two states and two ways to leave the machine open. One switch says it all.
- **YOLO mode stays in Fulcrum's memory alone, and only the `sudo` rule outlasts a restart.** Rejected: after a reboot `sudo` would take no password while Fulcrum showed YOLO mode off, and the person would not see the machine was open.
- **A timed YOLO mode ends with a restart of Fulcrum.** Rejected: an update of Fulcrum or a crash would end, without the person's word, what they turned on for a time they chose.
- **Keep the switch in the Agent's surface header.** Rejected: a switch for the whole machine sat inside the Agent's surface, out of sight whenever the surface was closed.
- **Durations of any number of minutes.** Rejected: the four cover what a person picks, and a menu of four is one click.

## Consequences

- **Base** gains the record: the root helper writes and removes `/etc/sudoers.d/90-crowbaros-yolo`, ends a timed one at its deadline, and keeps a connection open to Fulcrum's ask socket. A core service removes a timed rule at boot. The person's off-desktop act through the root helper takes no password while YOLO mode is on.
- **Fulcrum** takes the record from the root helper on its ask socket, sends the person's on and off to it, ends a timed YOLO mode at its deadline, and its ask for YOLO mode states how long. The `root` event to the shell carries the deadline.
- **The shell's** YOLO switch moves to the bar as a shield with a menu of the four durations, and the Agent's surface loses its YOLO switch and strip.
- **A system snapshot taken while YOLO mode is on until turned off holds the rule,** so restoring it turns YOLO mode back on. Fulcrum shows it on as soon as the root helper connects.
- **Anyone or anything running as the person while YOLO mode is on has full root,** over SSH too. That is what the person turns on, and the ask says so.
