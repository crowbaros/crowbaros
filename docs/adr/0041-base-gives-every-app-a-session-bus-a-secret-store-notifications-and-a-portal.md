# Base gives every app a session bus, a secret store, notifications, and a portal

**Status:** accepted on November 29, 2026, by Jim Martin. Proposed on November 29 by Jim Martin.

Apps written for a Linux desktop expect four services that CrowbarOS does not have: a session bus, a store for secrets, a way to show a notification, and a portal that tells them how the desktop looks and opens a file picker for them. CrowbarOS's own apps do without. An app from xbps or from a vendor ([ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md)) does not, and it fails quietly.

These are the facts as seen on November 29, 2026, on Base built from `main` at `b1bd4a74`, in the graphical guest, with an Electron desktop app:

- **Base runs the system bus and no session bus.** Each start of the app logged 15 to 18 errors about the bus.
- **The app could keep no secret.** Electron reported that encryption was not available. The app told the person nothing.
- **Notifications were not supported.** A notification program from Void exited at once, because Fulcrum refuses layer shell to apps.
- **The app drew light on a dark desktop.** With `xdg-desktop-portal`, its GTK backend, and the colour scheme set by hand, it drew dark and logged no bus error.
- **File pickers worked without a portal**, as the app's own GTK chooser. Under the portal the picker came from the portal and was not attached to the app's window, because Fulcrum does not offer `xdg-foreign`.
- **A session bus with `gnome-keyring`, unlocked, gave the app working encryption.** The app asked for that store by name. Left to itself, Electron picks a store that keeps secrets as plain text on a desktop it does not know.
- **The unlock helper already holds what a keyring needs.** It is a root service, and the lock screen sends it the person's password.

## The decision

- **The launcher service starts one session bus for the person**, at the standard place in their runtime directory, and gives its address to every app it starts. A login at a console or over SSH finds the same bus there.
- **The secret store is `gnome-keyring`, with `libsecret`.** The unlock helper unlocks it with the password the person types at the lock screen, so the person meets no second prompt.
- **The shell draws notifications**, in the [design system](../../DESIGN.md). A small service that runs as the person owns the notification name on the session bus and passes each one to the shell. How notifications look, where they sit, and whether they are kept are settled in that work.
- **Base carries `xdg-desktop-portal`.** Its GTK backend opens file pickers. A small backend of ours reports CrowbarOS's appearance, so an app follows a dark or light desktop. Fulcrum offers `xdg-foreign`, so a picker attaches to the window that asked for it.
- **These serve every app**, whether it came from xbps or from a vendor.
- **They are done when what failed above passes** on Base in the graphical guest, in a new dated record, and Base's boot check covers each service.

## Considered Options

- **A secret store of our own**, speaking the same protocol. No GNOME library in Base. Rejected: it is much more to build, and a store of secrets is costly to get wrong.
- **KeePassXC as the secret store.** Void carries it. Rejected: it is an app the person must open and unlock, with a password of its own.
- **Fulcrum draws notifications**, as it draws asks. Rejected: the compositor draws the asks, and an app's message must never be taken for one.
- **A notification program from Void, granted layer shell by name.** Nothing to build in the shell. Rejected: it gives an app the shell's place on screen, and a notification is part of the shell's face.
- **A portal backend of our own for everything, with Files as the picker.** Nothing from GTK. Not yet: it is more to build before any app gains, and Files can take the GTK picker's place later.
- **The session bus as a runit service of its own.** Rejected: the launcher service already builds the apps' environment, and one more service is one more to order and check.

## Consequences

- Base grows. GNOME's keyring, the portal, its GTK backend, and what they need enter an image the vision says is kept small.
- The person's password reaches one more program, the keyring, through the unlock helper.
- Any program running as the person can read the secrets in an unlocked keyring, as it can already read each harness's stored sign-ins.
- Whether locking the desktop locks the keyring, and what happens to the keyring when the person changes their password, are settled in that work.
- The notification service runs as the person and the shell runs as its own account. How a notification crosses between them is settled in that work.
- Fulcrum offers apps one more protocol.
- An app that asks the portal how the desktop looks now gets CrowbarOS's answer, and one that does not ask still draws as it likes.
