# Checking a displayless question on a paired machine

**Checked** 2026-12-27 for [#1581](https://github.com/crowbaros/crowbaros/issues/1581)
on `0c369a1f3993dc978bcfa5e669dfd014cdec47ea` over
`521f4ebcf58f99cf416778396e4e7f4039e17e38`. The
[scenario](../../lever/tests/suite/codex/fleet.rs) used two Lever
processes with independent temporary homes and stores, fresh synthetic
identities, the person sockets and direct loopback TCP. A scripted
Codex harness raised the requests. No display, real account, live Model
or external machine took part.

## Observations

- Both ends reviewed reversed views of the same pairing. Neither list
  contained the pair before confirmation. Both saved it privately and
  the answering Lever found it again after restarting. The one-time
  code was absent from both fleet records and Lever logs.
- The owner received `Review questions`. The other Lever had an
  unrelated empty thread with the same ID. The destination verified,
  and a fresh connection after a dropped TCP connection returned the
  same waiting request. A changed turn and an incomplete answer were
  refused. The owner accepted `Latest` and `Recovery` once. The harness
  replied `Reviewed.` and one answered request appeared on the owner.
  Duplicate delivery was stale. The other thread stayed empty.
- The scripted `run` request required command approval. The route
  reported a protected local decision. An answer naming the approval
  was refused. Only the owner's local decline reached the harness.
- Removing trust on the owner closed the route while another question
  waited. Removing the peer locally prevented contact. Pairing the same
  public keys again gave a different binding. The old ticket failed,
  the question still waited and a fresh decline produced `Skipped.`.

## Reproduction and limits

Prepare the repository as described in [Lever's build guide](../../lever/README.md#build-and-test).
The examples built and the following single filtered test passed.

```sh
python3 base/capacity.py run -- cargo build --locked --all-features -p crowbar-lever --examples
python3 base/capacity.py run -- cargo test --locked --all-features -p crowbar-lever --test suite -- codex::fleet::displayless_question_is_answered_once_at_its_verified_origin_after_reconnect --exact
```

This run exercised the person socket and the real transport. It did
not exercise a graphical surface, terminal rendering, a real network,
live harnesses, verification without a thread, cancellation, expiry or
a replacement machine. The [fleet guide](../../lever/fleet.md) describes
the client contract. Remote launches and project links are separate
deliveries.
