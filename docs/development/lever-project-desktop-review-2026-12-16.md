# Checking the source and destination of a desktop quote

I repeated the [desktop walkthrough](lever-project-desktop-2026-12-16.md)
on 2026-12-16 UTC at `aaf65bb75d35870284384736872607017e6c9460` on
main `bdd46992f873094b1a48c9001a786b1bd3237597`. A fresh build with
`lab/void/desktop_check.py --only project-desktop` passed all 30 checks
in `results.json`. I inspected the 20 captures in order.

The primary and additional Atlas folders each opened in Files and
in a terminal. I compared the source and destination cards in 04a,
08a, 09a and 10a. The Files path fit on one line. The Viewer path
wrapped, with the PDF name and page number together on the next line.
Editor showed the Beacon file and line one for a new Beacon thread,
then line two for **River crossing review** in Atlas. The comment in
09a was intact. In 09b the **Change destination** tip and its keyboard
shortcut fit inside the drawer.

No message arrived during review. The existing Atlas thread received
only the chosen second line from Editor. I declined the window request
and checked the refusal in the scripted Model's input. The private
terminal text stayed out. Return reached the same Editor on workspace
two, and the unsent Beacon draft was still there.

[Shell tests](../../apps/shell/src/global_quote/destination_tests.rs)
covered two Editor windows with a focus change before intake. A quote
without an explicit window ID offered no return target in that case.
An explicit ID still selected the original window. Review in the
current thread closed the project panel and kept the first keystroke
in the message box. Searching by an additional folder selected the
project's primary folder for a new draft.

The affected Rust suites passed 4,415 tests with nine ignored. The
shutdown check ran separately. Both Clippy modes, formatting, dependency
checks, guardrails, 159 xtask tests, 237 lab tests, 387 Base tests,
10 packaging tests, 90 workflow tests and Python and shell lint passed.
The two-window case ran headlessly. The guest used one display in Dark
and a local scripted Model. I did not test live inference.
