# The person's notification service

`crowbar-notify` owns `org.freedesktop.Notifications` on the person's session
bus and passes each notification to the shell, which draws it.
It is part of Base.

The bus starts it, as the person and in the apps' environment, the first
time an app asks for the name
([`../desktop/org.freedesktop.Notifications.service`](../desktop/org.freedesktop.Notifications.service)).
It then stays.

## What it offers apps

- `Notify` returns an ID, and takes `replaces_id` for an ID it gave.
  Only the app that sent a card with buttons can replace it. A replacement
  from any other app shows as a new card. The service remembers the senders of
  the last 64 such cards, and replaces no card as old as one it has forgotten.
- `CloseNotification` asks the shell to take the card down. A close for a
  card the service passed on and has not heard go always reaches the shell,
  once. Any other close may go 4 at once and then one a second, for all apps
  together. An app's closes are then bounded by the notifications the flood
  bounds let it send.
- `Notify`'s actions become buttons, two at most, each with a label of up to
  24 characters. The `default` action, a click on the card itself, is not
  offered. A press sends `ActionInvoked` with the action's key, and then
  `NotificationClosed`.
- `GetCapabilities` says `body`, and nothing more: no markup, no links and no
  icons. It leaves out `actions`, so a browser does not add its own buttons to
  every site's notification.
- `GetServerInformation` says `CrowbarOS`, `CrowbarOS`, its version, and
  spec version `1.2`.
- `NotificationClosed` tells the app why a card went: its time ran out (1),
  the person clicked it (2), the app closed it (3), or anything else (4),
  such as being dropped. It sends it 50 ms after the card went, so an app
  told at once that its notification was not drawn hears it after `Notify`
  answered.

## What it does to what an app sends

- **Plain text.** Every tag goes; a link keeps its words and loses where it
  points; `&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, `&nbsp;`, and numbered
  entities are read. Then control characters and the marks that reorder or
  hide text are removed. The summary is one line; the body keeps line breaks.
- **Bounds.** At most 64 characters of the app's name, 160 of the summary,
  and 1024 of the body. What is cut ends in an ellipsis.
- **Time.** A card stays 8 s, a low-urgency one 5 s. An app may ask for 1 to
  30 s; asking for -1 or 0 gets the default. A critical card stays until the
  person clicks it.
- **Floods.** One app's name may send 5 at once and then one a second; all
  apps together may send 20 at once and then four a second. What is over is
  never drawn: a new notification is closed at once, and an update to one
  already shown leaves its card as it was. The log says so at most once
  every 5 s.

## How it reaches the shell

It connects to `/run/crowbar-notify/socket` (`CROWBAR_NOTIFY_SOCKET` for
another), which only the person's account and the shell's may reach. Each end
states version 1, then it sends a frame of JSON for each notification, and
the shell answers when a button is pressed and when a card goes away
([`crowbar-protocol`](../../libs/crowbar-protocol/src/notifications.rs)). At most 16
wait to be written. While the shell is not there, it tries again from 200 ms
up to every 5 s, and what apps send meanwhile is dropped: there is no
history. When the shell goes, every card it had is closed as anything else
(4), so an app can send it again.

## Test

```sh
cd base/notify
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```
