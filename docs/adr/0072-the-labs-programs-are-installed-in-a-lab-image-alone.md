# The lab's programs are installed in a lab image alone

**Status:** accepted on December 8, 2026, by Jim Martin.

The [vision](../VISION.md) says what a person gets at install, and ends that list with "Nothing else is installed". Two programs that only the lab's checks run were in every image all the same:

- **`crowbar-probe`**, Fulcrum's test client. The compositor's own tests drive Fulcrum through it, and the lab's compositor check and desktop scenarios run it inside the guest. Base installed it at `/usr/local/bin/crowbar-probe` in a person's image too.
- **The tree driver**, which stands in for Lever's connection so the lab's compositor check can ask Fulcrum for a window's tree. It was a subcommand of the shipped `crowbar-lever`, and opened a listening socket when asked.

Nothing in the desktop runs either.

## The decision

- **A program only the lab runs is installed only in an image built with the lab account**, as the stub model and the lab's packages already are. Base still builds each one in every build, so the cached build and the lab's `--no-build` runs do not depend on which image was made last.
- **`crowbar-probe` is a lab program.** A person's image has none.
- **The tree driver is a program of its own, `crowbar-tree-driver`, and a lab program.** `crowbar-lever` has no `tree-driver` subcommand.
- **Base's list of lab programs is the one place that says which these are**, and its tests hold both halves: a person's image is not given them, a lab image is.

## Considered Options

- **Leave them in every image.** Rejected: a person's machine carried a Wayland test client and a way to make Lever's binary listen on a socket, for no use the person or the Agent has.
- **Copy them into the guest when a check runs.** Rejected: every lab check already builds its image with the lab account, and that image is where the lab's other inputs go.

## Consequences

- A hardware run on a person's own image no longer finds `crowbar-probe` there. The hardware-run guide copies the build's probe to the machine first.
- A dated record that ran `crowbar-lever tree-driver` describes an image that is no longer built.
- A new lab-only program is added to Base's list of lab programs, and is in no person's image from the start.
