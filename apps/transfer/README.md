# Transfer

Transfer (`crowbaros-transfer`) sends files, folders, text and links to nearby
devices running LocalSend or CrowbarOS. The [transfer service](../../base/README.md#nearby-transfers)
owns discovery, connections and storage. You can close the app while a
transfer runs.

## Find a device and send

Turn on discovery in Transfer or in the shell's Quick Settings. Both show
the same setting, which starts off. Open LocalSend or Transfer on the other
device and put it on the same network. Choose it by name, model and
certificate fingerprint. Refresh reads the current list from the service.
A device that leaves the list also loses its selection.

Choose files or folders in the desktop picker. You can also select items in
[Files](../files/README.md) and choose **Send to device…**. This opens a new
window with those paths ready for review. Remove any unwanted items before
you send. A message sent with files travels as `message.txt`. A message
sent alone appears as text or a web link.

The progress bar and **Cancel** follow each active transfer. Check
**Recent** for completed, cancelled or failed sends. Turning off discovery
cancels active LocalSend transfers.

## Review a request

An unfamiliar sender brings Transfer to the front. Check the device and
what it wants to send. Compare the certificate fingerprint before choosing
**Trust this device**. The switch only takes effect when you accept. It is
available to a sender that proves it holds the certificate's private key.
You can accept other transfers once or decline them. An unanswered offer
expires after two minutes.

**Recent** lists received items with the sender and time, in the person's
[12-hour or 24-hour format](../../DESIGN.md#times). **Open in Files**
shows the folder containing the first received file. **Copy** puts received
text on the clipboard, and **Open** launches the browser for an HTTP or
HTTPS link. **Ask Agent** opens a quote with the received paths or text for
review. Receiving an item leaves the clipboard alone.

In **Settings**, save the device display name and an absolute download
folder. They start as the hostname and `~/Downloads`. Revoke a trusted
device to require review again. The app uses the same
[`crowbar-actions` calls](../../libs/crowbar-actions/README.md#nearby-transfers)
as the command for settings and sends.

## Browser Drop

Use **Browser Drop** on a trusted network to share with someone who has
only a browser. Choose a network address, then **Start sharing**.
Transfer lists private addresses first and keeps your selection when
you refresh if the address is still connected. Scan the QR code or use
**Copy link** on a device connected to that network.
The connection uses plain HTTP. Anyone with the link can upload files and
text and download the items you share. Keep the link private.

- In the browser, choose or drop files, or send a text message. Uploads go
  to the folder selected when sharing started. Files have a 4 GiB limit
  each, and text has a 32 KiB limit. Watch progress in Transfer and find
  completed items in **Recent**.
- In Transfer, drag files onto **Shared downloads** or choose **Add files…**
  to share them. Refresh the download list in the browser after a change.
  **Remove** stops sharing that file, including downloads in progress.
- Choose **Stop sharing** or close the window that started the session to
  revoke the link. Five idle minutes also end the session. The next
  session starts with a new link and an empty download list.

LocalSend discovery can stay off while Browser Drop is running. Changing
the discovery switch leaves an active browser session running.
[`crowbar transfer status`](../../libs/crowbar-actions/README.md#nearby-transfers)
reports whether Browser Drop is active and how many files are shared.
Only the owning window receives the link.

## Keyboard

| Keys | Action |
| --- | --- |
| Tab, Shift+Tab | Move to the next or previous control |
| Enter, Space | Activate the focused control |
| Ctrl+1, Ctrl+2, Ctrl+3, Ctrl+4 | Show Send, Recent, Settings or Browser Drop |
| Ctrl+R | Refresh nearby devices and transfer status |
| Ctrl+O, Ctrl+Shift+O | Choose files or folders |
| Ctrl+Enter | Send from the Send page |
| Shift+Page Up, Shift+Page Down | Scroll the page |
| Ctrl+Q | Close the window |

## Build and test

Run these commands from the repository root.

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
cargo build --locked -p crowbaros-transfer
cargo test --locked -p crowbaros-transfer
```
