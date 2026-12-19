# Apps: the GPUI interfaces

Native Rust/GPUI interfaces built against the [design system](../DESIGN.md),
[product brief](../PRODUCT.md), and [craft guide](../docs/design-craft.md). Jason Alexander designed and built the shell and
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
| [transfer/](transfer/README.md) | Send files, folders and text to nearby LocalSend devices, review incoming transfers and manage trusted devices |
| [studio-settings/](studio-settings/README.md) | Appearance preview, Save/Undo, and restored preferences on CrowbarOS's desktop |
| [lever-settings/](lever-settings/README.md) | Harness instances, new-thread defaults, and Agent's surface drawer settings over Lever's person socket |

Use the [Void build/run guide](../docs/development/local-vms.md). All shipped
apps share the root Cargo workspace (`Cargo.toml` and `Cargo.lock`) and build
on one copy of GPUI, `gpui-pre` 0.3.15 with our
[GPUI patches](../third_party/gpui/patches/README.md), which
`third_party/gpui/packaging/prepare-gpui.py` makes. All need Rust 1.100. The apps that
use the component library, `gpui-component` 0.12, draw its text fields with
`crowbar_ui::component_input`, so each looks as it did on 0.5.1. The RPM recipes and systemd/Hyprland startup hooks are in the
[workflow archive](../docs/archive/fedora-workflow/README.md).
Portable desktop entries and icons remain beside the source.
The shell launches desktop entries, and the launcher service starts each as
the person's account, as on any desktop.

The [Void desktop smoke command](../lab/void/README.md#the-desktop-check)
builds Base's image with the compositor, shell, Files, Editor, Viewer, and Studio Settings, and
exercises them on a copy of it, preserving development VMs. The compositor and
the shell run as service accounts of their own, and every app as the person. The [acceptance record](../docs/development/void-desktop-smoke-2026-11-15.md)
covers launch, focus, workspaces, saved appearance, restart, and reboot.
The apps have also rendered on [Void hardware](../docs/research/compositor-nvidia-2026-11-15.md).

The shell has no Hyprland or systemd path: it runs under Fulcrum alone, and
starts apps and reaches the person's files through the launcher service
alone. A shell started without Base's launcher service starts no app and
keeps nothing the person changes.
The hooks from before Void are archived and are not installed.

[Calculator](calc/README.md) provides standard, scientific, and programmer math;
the shell launcher shares its evaluator for quick expressions.
