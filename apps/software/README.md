# Packages

Packages (`crowbaros-software`, application ID `com.crowbaros.Software`)
opens the installed Void package inventory. It reads the local XBPS database
as the person's account, including when the machine is offline. The window
follows the saved CrowbarOS theme.

Choose **Manual** to see packages explicitly installed or **Dependencies** to
see packages installed automatically. Type a name, version, or description
to filter the current list. **Refresh** rereads the database. If XBPS fails,
the window shows its error and offers **Retry**. Ctrl+L focuses the filter,
Tab moves between controls, and Ctrl+Q closes the window.

The inventory combines `xbps-query -l` and `xbps-query -m`. Unconfigured,
half-removed, and unknown package states are shown in the list. Repository
search and package transactions are tracked in [#365](https://github.com/crowbaros/crowbaros/issues/365).

## Build and run on Void

From this directory with Base's GPUI build dependencies installed:

```sh
python3 ../shell/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --locked
target/release/crowbaros-software --version
target/release/crowbaros-software
```

Run the last command in the person's Wayland session. Base installs the binary
and desktop entry. The Packages scenario in the graphical guest checks the
displayed inventory loads and captures the Installed view in Dark and Light.
