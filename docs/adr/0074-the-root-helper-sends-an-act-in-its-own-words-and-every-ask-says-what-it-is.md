# The root helper sends an act in its own words, and every ask says what it is

**Status:** accepted on December 10, 2026, by Jim Martin. Amended by [ADR 0075](0075-a-yes-needs-no-scrolling.md): a yes no longer waits for a long act's end to be in view, and the card has no hint line. Amended by [ADR 0076](0076-an-ask-names-a-thread-by-its-title-beside-its-id.md): an ask names a thread by its title beside its ID. It amends [ADR 0054](0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md): the root helper sends an act as structured words, the person's own ask dims every display, and the ask card says how many asks wait behind it. It settles the ask card's words and look, which ADR 0054 left open as "the ask card's visual layout", within the text and fonts of [ADR 0055](0055-fulcrum-shapes-ask-text-with-cosmic-text-and-root-owned-system-fonts.md). The spec is [#707](https://github.com/crowbaros/crowbaros/issues/707); [#719](https://github.com/crowbaros/crowbaros/issues/719) builds the words and the wire, and [#720](https://github.com/crowbaros/crowbaros/issues/720) the design.

These are the facts as read on `main` at `13502549`, in `compositor/src/ask/`, `compositor/src/text.rs`, and `base/helpers/src/root_helper/`.

- **The root helper sends the act as one string.** It writes lines such as `action: software install`, `packages: tree`, and `command: /usr/bin/xbps-install -y -- tree`, and Fulcrum cannot tell a label from a value or one kind of act from another.
- **Every act as root is titled "Confirm root action"**, whatever it is, and the line beneath reads "Requested by your desktop" or "Requested by the Agent, in thread …".
- **Every ask puts its body in one monospace box**: a command, a package install, and the sentences that explain YOLO mode alike.
- **Installing one package and turning on YOLO mode for the whole machine get the same card.**
- **The hint line repeats the buttons**, and the Yes button changes its words three times: "Scroll to end", "Wait…", "Yes (Ctrl+Alt+Enter)".
- **The person's own ask takes every key and the whole pointer, and dims one display.** The others look live while nothing on them responds.
- **The card shares nothing with [DESIGN.md](../../DESIGN.md)**, which says trusted surfaces "are not designed yet", and Fulcrum's renderer draws square solid fills and text, and nothing else.

## The decision

### Scope

- **The design may change the card's look, its words, and its behaviour.**
- **Fulcrum's drawing code may gain whatever the design calls for.** A new crate is allowed, with an ADR in the pull request that adds it.
- **No other product's dialog is the reference.** The card takes DESIGN.md's type scale and spacing, keeps one fixed palette that no theme changes, and keeps an authority mark no Tool surface uses.

### An act as root, on the wire

- **The root helper sends a structured act, and sends the words themselves.** An act is a title, a sentence when it has one, and rows. A row is a label and its value, with the value marked as machine text or words. A batch is a title and its acts, in order, each with its own title, sentence, and rows.
- **Titles and labels are fixed phrases, never text from a caller.** Only a row's value carries what a caller asked for.
- **Fulcrum draws what it is sent in fixed slots and knows nothing of packages or services.** It never splits text to find a title, a sentence, or a row.
- **A yes stays bound to the exact bytes of what was sent.** Fulcrum echoes the act with its answer, and the root helper refuses a yes whose act differs from the one it sent in any byte of any word, in a value's kind, or in the order or count of its rows or acts.
- **The ask channel's version changes**, and an `update` carries the same structure as an `ask`. The messages are the fixtures in [`compositor/tests/fixtures/root-helper-ask/`](../../compositor/tests/fixtures/root-helper-ask/README.md).

### The words of an act as root

- **The title names the act**, in fixed words from the table below.
- **The line beneath says who asked**, in one form for every ask: "Asked for by your desktop", "Asked for by the Agent, in thread 12", "Asked for from the bar", "Asked for from the Agent's surface".
- **The effect sentence is set in the sans face directly under the title, before the rows.** It is the act's sentence, never a row.
- **Rows set a label in the sans face with its value beside it.** Monospace is for machine text alone: commands, paths, and package and service names.
- **The `action:` line goes**, since the title says it. The Command row stays wherever the root helper runs a command.
- **A batch is titled by its count.** Each act is a numbered group, in order, with its own title, sentence, and rows.

