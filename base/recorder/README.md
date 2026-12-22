# The recorder

`crowbar-recorder` records one display, window or region at a time, without
sound, as the person. [Base's guide](../README.md#screen-recording) covers
the service, the files and how a recording ends. The
[architecture guide](../../docs/architecture.md#screen-recording) covers who
draws the picture and what is left out of it. The messages are
[`crowbar_protocol::recorder`](../../libs/crowbar-protocol/README.md).

## Inside

| Module | What it does |
| --- | --- |
| `service.rs` | Holds the one recording, answers both sockets and tells subscribers what changes |
| `capture.rs` | Fulcrum's Wayland client: finds the target, asks for pictures, hears the lock |
| `recording.rs` | One recording, from its first picture to its file, and every way it ends |
| `encode.rs`, `pace.rs` | Hand pictures to a writer thread that owes 60 frames for each second. A still picture is repeated. A picture the encoder has no time for is dropped. |
| `graphics.rs`, `gpu/` | The routes through the GPU. All of the crate's `unsafe` code is in `gpu/`, which loads each library when it is first used. |
| `shm.rs`, `picture.rs` | The route through ordinary memory, and fitting a picture into the video's frame |
| `ffmpeg.rs` | Every command line of `ffmpeg` |
| `footage.rs` | What of a file plays, and giving it a name |
| `desktop.rs` | Notifications, held until the desktop is unlocked |

The route is chosen from Fulcrum's first offer. NVENC takes a frame from
145 by 49 to 4096 by 4096 on the driver it was tried with. A smaller region,
or a GPU without NVENC, is read back as NV12 for `ffmpeg`, which tries VAAPI
and then x264.

## Measuring

```sh
cargo run --release --locked -p crowbar-recorder --features test-support \
  --example measure_gpu -- 10
```

It draws made pictures at 60 frames a second through each GPU route and
prints the frames that were late and the program's CPU time.
