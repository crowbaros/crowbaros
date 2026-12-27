# Formal verification in CrowbarOS

CrowbarOS uses [Kani](https://model-checking.github.io/kani/) to mechanically
verify deterministic Rust logic directly against production code. Verification
harnesses live behind `#[cfg(kani)]`, add no Cargo dependencies, and are never
compiled into shipped binaries.

## Verification levels and terminology

State clearly what kind of guarantee a check establishes. Never describe sampled
testing as a proof, and never claim coverage beyond the verifier's assumptions
and bounds.

| Kind | What it establishes | When to use it in CrowbarOS |
| --- | --- | --- |
| **Formal proof over a stated input domain** | Exhaustive verification over every representable value of fixed-width inputs (no loop unwind or size truncation). | Pure arithmetic, bounds/clamping, enum/state transitions, fixed-size protocol validation, geometry primitives, and authorization decision tables. |
| **Bounded model checking** | Exhaustive verification up to an explicit bound (for example `#[kani::unwind(N)]` or slices/strings up to length `L`). | Loops, parsers, framers, and bounded state-machine traces where every bound is stated explicitly beside the harness. |
| **Property-based testing** | Randomized exploration over generated inputs (`proptest` or similar) to find counterexamples in large or heap-heavy domains. | Complex parsers, string/UTF-8 transforms, or stateful workflows where symbolic execution is too slow or unsupported; never called a proof. |
| **Conventional example-based tests** | Concrete input/output checks, integration paths, wire compatibility, and regressions. | Readable examples of intended behavior, regression tests for past bugs, JSON/fixture wire contracts, external systems (sockets, D-Bus, SQLite, filesystems, GPUI), UI checks, and performance timing. |

## Tooling and setup

CrowbarOS pins Kani in [`.github/workflows/verify.py`](../../.github/workflows/verify.py)
and [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) (`kani-verifier`
`0.68.0`, toolchain `nightly-2026-08-21`). When changing either version,
update its archive hash in [`base/dev_kani.py`](../../base/dev_kani.py) as
well. Ordinary `cargo build`, `cargo clippy` and `cargo test` require neither
Kani nor its toolchain.

On x86_64 CrowbarOS, run this from the repository root.

```sh
base/crowbar_dev.py setup kani
```

This [developer setup](../../base/README.md#developing-crowbaros-on-crowbaros)
prepares GPUI and checks the SHA-256 of the Kani release bundle, the
`kani-verifier` crate and the nightly Rust archive before installing them.
Only Kani uses the nightly. Setup leaves `~/.cargo/bin` and any rustup
default alone. It checks the pinned `cargo`, `cargo fmt` and `cargo clippy`
both with and without Cargo's bin directory on `PATH`. Keep `~/.local/bin`
first. Run the same command again to finish an interrupted install.

On other systems with rustup, install the pinned release with these commands.

```sh
cargo install --locked kani-verifier --version 0.68.0
cargo kani setup
```

In each new checkout, prepare GPUI with
`python3 third_party/gpui/packaging/prepare-gpui.py` if `setup kani` has
not already done so. Run verification through the repository runner.

```sh
python3 .github/workflows/verify.py                      # every crate with #[kani::proof] harnesses
python3 .github/workflows/verify.py -p crowbar-protocol  # one crate
python3 .github/workflows/verify.py -p crowbar-protocol --harness shell_preserves_every_service_timeout
python3 .github/workflows/verify.py --list               # list crates with harnesses
```

The runner checks the pinned Kani version, applies per-harness and per-package
timeouts, and fails closed if Kani exits non-zero, times out, omits a summary,
fails any harness, or verifies zero harnesses.

## Standards for every proof harness

1. **Verify production code directly.** Call the actual production function or
   type under `#[cfg(kani)]`. Do not duplicate the implementation solely to prove
   the copy.
2. **State the specification independently.** Express expected bounds and rules
   from the documented contract rather than reusing internal helper functions or
   constants whose bugs could mask each other.
3. **Document the contract, domain, assumptions, and bounds.** Put a concise doc
   comment on every `#[kani::proof]` harness stating:
   - What behavior and safety property the harness proves in plain English.
   - The exact input domain and any `kani::assume` preconditions.
   - Any unwind or size bounds and any unsupported or stubbed operations (or
     state `None; full domain` when unbounded).
4. **Keep assumptions non-vacuous.** Prefer constructive symbolic generators
   (such as `if kani::any() { A } else { B }`) over `kani::assume`. When an
   assumption is necessary, ensure the constrained domain is obviously
   non-empty so the assertions cannot pass trivially.
5. **Keep verification code out of shipped binaries.** Put harnesses and helper
   `impl kani::Arbitrary` blocks inside `#[cfg(kani)] mod proofs` (inline or in
   a `#[cfg(kani)] mod proofs;` file). Do not add verification crates to
   `Cargo.toml` or ship test/verification hooks. Both workspaces declare
   `unexpected_cfgs = { level = "warn", check-cfg = ['cfg(kani)'] }`, and
   `xtask` excludes `#[cfg(kani)]` items and modules from shipped-code scans.
6. **Follow workspace lints.** Harnesses compile as part of the crate under
   `cargo kani`; avoid `.unwrap()` and `.expect()` (use `let Some(...) = ... else { panic!(...) };`
   or `assert!`).
7. **Prove the verifier catches a defect.** When adding a new proof suite,
   temporarily introduce a defect in the production code, verify that Kani fails
   and reports a counterexample, restore the production code, and confirm
   verification succeeds.

## Working example: notification timeouts

In [`libs/crowbar-protocol/src/notifications.rs`](../../libs/crowbar-protocol/src/notifications.rs),
`timeout_for` (D-Bus service boundary, `i64` ms) and `clamp_timeout` (shell
boundary, `Option<u64>` ms) implement the notification timeout contract:

- Critical notifications never time out (`None`).
- Noncritical notifications always time out in `1..=30` seconds.
- At `timeout_for`, `<= 0` selects the urgency default (5 s for `Low`, 8 s for
  `Normal`); at `clamp_timeout`, `None` selects the urgency default while
  `Some(0)` clamps up to 1 s.
- The shell preserves every timeout produced by the notification service across
  its `Option<u64>` millisecond wire encoding.

```rust
#[cfg(kani)]
mod proofs {
    use super::*;

    impl kani::Arbitrary for Urgency {
        fn any() -> Self {
            let value = match kani::any::<u8>() {
                0 => Self::Low,
                1 => Self::Normal,
                _ => Self::Critical,
            };
            match value {
                Self::Low | Self::Normal | Self::Critical => value,
            }
        }
    }

    /// Contract: The shell (`clamp_timeout`) preserves every timeout produced by the
    /// notification service (`timeout_for`) after its millisecond `Option<u64>` wire
    /// encoding, for every urgency and every representable `i64` duration.
    /// Domain: Full `Urgency` x `i64` (`i64::MIN..=i64::MAX`).
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn shell_preserves_every_service_timeout() {
        let urgency: Urgency = kani::any();
        let expire_timeout_ms: i64 = kani::any();

        let from_service = timeout_for(urgency, expire_timeout_ms);
        let on_wire = from_service.map(|duration| {
            let Ok(ms) = u64::try_from(duration.as_millis()) else {
                panic!("service timeout milliseconds must fit in u64");
            };
            ms
        });
        assert_eq!(clamp_timeout(urgency, on_wire), from_service);
    }
}
```

Implementing `kani::Arbitrary` inside `#[cfg(kani)] mod proofs` keeps `#[cfg_attr]`
off production types while the exhaustive `match` ensures adding a new `Urgency`
variant fails to compile under Kani until the generator covers it.

## Interpreting counterexamples

When a harness fails, re-run it directly with concrete playback to inspect the
exact failing inputs:

```sh
cargo kani -p crowbar-protocol --lib \
  --harness defaults_and_zero_distinction_across_interfaces \
  -Z concrete-playback --concrete-playback print --output-format terse
```

Kani prints the failed assertion or safety check (overflow, out-of-bounds index,
panic, unreachable/invalid value) together with the concrete bytes fed to each
`kani::any()` call.

- **Implementation defect:** Fix the production code, keep the proof unchanged,
  and preserve a concise unit regression test for the discovered counterexample
  when the failure came from an existing bug.
- **Over-broad input domain:** Add only the precondition enforced by callers or
  the wire contract, document it in the harness doc comment, and verify that the
  caller actually establishes it.
- **Never weaken a specification** merely to make a failing proof pass.

## Retiring redundant example-based tests

Only retire example-based assertions after the corresponding proofs are
reproducible locally and enforced in CI (`Verify` job under `CI passed`).

- **Retire** repetitive boundary-hunting or case-matrix unit assertions that are
  logically subsumed by a full-domain proof (for example, testing `i64::MIN`,
  `u64::MAX`, `10`, and `600_000` separately once the proof covers all `i64` and
  `Option<u64>`).
- **Retain** readable examples of intended behavior (so `cargo test` still
  documents and smoke-checks the contract without Kani), regression tests for
  real bugs, wire/JSON/fixture compatibility tests, integration tests across
  callers, external-dependency tests, UI checks, and performance checks.

## CI integration

[`.github/workflows/verify.py`](../../.github/workflows/verify.py) discovers
every crate in the root workspace and `compositor/` that contains `#[kani::proof]`.
[`.github/workflows/classify.py`](../../.github/workflows/classify.py) selects
`verify_packages` whenever a verified crate, any crate it depends on, or the
verification runner changes (and on weekly/full runs). The `Verify` job in
[`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) runs only for those
affected crates and is required by `CI passed`.
