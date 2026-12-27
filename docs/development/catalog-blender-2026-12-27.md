# Blender from the catalog — December 27, 2026

**Open** in Software started Void's Blender `5.0.0_2` on Wayland. In the same
guest the package's launcher entry without the override still failed as it did
[on December 25](catalog-void-apps-2026-12-25.md#why-blender-is-left-out).
This checks the [Blender item on #1815](https://github.com/crowbaros/crowbaros/issues/1815).

## Which Blender

The [recipe](../../libs/crowbar-actions/recipes/blender.toml) uses Void's
package so XBPS can check it, install its dependencies and update it with the
system. Blender's own [Linux release](https://download.blender.org/release/Blender5.3/)
was newer at 5.3.1 and came with GPU kernels for Cycles. Taking that release
would require adding `.tar.xz` support to the installer.

Void's build reported CUDA and HIP support through `_cycles.get_device_types()`,
but no OptiX or oneAPI. Its package had the CUDA and HIP kernel sources and
no compiled kernels. Neither `nvcc` nor `hipcc` was on the guest's path.
Blender's [release build](https://github.com/blender/blender/blob/v5.3.1/build_files/cmake/config/blender_release.cmake#L95-L118)
enables OptiX and builds CUDA, HIP and oneAPI kernels for
[supported graphics cards and drivers](https://docs.blender.org/manual/en/5.3/render/cycles/gpu_rendering.html).
Software explains the older version and need for extra tools before install.

## What opened

1. Super, `blender` and Enter on **Install Blender** opened its page in
   Software. **Install** asked once for `blender`. Ctrl+Alt+Enter installed
   it and left keyboard focus on **Open**.
2. In the desktop's usual environment, `gio launch /usr/share/applications/blender.desktop`
   started no window. Blender exited. Fulcrum logged “a buffer was committed
   before a configure was acknowledged”.
3. Enter on **Open** brought up Blender's Quick Setup. **Continue** and Esc
   left the default scene visible. Clicking the cube and pressing Tab put it
   in Edit Mode. The active window had app ID `blender`, with Blender's icon
   in the titlebar and dock.

![Software with Open focused and the Cycles limitation visible](assets/catalog-blender-2026-12-27/software.webp)

![Blender's cube in Edit Mode after Open in Software](assets/catalog-blender-2026-12-27/edit-mode.webp)

The launcher kept Void's `Exec=blender %f` and the session's
`XDG_CURRENT_DESKTOP=CrowbarOS:GNOME`. For this system entry alone, it set
`ORIGINAL_XDG_CURRENT_DESKTOP=CrowbarOS`. The running Blender had both
variables. [Blender reads the second one first](https://github.com/blender/blender/blob/v5.0.0/intern/ghost/intern/GHOST_SystemWayland.cc#L7652-L7669),
so it left the frame to Fulcrum. Only the launch without the override logged
the protocol error.

A background run saved the default scene as `Studio light.blend` and rendered
a 128 × 128 PNG with Cycles on the CPU. `crowbar apps start blender.desktop "Studio light.blend"`
opened that file. After quitting, Super, `blender` and Enter opened Blender
again with the file under **Recent Files**.

## What removal left

A copy of the saved scene stood in for the person's `startup.blend` in
`~/.config/blender/5.0/config`. In Software the Trash choice started unticked.
With it ticked, one yes removed the package and its launcher entry and moved
`~/.cache/blender`, including the asset library index, to the Trash.
The project, startup scene and preferences matched their checksums from
before removal. The [version folders](https://docs.blender.org/manual/en/5.0/advanced/blender_directory_layout.html)
under `~/.config/blender` stay together because they can also hold scripts,
templates and add-ons. The Command Launcher offered **Install Blender** again.

## Scope

A fresh Base build at `1448cf59a`, based on `main` at `f6c25cbc6`, ran in a
disposable x86-64 desktop guest at 1280 × 960 with software graphics. A focused
run with the desktop check's guest driver supplied keyboard and pointer input.
All 15 checks passed, including matching the recipe and six programs to the
build. Nobody signed in. The run did not cover GPU rendering, ARM64, a package
update, a launch by a thread or Blender's own release.
