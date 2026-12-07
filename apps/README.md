# Apps: the GPUI interfaces

Native Rust/GPUI interfaces built against the [design system](../DESIGN.md) and
[product brief](../PRODUCT.md). Jason Alexander designed and built the shell and
Studio Settings. Their portable source, tests, fonts, licenses,
assets, and pinned dependencies carry forward to Void.

| App | Current role |
| --- | --- |
| [shell/](shell/README.md) | Workspace bar, dock, launcher, wallpaper, and the Agent's surface; starting point for the trusted shell |
| [monitor/](monitor/README.md) | Live resource history, searchable processes with owned-process controls, and read-only service/storage status |
| [files/](files/README.md) | Default file manager: Columns, List, and Grid views, inspector preview, quick preview, Trash, and safe file operations |
| [editor/](editor/README.md) | Text, Markdown, and configuration editor |
| [viewer/](viewer/README.md) | Image and PDF viewer with zoom, image rotation, page navigation, and text search |
| [software/](software/README.md) | Browse Void repositories and review, install, update, or remove packages |
| [theme-studio/](theme-studio/README.md) | Image-derived palettes, installed themes, and multi-background bundles |
| [studio-settings/](studio-settings/README.md) | Appearance preview, Save/Undo, and restored preferences on CrowbarOS's desktop |
| [lever-settings/](lever-settings/README.md) | Harness instances, new-thread defaults, and Agent's surface drawer settings over Lever's person socket |
| [gpui-probe/](gpui-probe/README.md) | Optional GPUI rendering/input reference |

Use the [Void build/run guide](../docs/development/local-vms.md). All shipped
apps share the root Cargo workspace (`Cargo.toml` and `Cargo.lock`) and build
on one copy of GPUI, `gpui-pre` 0.3.15 with the shell's
[GPUI patches](shell/patches/README.md), which
`shell/packaging/prepare-gpui.py` makes (only `gpui-probe` stays outside the
workspace to build published crates as they are). All need Rust 1.100. The apps that
use the component library, `gpui-component` 0.12, draw its text fields with
`crowbar_ui::component_input`, so each looks as it did on 0.5.1. The RPM recipes and systemd/Hyprland startup hooks are in the
[workflow archive](../docs/archive/fedora-workflow/README.md).
Portable desktop entries and icons remain beside the source.
The shell launches desktop entries, and the launcher service starts each as
the person's account, as on any desktop
([ADR 0032](../docs/adr/0032-fulcrum-serves-the-shell-and-the-persons-apps.md)).

The [Void desktop smoke command](../lab/void/README.md#the-desktop-check)
builds Base's image with the compositor, shell, Files, Editor, Viewer, and Studio Settings, and
exercises them on a copy of it, preserving development VMs. The compositor and
the shell run as service accounts of their own, and every app as the person. The [acceptance record](../docs/development/void-desktop-smoke-2026-11-15.md)
covers launch, focus, workspaces, saved appearance, restart, and reboot.
The apps have also rendered on [Void hardware](../docs/research/compositor-nvidia-2026-11-15.md).

Base's desktop does not call the shell's and Settings' retained Hyprland or
systemd adapters, which are from before Void. The old hooks are archived and
are not installed.

[Calculator](calc/README.md) provides standard, scientific, and programmer math;
the shell launcher shares its evaluator for quick expressions.
