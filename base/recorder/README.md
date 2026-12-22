# The recorder

`crowbar-recorder` records one display, window or region at a time, with
desktop sound and the microphone, as the person. [Base's guide](../README.md#screen-recording) covers
the service, the files and how a recording ends. The
[architecture guide](../../docs/architecture.md#screen-recording) covers who
draws the picture and what is left out of it. The messages are
[`crowbar_protocol::recorder`](../../libs/crowbar-protocol/README.md).

## Inside

| Module | What it does |
| --- | --- |
| `service.rs` | Holds the one recording, answers both sockets and tells subscribers what changes |
| `capture.rs` | Fulcrum's Wayland client: finds the target, asks for pictures, hears the lock |
| `clock.rs` | The recording's time, less its pauses, which the picture, the sound and the mark go by |
| `sound/` | Listens through `pw-record`, keeps each source in step with the clock, and mixes them into FFmpeg's second input |
| `recording.rs` | One recording, from its first picture to its file, and every way it ends |
| `encode.rs`, `pace.rs` | Hand pictures to a writer thread that owes 60 frames for each second. A still picture is repeated. A picture the encoder has no time for is dropped. No picture is in a frame from before it was captured. Once two seconds of frames are owed, they are cut. |
| `graphics.rs`, `gpu/` | The routes through the GPU. All of the crate's `unsafe` code is in `gpu/`, which loads each library when it is first used. |
| `shm.rs`, `picture.rs` | The route through ordinary memory, and fitting a picture into the video's frame |
| `ffmpeg.rs` | Every command line of `ffmpeg` |
| `footage.rs` | What of a file plays, and giving it a name |
| `desktop.rs` | Notifications for what no card of the shell's shows, held until the desktop is unlocked |

A recording tries its routes in order: NVENC, reading back from the GPU, then
ordinary memory. The first that takes Fulcrum's offer makes the buffers. With
the last two, `ffmpeg` tries its encoders on each GPU and then x264. What is
left to try is a `Plan` in `encode.rs`.

A recording has started once the head of the video is in its file. That does
not prove the encoder, because `ffmpeg` writes it before it encodes. So while
nothing in the file plays, a route or an encoder that fails gives way to the
next of the plan, with a capture session of its own, whether or not the start
was answered.

On shutdown the recorder gives saving and the last writes to followers
one shared deadline of 5.5 seconds. It waits for each connected follower's
queued events to reach its socket, including the file name and the return
to idle. It needs no reply. A follower can miss the result if its queue
fills, a socket write stalls for two seconds, or the shared deadline
expires.

A sound card's clock drifts from the machine's. `sound/track.rs` learns when
each sample was heard from when the samples arrive, and reads them by the
recording's clock. When the picture has frames cut, as many samples are left
out. The sound is written 60 ms behind the picture, or up to 250 ms when a
source is late, since a gap is heard sooner than a repeated picture is seen.
When the encoder falls behind, the sound waits with the picture, never more than
100 ms ahead of it.
FFmpeg holds the picture while it waits for sound. Base's FFmpeg 6.1 holds
eight frames and then takes no more, so pictures are lost while a source is
more than 130 ms late, and not otherwise. FFmpeg 9.1 has no such limit.

NVENC takes a frame from 145 by 49 to 4096 by 4096 on the driver it was tried
with. A smaller region, or a GPU without NVENC, is read back as NV12 for
`ffmpeg`, which tries VAAPI and then x264.

## Testing

The tests in `tests/service.rs` run the program against a stand-in for Fulcrum
([`tests/fulcrum/`](tests/fulcrum/mod.rs)). Those that need `ffmpeg` or
`ffprobe` skip themselves where they are not installed, and fail instead when
`CI` is set. Those that need a GPU always skip without one. In `tests/sound/`, a stand-in for
`pw-record` plays a tone for each source.

## Measuring

```sh
cargo run --release --locked -p crowbar-recorder --features test-support \
  --example measure_gpu -- 10
```

It draws made pictures at 60 frames a second through each GPU route and
prints the frames that were late and the program's CPU time.