| Act | Title | Rows |
|---|---|---|
| A command | Run a command as root | Command · In |
| Software install | Install software | Packages · Command |
| Software remove | Remove software | Packages · Command |
| Software update | Update all software | Command |
| Power restart | Restart the machine | Command |
| Power off | Power off the machine | Command |
| Power sleep | Put the machine to sleep | Command |
| Snapshot create | Create a snapshot | Label |
| Snapshot restore | Restore a snapshot | Label |
| Service start | Start a service | Service · Command |
| Service stop | Stop a service | Service · Command |
| Service restart | Restart a service | Service · Command |
| Core dump | Copy a core dump | Core · Program · Size · Copy to |
| A batch of N | N acts as root | each act numbered, with its own title, sentence, and rows |

### The asks for YOLO mode and a root allowance

These two are the asks whose yes turns asks off. Fulcrum writes them itself.

- **They are set in the sans face, in short sections**, with the words below. Every claim the card made before is kept.
- **YOLO mode's title carries its duration**, one of "Turn on YOLO mode for 15 minutes", "Turn on YOLO mode for 1 hour", "Turn on YOLO mode for 1 day", and "Turn on YOLO mode until you switch it off". **A root allowance's title names the thread.**
- **They look plainly heavier than a one-off act**: an amber band across the head of the card and an amber Yes, where a one-off act has a thin amber line and a green Yes.
- **A yes is given the same way as for any ask.**
- **The pair adds no new glossary term.**

YOLO mode, for 1 hour:

> **Turn on YOLO mode for 1 hour**
> Asked for from the bar
>
> For the whole machine. While it is on, nothing asks.
>
> **Opens**
> - Every thread and every program of yours may act as root.
> - sudo takes no password, at a console and over SSH. Anything running as you has full root.
> - The Agent may take the clipboard and captures, and use any app's window, with no share.
>
> **Still shown**
> Each take and each use draws its outline and shows in the mark.
>
> **While locked**
> Nothing of yours is taken or used. Acts as root go on.
>
> **Ends**
> In 1 hour, when you switch it off, or when the machine restarts.

For "until you switch it off", the last section reads:

> **Ends**
> Only when you switch it off. It stays on through every restart of Fulcrum and of the machine.

A root allowance:

> **Let thread 12 act as root**
> Asked for from the Agent's surface
>
> A root allowance for this one thread. While it is on, thread 12 acts as root with no ask.
>
> **Unchanged**
> - Other threads still ask.
> - Captures, the clipboard, and use of your windows keep their own shares.
>
> **While locked**
> It stays on.
>
> **Ends**
> When you switch it off; when the thread ends, is archived, or is deleted; or when Fulcrum, Lever, or the machine restarts.

### The foot of the card

- **The buttons carry the keys**: No with Esc, Yes with Ctrl+Alt+Enter, each key set quieter than its word.
- **Yes always reads "Yes".** It is drawn dim until it is ready, and its fill shows the half-second wait. The card has no "Wait…" label and no sentence about the wait.
- **One hint line, "Scroll to the end to answer.", shows only until the end of a long act is in view.**
- **On a thread's ask, a quiet button at the left of the foot reads "Let this thread act as root…"**, apart from No and Yes.

### Behaviour

Two things change from ADR 0054:

- **The person's own ask dims every display.**
- **The card says how many asks wait behind it**, as "2 more waiting" at the right of the line beneath the title. It says nothing when none wait.

The rest stays: the confirm chord, Escape, the half-second wait, scrolling to the end, one ask at a time, and where the card sits. A thread's ask still dims the Agent's surface alone. The card does not follow the pointer between displays and has no entrance motion.

### Why a yes waits half a second

ADR 0054 and the glossary say a yes counts only after the ask has been shown, unchanged and uncovered, for half a second, and neither says why. The wait does three things:

- **It stops a click already in motion from landing on a card that has just appeared.** The person meant that click for what was under the pointer a moment before.
- **It stops a yes to an act whose content was replaced a moment before.** An `update` that changes the act starts the wait again, so the person always has the act in front of them for half a second before a yes counts.
- **It makes sure the card has been on screen after a lock or a console switch.** The wait starts again when the desktop unlocks or the displays come back, so a yes never answers a card the person has not seen.

