# Acting on a window's tree

Each file is one complete Wayland message in hexadecimal bytes, including
the object, opcode and length, on the little-endian systems CrowbarOS runs
on. These are independent examples. The two choices use the same IDs to
make the differing arguments clear.

- A version 5 reader (object 10) receives `revision`. On the thread's
  version 5 operations object (9), `command` and `control` create operation
  11 for window `0x5` and wait up to 100 ms for a draw. One names
  `notes::Save`. The other clicks node 17.
- On the app's version 2 tree (4), `app-offer` attaches stamp 41 to
  surface 5. Fulcrum sends `app-command` or `app-control` for that stamp.
  The app accepts serial 42 with `app-finished`.
- A version 2 bridge update (8) sends `bridge-offer` for stamp 41.
  On the bridge (7) Fulcrum sends `prepare`, Lever replies `ready`,
  and Fulcrum checks use again before `invoke`. The bridge reports
  refusal with `bridge-finished`. The two directions give `ready` and
  `invoke` the same opcode.

Fulcrum checks every message. Lever checks the thread and bridge
exchanges. The GPUI tests exercise the app exchange with Wayland's client.
