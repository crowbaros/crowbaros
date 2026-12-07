# Lever Settings opens beside the Agent's drawer, and the drawer makes way when it does not fit

**Status:** accepted on December 7, 2026, by Jim Martin. It follows from [ADR 0062](0062-the-person-sets-up-their-harnesses-in-lever-settings-and-may-have-several-of-one.md), under which Fulcrum opens Lever Settings centred, and from [ADR 0035](0035-fulcrum-draws-every-ask-and-holds-what-the-agent-may-take.md), under which the shell holds the Agent's surface and shows it or puts it away.

The Agent's surface offers to open Lever Settings, for one when no harness is ready. The surface is then up, most often as the drawer. Lever Settings opened centred on the display, and the drawer covered part of it.

These are the facts as read on `main` on December 7, 2026:

- **The drawer is an overlay that reserves no room.** It is above every window, and windows are placed as if it were not there.
- **Fulcrum centres Lever Settings in the display's usable area** when it maps, by its app ID, and only an app's window with that ID ([ADR 0062](0062-the-person-sets-up-their-harnesses-in-lever-settings-and-may-have-several-of-one.md)).
- **The shell puts the drawer away by destroying its layer surface**, and only the shell does. Fulcrum tells the shell of the summon gesture and leaves to it what the gesture does.
- **The shell does not know a window's size** before it maps. Fulcrum does.

## The decision

- **Lever Settings opens centred in the room the drawer leaves beside it** on its display, the wider side where there are two, when it fits there with its frame. The drawer stays up.
- **Where it does not fit, it opens centred on the display, and the drawer makes way.** Fulcrum sends the shell a `put_agent_away` event on its control channel, and the shell puts the drawer away as it does for the summon gesture. Lever Settings is never left under the drawer.
- **The Agent's surface popped out into a window stays.** A window covers nothing the person cannot move, and the shell leaves it up.
- **Only Lever Settings opens this way.** Other windows place as before, and the drawer stays over them.
- **Fulcrum asks, and the shell decides.** The event is a request about the shell's own surface, as the summon gesture is.

## Considered Options

- **Shrink Lever Settings to fit beside the drawer.** The drawer would always stay. Rejected: Lever Settings has a least size, and on a small display the room beside a wide drawer is less than that.
- **The shell puts the drawer away before it opens Lever Settings.** No new event. Rejected: the shell does not know how wide the window will be, so it would put the drawer away where Lever Settings fits beside it.
- **The drawer reserves its room while it is up.** Every window would keep clear of it. Rejected: every window would move each time the person summons the Agent, and the drawer is meant to come and go over the work.
- **Fulcrum destroys the drawer itself.** Rejected: the drawer's state is the shell's, and the shell would learn of it only afterwards.
