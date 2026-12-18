# Transfer

Transfer (`crowbaros-transfer`) is CrowbarOS's native LocalSend v2 client. It
shows incoming reviews, nearby devices, active progress, recent receipts and
the service settings in one small GPUI window.

Incoming transfers show the sender alias, device details, certificate
fingerprint and payload before acceptance. **Trust this device** is enabled
only for a verified peer. Trusted peers can be revoked from Settings.

The Send page accepts files and folders from the desktop picker, paths passed
by Files with `%F`, and a text or HTTP(S) URL snippet. Device discovery and
progress refresh while the window is open through the transfer event stream.

Received files offer **Open in Files** and **Ask Agent**. Received text offers
explicit **Copy**, URL **Open**, and **Ask Agent** actions. Arrival never
changes the clipboard by itself.

Transfer settings are saved through `crowbar-actions` and are shared with the
`crowbar-transfer` service and Shell Quick Settings.

## Build and test

From the repository root, prepare the patched GPUI source and run:

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
cargo build -p crowbaros-transfer
cargo test -p crowbaros-transfer
```
