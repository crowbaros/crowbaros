# A recipe may take a release from its vendor's release manifests, checked by their SHA-512

**Status:** proposed on December 7, 2026, by Jim Martin. It amends [ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md).

[ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md) says a recipe pins its origin, and the download is checked against the checksum that origin publishes: GitHub's digest, a file of checksums, or a named field in a JSON manifest. Each of these is a SHA-256. A recipe for a vendor's own site names its files as paths under the site, built from the version in a plain-text file there.

Google publishes the Antigravity CLI, `agy`, in neither shape. Asked to install it, the Agent found no recipe could describe it and ran Google's own installer instead, so Packages neither lists the app nor can remove it.

These are the facts as seen on December 7, 2026:

- **Google publishes one release manifest for each machine.** `…/manifests/linux_amd64.json`, and the same for `linux_arm64` and for each with `_musl`, is a JSON object that gives the latest `version`, the `url` of its tarball, and the tarball's `sha512`.
- **The file's address cannot be built from the version.** For version `1.5.25`, the path holds `1.5.25-4542227695927296`, a build number nothing else gives, and the file is on another host than the manifest.
- **Google publishes no SHA-256 of the file.** Its installer checks the SHA-512 the manifest gives.
- **The tarball holds one program, `antigravity`.** Google's installer copies it to `~/.local/bin/agy` and runs `agy install`, whose only work, by its own help, is to add a `PATH` line to the shell's profiles and to remove old aliases. `agy` updates itself.

## The decision

- **A recipe may name a vendor's release manifests as its origin.** `origin.manifests` is the address of the folder that holds them, and `assets` names each machine's manifest in it, as `assets` names a Debian architecture for an apt repository. The manifest names the latest release, its file's address, and its checksum. A recipe with release manifests names no `origin.tag`: a manifest names only the latest.
- **The manifest is read as the origin it is.** It is fetched only from beneath the folder the recipe pins, and a redirect that leaves it is refused. Its version is checked as a version on a vendor's site is. The file's address must be `https`, with no query or fragment, and end in a plain file name.
- **A file from release manifests is checked against the checksum its manifest gives, and only such a file is.** `checksum.source = "manifests"` pairs with `origin.manifests` both ways, as `apt` pairs with `origin.apt`.
- **A checksum may be a SHA-512.** Where a manifest gives a `sha512`, the download is checked against that; where it gives only a `sha256`, against that. The command hashes every download both ways and keeps both in the app's record, so an update can tell the file installed by either. The install shows which kind it checked.
- **CrowbarOS ships a recipe for the Antigravity CLI**, `antigravity-cli`, which links `agy` to the program and names no install step. Base puts `~/.local/bin` on `PATH` already, so `agy install` would only change the person's shell profiles, which removing the app could not undo.

## Considered Options

- **Let Google's installer stay the way.** Nothing to build. Rejected: the app is outside the one way ADR 0040 gives for vendor apps, so Packages cannot list or remove it, and the Agent has to read and run a script each time.
- **A recipe that names the file's address with `{version}` and a build number.** Rejected: the build number changes with each release and nothing publishes it but the manifest, so every release would wait on a change to the recipe.
- **Fields of the manifest named in the recipe**, as `checksum.field` names one. More vendors could be described. Left for when a vendor needs it: the one vendor met so far uses `version`, `url`, and `sha512`, and a fixed shape is simpler to check.
- **Keep the SHA-256 alone and accept a SHA-512 only from release manifests.** Rejected: the kind of checksum belongs to the check, not to one origin, and every source reads it the same way.
- **Run `agy install` as the recipe's install step.** Rejected: what it changes is lines in `~/.bashrc` and `~/.bash_profile`, which `install.creates` cannot name, so removing the app would leave them.

## Consequences

- The manifest says where the file is, so a manifest changed at its origin can point at any `https` address. The checksum beside it comes from the same file, so the check proves the download is the one the manifest names, no more. That is as much as ADR 0040's other sources prove, and no signature is checked yet.
- Every download is hashed twice, which costs little beside the download itself.
- A record written before this keeps only a SHA-256, so the first update of an app whose recipe moves to release manifests installs it again.
- `agy` updates itself in its folder under `~/.local/share/crowbaros/apps/`. The command never sees those updates, as it never sees Claude Code's.
