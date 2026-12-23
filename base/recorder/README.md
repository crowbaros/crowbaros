# The recorder

`crowbar-recorder` records one display, window or region at a time, with
desktop sound, the microphone and the camera, as the person, for the person or
for a thread. A thread's recording never has the camera.
[Base's guide](../README.md#screen-recording) covers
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
| `camera/` | Finds cameras, reads one through `ffmpeg`, and decides when it may be open: `Lens` is the one place that opens or closes it. A connection of the shell's holds it and is sent its pictures |
| `bubble.rs` | Where the camera's round picture is in a frame, and drawing it into one in memory. `gpu/overlay.rs` draws it on the GPU |
| `recording.rs` | One recording, from its first picture to its file, and every way it ends |
| `encode.rs`, `pace.rs` | Hand pictures to a writer thread that owes 60 frames for each second. A still picture is repeated. A picture the encoder has no time for is dropped. No picture is in a frame from before it was captured. Once two seconds of frames are owed, they are cut. |
| `graphics.rs`, `gpu/` | The routes through the GPU. All of the crate's `unsafe` code is in `gpu/`, which loads each library when it is first used. |
| `shm.rs`, `picture.rs` | The route through ordinary memory, and fitting a picture into the video's frame |
| `ffmpeg.rs` | Every command line of `ffmpeg` |
| `footage.rs` | What of a file plays, and giving it a name |
| `desktop.rs` | Notifications for what no card of the shell's shows, held until the desktop is unlocked |

On the person's socket `service.rs` goes by the caller's control group. A
thread's process is refused, and so is a program one of the person's buses
started, since the bus does not say whether the person or a thread asked for it.
Each is refused as it connects, whatever it goes on to ask: start, stop, discard,
pause, the microphone, status and following. `crowbar record` in a terminal that
the session bus or the portal opened is refused this way too. A program that the
launcher service started is taken for the person's, whoever asked, so this is
[no boundary](../../docs/architecture.md#what-is-not-separated).

For a thread, `service.rs` redeems the ticket through `capture.rs` and records
what the grant says, whatever the request said. It holds the grant until the
end, and its other connections to Fulcrum present the grant's key. While it
redeems, no other start is taken, and a redemption that fails leaves the
recorder free. The person's start ends a thread's recording and waits for its
file.
`sound/listen.rs` reads what microphones there are with `pw-dump` and listens
to the one with the granted serial, which PipeWire gives to no other device
while it runs.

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

The camera's frames are squares of 720 pixels. A route keeps what the bubble
covers. When the camera gives a frame and the desktop does not change, it puts
that back and draws the bubble again, so the picture below is neither captured
nor converted twice. With no camera a route does nothing of this. On the routes
through the GPU only the camera's own frame is copied to it.

`Lens::rest` and `Lens::close` return once the camera is closed, whoever is
closing it. The thread of the shell's connection opens it, since the kernel ends
the `ffmpeg` with the thread that started it. A driver that does not give a
camera back within three seconds is said in the log and holds up nothing more
but the sign: `resting`, `lost` and the end of the connection wait until the
camera is closed. `Lens` counts it as open from before `ffmpeg` is started until
that process is gone.

NVENC takes a frame from 145 by 49 to 4096 by 4096 on the driver it was tried
with. A smaller region, or a GPU without NVENC, is read back as NV12 for
`ffmpeg`, which tries VAAPI and then x264.

## Testing

The tests in `tests/service.rs` run the program against a stand-in for Fulcrum
([`tests/fulcrum/`](tests/fulcrum/mod.rs)). Those that need `ffmpeg` or
`ffprobe` skip themselves where they are not installed, and fail instead when
`CI` is set. Those that need a GPU always skip without one. In `tests/sound/`, a stand-in for
`pw-record` plays a tone for each source. In `tests/camera/`, one for the
camera's `ffmpeg` gives a face of two colors, and each test asks the kernel
whether that program still runs once an answer has come. In a guest,
[`usb_camera.py`](../checks/usb_camera.py) is a USB camera that is a program.

## Measuring

```sh
cargo run --release --locked -p crowbar-recorder --features test-support \
  --example measure_gpu -- 10
```

It draws made pictures at 60 frames a second through each GPU route, without
and with a camera's bubble, and prints the frames that were late and the program's CPU time.
