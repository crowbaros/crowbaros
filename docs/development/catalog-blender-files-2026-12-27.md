# Opening a Blender project — December 27, 2026

Enter on `Studio light.blend` in Files opened the saved scene in Blender.
The drawer's file link request opened it too. Both use the default app for
the file, a path the [catalog launch check](catalog-blender-2026-12-27.md)
did not exercise.

## What failed

Software installed Void's `blender-5.0.0_2`. Blender saved the default
scene in a background run. Both GIO and `xdg-mime` named `blender.desktop`
as the default for `application/x-blender`. The entry said `Exec=blender %f`.

With `PATH=/usr/bin:/bin` for one `gio open` call, the entry ran Void's
program directly. No window appeared. Fulcrum logged “a buffer was committed
before a configure was acknowledged”.

## What opened

The desktop's usual path put `/usr/local/bin` before `/usr/bin`.
[Base's Blender command](../../base/desktop/blender-wrapper) ran
`/usr/bin/blender` with `ORIGINAL_XDG_CURRENT_DESKTOP=CrowbarOS`.
Blender kept `XDG_CURRENT_DESKTOP=CrowbarOS:GNOME` and left the frame
to Fulcrum. Only the call that bypassed the wrapper logged the error.

1. Enter on **Open** in Software brought up Quick Setup. **Continue**
   and Esc left the cube in view.
2. The shell's `open_file` request with `show_in_files` selected the project
   in Files. Enter opened it through `xdg-open`. Blender took focus with
   the file name in the bar and the scene in the viewport.
3. After quitting Blender, the same request without **Show in Files**
   opened the scene through `gio open`. The driver sent the drawer's request
   to the launcher directly. No conversation was needed.
4. `crowbar apps start blender.desktop "Studio light.blend"` and a desktop
   action in a test entry each opened the scene. In all four file launches
   Blender received the whole path as one argument. Starting Blender from
   the Command Launcher showed the project under **Recent Files**.

![Files with Studio light.blend selected](assets/catalog-blender-files-2026-12-27/files.webp)

![Blender with the project name in the bar and its scene in view](assets/catalog-blender-files-2026-12-27/project.webp)

Software, Files and Editor kept the usual desktop names without Blender's
override. A text file opened in Editor both before and after Blender's removal.
The driver timed out waiting for the first `xdg-open` call to return while
Editor had focus. It ran the second in the background.

Leaving the Trash choice unticked kept Blender's cache. The project's checksum
stayed the same. Before installation and after removal, the Command Launcher
offered **Install Blender**. The Base command remained on the path, pointed
to Software and exited with status 127.

## Scope

All 33 checks passed in a disposable x86-64 guest with software graphics at
1280 × 960. The [desktop check](../../lab/void/README.md#the-desktop-check)
driver built Base at `472e76454`, based on `main` at `f6c25cbc6`, and
matched seven programs, the recipe and both wrappers to the build.
Nobody signed in. This run did not cover a live thread, a package update,
ARM64 or hardware graphics.
