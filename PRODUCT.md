# CrowbarOS

<!-- impeccable:product-schema 1 -->

## Platform

Native Linux desktop, Rust/GPUI on Wayland. The current Impeccable platform enum
does not represent Linux; this is neither a web app nor an iOS/Android app.

## Users and purpose

CrowbarOS is a small operating system on Void Linux with an agent built into
it. A person installs it and gets a bare desktop: our own compositor, a shell,
a handful of default apps, and the Agent, a partner at their side that they
reach from anywhere with one gesture. The Agent works through the harnesses the
person already has, and acts as the person through the same actions they use.
The first users are curious, technically inclined people, one person per
machine. The [vision](docs/VISION.md) is the plan of record.

The interfaces CrowbarOS owns are the shell with its bar, dock, launcher and
the Agent's drawer, the default apps, and the surfaces Fulcrum draws itself,
such as the ask card. Studio Settings was the first native surface built with
the design system, and is the reference for its components.

## Stack and operating context

A Void Linux Base with runit, Rust for owned code, Wayland and portals, GPUI for
the shell and the apps, and our own compositor, Fulcrum, built with Smithay as
its reference.

The GPUI apps run on [Base](base/README.md), with
separate compositor, shell, and app users.
The desktop check boots a copy of Base's image and preserves development VMs;
the [Void guide](docs/development/local-vms.md) describes them.
Hardware graphics evidence and broader device qualification are recorded separately.

## Brand commitments

Preserve the approved CrowbarOS identity, Nullkeel palette, Rookslash crow,
Manrope interface typography, IBM Plex Mono for technical text, and the existing
Studio Settings visual studies. The brand kit owns those decisions. Do not
reopen the identity for an implementation slice.

## Capabilities and constraints

Built: the shell, the Agent's drawer, Studio Settings, Theme Studio, Lever
Settings, Software, Editor, Files, Monitor, Viewer, Calculator and Transfer.
Accessibility and physical-device coverage remain separate acceptance work. A
neutral Studio interface is not display calibration.

Constraints from the vision that every interface must meet:

- **Asks cannot be themed, rebound, or imitated.** Fulcrum draws the ask card
  itself and chooses a system palette for each ask from the desktop tone,
  keeping it until the question ends. No app or window may draw anything that
  passes for it.
- **The design system's components are the parts every surface is made
  from**, so every surface follows the theme and stays accessible.
- **An ask is answered with the confirm gesture.** Voice never counts as
  confirmation.
- **An ask shows the exact content in fixed words.** People stop reading asks when
  there are too many, so each one must be short, specific, and rare.

The ask card is designed, in [DESIGN.md](DESIGN.md#trusted-surfaces).

## Evidence on hand

- `docs/VISION.md`, `docs/architecture.md`, `GLOSSARY.md`: product decisions,
  how CrowbarOS is built, and terms.
- `docs/branding/crowbaros-brand-kit/`: approved assets and tokens.
- `apps/`: the implemented native surfaces.
- `docs/development/`: lab workflow and validation records.

## Product principles

- Make settings discoverable with familiar controls and clear scope.
- Preview safely, save deliberately, and preserve user choices.
- Keep native interfaces unprivileged and system integration separate.
- Report tested behavior and remaining gaps accurately.
- Let the person see what will happen before it happens, and undo it after.
- Never let an app's surface pass for the system's.
