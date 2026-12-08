# The person's account and their programs' environment

`crowbar-person` is a library, part of Base: the person's account on this
machine and the environment their programs are started with. Base's helpers
([`../helpers/`](../helpers/README.md)) and its launcher
([`../launcher/`](../launcher/README.md)) share it, and nothing else may
depend on it, which `xtask` checks
([the layers](../../docs/architecture.md)). It depends on `libc` alone.

- **`account`**: the person's user ID (`PERSON_UID`), which Base's build
  gives their account whatever its name; an `Account` as `/etc/passwd` lists
  it (`account_by_name`, `account_by_uid`, `require`); this process's real
  user ID (`uid`); a listening socket one owner and group alone may use
  (`listen_as`); and an account's groups and the call that takes them with
  its IDs, as root may (`groups_of`, `take_account`). The crate's `unsafe`
  code is here alone.
- **`app_environment`**: the environment of the person's apps
  (`app_environment`, `app_command`), with the system's locale (`LOCALE`,
  `system_locale`), the apps' `PATH` (`app_path`), the session bus's socket
  and address (`session_bus_socket`, `session_bus_address`,
  `bus_address_at`), and what tells an app to offer its tree on the
  accessibility bus (`ACCESSIBILITY_ENVIRONMENT`). The launcher gives it to
  every app and to the session bus, and the unlock helper to the keyring's
  daemon, so a program either starts is at the same bus, compositor socket,
  and locale.

## Test

```sh
cargo test --locked -p crowbar-person
```

The tests need no root. They look up this account and bind a socket in the
system's temporary directory.
