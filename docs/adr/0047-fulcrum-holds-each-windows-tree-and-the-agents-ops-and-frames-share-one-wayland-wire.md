# Fulcrum holds each window's tree, and the Agent's ops and frames share one Wayland wire

**Status:** accepted on December 3, 2026, by Jim Martin. It changes how [ADR 0046](0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md) reads a tree and opens its two doors, and how [ADR 0044](0044-lever-sends-desktop-context-as-deltas-and-fulcrum-enforces-shares.md) delivers a capture. The shares, the Agent's pointer, and every rule that holds them stay as those records wrote them.

The Agent sees a window as a picture, and the picture travels badly. The tree of an app's controls is planned as something Lever reads from a bus that knows nothing of Fulcrum's windows. And nothing on the machine could watch a window at the rate it is drawn.

The question was whether CrowbarOS should carry pixels and trees as an OS that owns its compositor can: frames without a copy, a tree for every window held where the window is, and one typed wire for all of it.

These are the facts as read on December 3, 2026. What is said of Fulcrum and Lever was read in their code on `main`. What is said of other programs was read at their sources and not run.

- **Fulcrum encodes each capture on the thread that draws the desktop.** It draws the capture off screen, reads the pixels back, scales them, writes a PNG with an alpha channel, turns that to base64, and puts it in a JSON frame. Lever takes frames of up to 16 MiB to hold one.
- **A display capture is mostly wallpaper.** One of a 1920 by 1080 display with a textured wallpaper is about 3 MB ([#535](https://github.com/crowbaros/crowbaros/issues/535)).
- **Every op on the agent socket is JSON behind a length.** An input op is a few hundred bytes. A capture is millions.
- **A harness takes an image as base64 in JSON.** The Model Context Protocol carries it so. That cost is the harness's, and no wire of ours removes it.
- **A standard protocol carries frames without a copy.** `ext-image-copy-capture-v1`, with `ext-image-capture-source-v1`, has been in wayland-protocols' staging set since August 2024. The client hands over a buffer, in shared memory or a dmabuf. The compositor fills it and says which part changed. A source is a display or one window. Fulcrum offers neither protocol to any client.
- **Fulcrum can already draw into a dmabuf**, and it generates its protocol code from XML, a protocol of our own included.
- **The accessibility bus does not know a Wayland surface.** A tree on it belongs to a process. [#530](https://github.com/crowbaros/crowbaros/issues/530) plans to match a window to a tree by the process that owns it.
- **GPUI has a tree upstream and our copy does not.** AccessKit support merged into GPUI on May 27, 2026 ([zed#56065](https://github.com/zed-industries/zed/pull/56065)). It is the plumbing: each component still has to name its controls. The release our apps pin, 0.2.2, is older. On Linux, AccessKit publishes a tree on the accessibility bus.
- **Nobody has standardized a tree over Wayland.** GNOME's Newton prototyped it: a toolkit pushes AccessKit's tree to the compositor with the surface's commit, so the tree and the frame agree. It was still a prototype when last described, in April 2025, and we found no later word of it.
- **Chromium puts a page's content in its tree only when started with `--force-renderer-accessibility`**, which slows every page.

## The decision

### Fulcrum holds the tree

- **Fulcrum keeps a tree for each window the Agent may see**, tied to the window's surface: each control's name, role, state, text, and place. A place is in the window's own coordinates, the ones the Agent's pointer takes.
- **An app gives Fulcrum its tree over a Wayland protocol of ours.** The app sends the tree, and then what changed, for a surface. Fulcrum applies each change with that surface's commit, so a tree never describes a frame the window has not drawn. The tree's vocabulary is AccessKit's, so a toolkit that has AccessKit needs an adapter and no more.
- **Every app of ours gives a tree.** Our copy of GPUI is brought up to one that has AccessKit, and each first-party app names its controls. An app of ours with a window and no tree fails its tests.
- **Other apps are bridged in from the accessibility bus.** Base starts the bus, as ADR 0046 decided. A bridge in Lever reads the tree of a GTK, Qt, or Chromium window from it and gives it to Fulcrum for that window. The bridge reads a window only while a share lets the Agent see it.
- **The same shares gate it.** Any share that lets the Agent see a window covers its tree, as ADR 0046 decided, and Fulcrum refuses a read while the desktop is locked. Fulcrum is now the one place that refusal is made.
- **A tree is live.** A reader is given the tree and then each change, for as long as its share holds.
- **A Chromium the Agent starts has its pages in its tree.** A browser a thread opens in the Agent's workspace starts with the flag. The person's own Chromium does not, and the Agent reads its pages from captures.
- **The Agent still acts with its pointer**, at the place the tree gives. Whether it may act through a tree stays the vision's open question.

### One wire

- **A thread's Wayland socket is the one door.** Lever gives each thread a socket, as ADR 0046 decided. Everything a thread's programs may ask of Fulcrum is asked there, in Wayland's own wire: binary, typed, and able to pass a descriptor.
- **The standard protocols are offered there**, as ADR 0046 decided: the virtual keyboard and virtual pointer, the list of windows, and capture.
- **A protocol of ours says what they cannot.** It names a window for an op, takes plain text, answers each op done or refused and why, waits until the window has drawn, reads the tree, reads the Agent's clipboard, and gives the desktop context. This is what ADR 0046 called Lever's door. Any program a thread runs may use it, so a program that is not Lever learns as much as Lever does.
- **Lever is a client of that socket**, for its tools. It keeps one connection of its own for what belongs to no thread: making a thread's socket and ending it. That connection speaks the same wire.
- **The JSON agent socket goes** when its last op has moved. The shell's control channel and the unlock authority's socket stay as they are. Neither is the Agent's.
- **The rules do not move.** The shares, the hold when the person steps in, the stop control, the lock, the pace, and the one thread to a window are Fulcrum's, around the Agent's pointer, and hold for every op on the wire.

### Frames

- **Fulcrum fills a buffer the client hands it.** With a dmabuf, the GPU draws straight into the client's memory and no pixel is copied. With shared memory there is one copy. Fulcrum says which part of the frame changed.
- **A capture is one frame.** A stream is a capture session left open: Fulcrum fills the next buffer when the source has changed, up to the display's rate.
- **A stream is gated as a capture is**, by the same shares, with no share of its own. It stops in the person's windows while the desktop is locked.
- **A watched window keeps its outline.** While a stream is open on a window or a display, Fulcrum keeps the outline on it, as it does for a window in use, and the mark shows looking. A single capture still draws its brief outline.
- **What a capture leaves out, a stream leaves out**: the Agent's surface, the mark, an ask.

### Encoding

- **Fulcrum encodes nothing.** It hands over pixels. Lever makes the image a harness takes, off the thread that draws the desktop. A program that wants pixels, such as a model on the machine, takes them as they are.
- **A display is captured without its wallpaper.** Fulcrum draws a flat colour in its place.
- **Lossless first.** Lever writes a PNG, with no alpha channel where every pixel is opaque.
- **Nothing is sent twice.** When what a thread captures has not changed since its last take, the tool says so and sends no image.
- **Lossy above a budget.** A capture still over the budget, as a window full of a photograph is, is sent as lossy WebP or JPEG.

### What is built, and when

Each step ends in something a person can use. Steps 1 and 3 come before the rest of ADR 0046's steps.

1. **Frames on the wire.** A thread's socket ([#531](https://github.com/crowbaros/crowbaros/issues/531)) with the standard capture protocols, the stream's outline, and Lever taking its captures there and encoding them. This closes #535.
2. **The ops move.** The protocol of ours, with Lever's tools on it, and the end of the JSON agent socket.
3. **The tree from the bus.** #530, with the tree landing in Fulcrum and read on the wire.
4. **Our apps give a tree.** GPUI brought up, each app's controls named, and the test that fails an app without one.
5. **Our apps push it.** The tree protocol's adapter in our copy of GPUI, so our apps' trees arrive with their frames and not by way of the bus.

## Considered Options

- **The accessibility bus alone**, as ADR 0046 had it. Standard, and the least to build. Rejected: a tree would go round Fulcrum, a window would be matched to a tree by its process, and nothing would tie a tree to the frame that drew it.
- **Our protocol alone, and no bus.** Rejected: GTK, Qt, and Chromium would give no tree at all.
- **Wait for a standard tree protocol.** Rejected: the one attempt is a prototype, and its shape is the one taken here, so little is lost if it arrives.
- **Chromium's flag for every browser.** Every page would have a tree. Rejected: every page would pay for it whether or not the Agent ever looked.
- **JSON for the ops, and frames by descriptor.** Nearly all the cost is in the frames, and far less would be rewritten. Rejected: Lever would hold a Wayland connection for frames and a JSON socket beside it for each thread, and a program that is not Lever would still learn less.
- **A binary framing of our own on the agent socket.** Rejected: a third wire format, when Fulcrum already generates one that passes descriptors.
- **PipeWire and the portal's screen cast.** What recorders and browsers read. Rejected for now: a new C library in Fulcrum, and a stream that leaves Fulcrum's reach once it is handed over. It can be built on the capture protocol later, as other desktops do.
- **Fulcrum encodes on a thread of its own.** Rejected: threads and encoders in the compositor, for work Lever can do.
- **Lossy for every capture.** The smallest. Rejected: an artefact on small text is a misread.
- **Lossless alone.** Rejected: a window full of a photograph or a video would stay at the cap.
- **A share of its own for watching.** A capture share could then never become a stream. Rejected: a third switch, for a difference the standing outline already shows.

## Consequences

- Fulcrum gains the capture protocols, the list of windows, a protocol of ours for ops and one for trees, a tree for each seen window with a bound on its size, and an outline that stands while a stream is open. It loses the JSON ops on the agent socket, its PNG writer for captures, and base64.
- The ops built for ADR 0046's first step are written again on the new protocol. What they do does not change.
- Lever gains a Wayland client built on Fulcrum's wire crate, the encoders, a client of the accessibility bus, and the bridge. CI's `Lever` job has to run when that crate changes.
- ADR 0046's "one core, two doors" is now one core and one door, with two vocabularies on it. Its line that a program on the standard protocols learns less than Lever holds only for a program that does not use ours.
- ADR 0044's captures were PNG, scaled by Fulcrum to 1920 pixels on the longest edge. Lever now scales and encodes, and a capture may be lossy.
- [ADR 0015](0015-our-own-compositor-on-smithay.md)'s rule that no app is offered capture holds for every app the person starts. Whether those apps get it is [#346](https://github.com/crowbaros/crowbaros/issues/346)'s to settle, and the same code would serve it.
- The Agent never sees the wallpaper in a capture.
- A tree read from the bus is as late as the bus makes it, and a window whose process has several is matched by more than its process. Only a tree an app pushes arrives with its frame.
- Bringing GPUI up moves every first-party app and the shell off the release they pin, and the patches our copy carries have to be carried over.
- The person's own Chromium, and every Electron app, gives its own controls and no page.
- A tree passes through Fulcrum, so an act through a tree could be held to the Agent's pointer's rules in one place. ADR 0046's reason for refusing such acts is weaker for it.
- The wire can carry frames to a model on the machine at the display's rate. Whether CrowbarOS helps a person run one is still the vision's open question.
- What a share holds against is unchanged: an Agent that is mistaken, not a program set on getting round it.
- Left for the spec: the names and messages of the two protocols, the budget and which lossy format, whether Fulcrum offers a source at a smaller size, the bound on a tree, how the bridge matches a window, and which test fails an app with no tree.
