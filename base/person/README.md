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
  `bus_address_at`), the desktop's names (`DESKTOP_NAMES`), what tells an
  app to offer its tree on the accessibility bus
  (`ACCESSIBILITY_ENVIRONMENT`), and what keeps NVIDIA's
  driver out of it (`graphics_drivers`). The launcher gives it to every app
  and to the session bus, and the unlock helper to the keyring's daemon, so
  a program either starts is at the same bus, compositor socket, and locale.
- **`graphics_drivers`**: what keeps a program from loading NVIDIA's
  user-space driver on a machine with no NVIDIA display device
  (`driver_environment`). Base carries NVIDIA's driver in every image, and
  without NVIDIA's GPU its Vulkan and EGL libraries still load in every
  program that draws, and run the setuid `nvidia-modprobe` several times to
  look for a device, which slows each app's start. Where no PCI device in
  `/sys/bus/pci/devices` has NVIDIA's vendor ID (`0x10de`) and a display
  controller's class (`0x03…`), the program gets
  `VK_LOADER_DRIVERS_DISABLE=nvidia_icd.json`, and
  `__EGL_VENDOR_LIBRARY_FILENAMES` listing every EGL vendor's manifest in
  `/usr/share/glvnd/egl_vendor.d` but NVIDIA's `10_nvidia.json`, in
  libglvnd's order, left out when none would remain or the folder cannot be
  read. Where an NVIDIA display device is, or the PCI devices cannot be
  read, it gets nothing. The apps' environment holds it, and
  `crowbar-shell-connect` gives it to the shell.

## Test

```sh
cargo test --locked -p crowbar-person
```

The tests need no root. They look up this account and bind a socket in the
system's temporary directory. The tests of `graphics_drivers` read PCI
devices and EGL vendors from a temporary directory; the apps' environment's
own tests read this machine's, and change nothing.
