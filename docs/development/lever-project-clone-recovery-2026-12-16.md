# Reopening a restored checkout after a restart

[Delivery 6c](https://github.com/crowbaros/crowbaros/issues/1338) · 2026-12-16 UTC

The [clone walkthrough](lever-project-clone-2026-12-16.md#recovery-and-limits)
combined two observations. In the original socket test the replacement
was refused and the original was restored and opened twice in one Lever
process. The guest verified persistence across a restart separately,
with the checkout still in place.

I ran the [socket test](../../lever/tests/suite/projects/folders.rs)
at `af30e09b9055b00e5c75b3c663c66f26d068f28f` on main
`785104a5acf7ae20d19e804fa9583006056d45c5`. After refusing a different
directory and a symbolic link at the destination, Lever accepted the
original directory. I stopped Lever, started it on the same store and
retried the original open request. The single saved project kept its ID
and folder before and after the retry. The thread list stayed empty.

All seven [clone drawer tests](../../apps/shell/src/drawer/render/tests/projects/clone.rs)
passed. At 360 × 480 a disconnect during review disabled **Clone and open**,
removed its accessible shortcut and left **Esc edit** in the footer.
Ctrl+Enter did nothing. Reconnecting restored the button and shortcut.
The shortcut assertion failed on the earlier build.

These checks used local directories, sockets and a headless window.
I did not exercise the disconnect in a guest or contact a remote host.
