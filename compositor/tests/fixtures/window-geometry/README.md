# Window geometry

[`snapped.json`](snapped.json) is the geometry of a window snapped left
on a 1280 × 800 display without a bar or dock. Fulcrum's window actions
test compares the `crowbar_windows_v1` version 7 event on a real connection
with these fields. The actions library reads the same geometry and checks
the placement saved for that window. Version 6 clients receive no geometry.