### Floors

No round of the design may go below these.

1. Nothing on the card is clipped or cut with an ellipsis. Everything wraps, and the card scrolls when it is too tall.
2. On a narrow card each row's label stacks above its value.
3. Every text meets 4.5 to 1 contrast against its ground. The title and an act's values meet 7 to 1.
4. No text is smaller than 12 logical pixels.

Every word and value is still escaped before it is drawn, as ADR 0055 requires, the root helper's titles and labels among them. Each word is drawn in its own slot, so its line breaks and tabs are escaped too: no value can forge a title, a label, or a row.

### How the design is judged

- **The design is reached by hill climbing**: a fixed set of twelve captures from the windowed VM, taken through QEMU's screendump since screencopy leaves the ask out, scored blind against a rubric by two models, Claude Fable 5.2 and Gemini 4 Neon at high effort, with the top defects fixed each round until both give 9 of 10. Beyond a general rubric for interface quality, the judges score what and who in two seconds, the exact act, that it is Fulcrum's, the two weights, the answer, that it holds at the narrowest card and both scales, and that it is short. #707 lists the captures.
- **The hill climb decides the exact colours, sizes, radii, card width, the shape of the authority mark, and whether a crate is needed**, within the floors.
- **The look is held afterwards by layout tests and the committed captures.** There is no pixel-for-pixel golden image test, which would fail on any font or rasteriser update.

## Considered Options

- **Keeping the act as one string, and having Fulcrum split it into labels and values.** Rejected: a caller's value could then hold what reads as a label or a row, and Fulcrum would have to guess where one ends. Structured words leave nothing to split.
- **Fulcrum writing the words for each kind of act, from a typed act the root helper sends.** Rejected: Fulcrum would have to know every act the root helper carries out, and change with it. The root helper already knows what it runs, so it words it, and Fulcrum draws what it is sent in fixed slots.
- **Taking another product's dialog as the reference.** Rejected: the card is Fulcrum's own trusted surface, and must not be taken for an app's window or a card in the Agent's surface.
- **A pixel-for-pixel golden image test of the card.** Rejected: it would fail on any font or rasteriser update. Layout tests and committed captures hold the look.

## Consequences

- **`crowbar_ipc::root_helper`** gains the structured act the root helper's end of the ask channel uses, and the channel states version 2. Fulcrum, which links no crate of the root workspace ([ADR 0031](0031-the-compositor-is-built-in-this-repository-again.md)), reads and writes the same messages with its own code, and the fixtures hold the two together. The root helper's client socket keeps version 1, since its messages keep their shape.
- **The root helper** words each act from the table above and compares the act Fulcrum echoes with the act it sent, word for word.
- **Fulcrum** reads the act strictly into its slots, refuses a field it does not know, draws the title, the line beneath, the sentence, and the rows from the structure, and escapes line breaks and tabs in every word. Its own two asks take the words above.
- **The lab's compositor check** raises its asks with the structured act and version 2, and Base's boot checks read the new words at the terminal.
- **Outside the card**, #719 left three readers of the act to settle:
  - A terminal that takes the person's password shows the act in the same words as the card, as lines: the title, the sentence, and each row as `Label: value`, a batch's acts numbered.
  - The root helper's log names an act by its kind alone, as before (`op=act:software.install`), and Fulcrum's by the ask's ID. Neither writes the act's words, since a value can hold paths and text from a caller.
  - Lever is unchanged. It never received the act's words, and what it tells a thread names the act as the thread asked for it.
- **Where #707 gives an example, the slice fills it in:** a thread is named by its ID, as in "Asked for by the Agent, in thread t-0123456789ab" and "Let thread t-0123456789ab act as root", since Fulcrum knows a thread by nothing else; a batch of one act is titled "1 act as root"; and the sentences of the power, snapshot, service, and core acts carry what their asks said of them before.
- **The glossary's** `Ask` and `Root helper` say that the root helper words the act, the person's own ask dims every display, and the card counts the asks waiting.
- **Left for #720:** the card's new look, the two weights, the foot of the card, dimming every display, and the count of asks waiting, judged as above.
