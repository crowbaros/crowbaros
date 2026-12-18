# Browser Drop

A person starts Browser Drop in Transfer and shares its QR code or link
with someone on the same network. The link grants permission to send
files and text and to download the files the person shares. HTTP is
unencrypted. Use a trusted network and keep the full URL out of logs,
status reports and saved settings.

## Session ownership

Pass the selected interface address to
`BrowserDropConfig::new(ip, destination)`. The listener binds only
that address, on an ephemeral port.

Start a [`BrowserDropServer`] with the config and [`BrowserDropCallbacks`].
Give `url()` only to the owner of the local connection. Each start generates
a new 256-bit token. Keep the server with that connection and drop it
on disconnect. Calling `stop()` or dropping the server closes the
listener, forgets the staged files, interrupts connected guests and
joins the workers.

The session expires after five idle minutes by default, configurable
up to 30 minutes. Opening the page, refreshing its list, sharing or
removing a file and transferring data count as activity. Opening a TCP
connection or requesting an unknown link does not. The page does no
background polling. The server handles up to eight concurrent transfers
and 256 staged files. Both limits can be lowered. Request headers have
a 16 KiB limit and a ten-second deadline. When all workers are busy, the
listener gives the next request up to 250 ms to present the link and
returns 503 for a valid link or 404 for an unknown one. Socket reads
and writes during transfers time out after 20 seconds of inactivity.

## Transfers

Only the local owner can call `stage_file(path)` and `unstage_file(id)`.
Staging opens a regular file without following symbolic links. Each
download reads the opened file independently, up to the size recorded
at staging. Replacing the path cannot redirect a download. Edits to the
same open file may be visible. Removing an ID interrupts open downloads
of that file and prevents new ones.

Each accepted upload has a random ID. Progress starts at zero and uses
that ID through completion or failure. File bodies stream through
[`crate::SafeWriter`], with a default limit of 4 GiB per file.
Completion supplies the published path, including any suffix needed to
avoid overwriting an existing file. For text, completion carries the
UTF-8 string directly, up to 32 KiB. No text file is created. Callbacks
run on the request workers and may run concurrently. Forward events to
the service promptly and stop the server from the owning thread.

## Browser requests

The browser loads one self-contained page. The first path segment must
match the literal token. Each request uses its own connection. Uploads
require a single decimal `Content-Length` and use the raw request body.

| Request | Purpose |
| --- | --- |
| `GET /<token>` | Open the page |
| `GET /<token>/state` | List shared IDs, display names, sizes and upload limits |
| `GET /<token>/download/<id>` | Download one attachment by opaque ID |
| `POST /<token>/upload` | Send one file with a percent-encoded UTF-8 basename in `X-Crowbar-Filename` |
| `POST /<token>/text` | Send nonempty UTF-8 text |
