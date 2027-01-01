# Releasing AssCode

The AUR recipe pins a reviewed GitHub commit and the SHA-256 of its downloaded tarball. GitHub binary releases use separate SHA-256 files and GitHub Actions keyless provenance. Neither workflow requires a personal OpenPGP signing key. Publishing to AUR still requires the maintainer's AUR account and SSH authentication. Source verification works without that login.

A checksum detects an unexpected change to the downloaded bytes. It does not identify the author or protect against someone replacing both the recipe and the checksum. Review changes to the repository, recipe and release workflow. Protect the release branch, tags and publishing accounts.

## One release number

Set `version` in the root `Cargo.toml` to the complete public number `X.Y.Z-N`. All binaries inherit it.
For an app change, bump `X.Y.Z` and reset `N` to 1. Only bump `N` alone for packaging fixes.
Refresh `Cargo.lock`, write `packaging/release-notes/vX.Y.Z-N.md`, and run the workspace checks.
For example, `1.0.8-1` is the title bar version, CLI version, GitHub release number and Arch package version.

## AUR source preflight

From the repository root run `scripts/aur-publish.sh --check`. It checks `.SRCINFO`, the full commit and download URL, the SHA-256 pin, makepkg verification and the version inside the archive. It exits before the AUR authentication or upload steps.

To select a new source revision, start with an already pushed, reviewed commit. Keep the subsequent packaging change separate. A commit cannot contain the hash of its own archive.

The desktop uses the system GTK theme. Check the package for obsolete renderer dependencies.

```bash
revision=$(git rev-parse --verify 'HEAD^{commit}')
archive="asscode-$revision.tar.gz"
curl --fail --location --output "$archive" "https://codeload.github.com/TheAssFoundation/asscode/tar.gz/$revision"
sha256sum "$archive"
```

Compare the extracted contents with `git archive` of the reviewed commit in separate temporary directories. GitHub can regenerate compressed archives. Investigate mismatches before changing a pin. Update `_commit` and `sha256sums` in `packaging/aur/PKGBUILD`. Split the full version at the dash into `pkgver=X.Y.Z` and `pkgrel=N`. Regenerate metadata and test the package in a clean Arch environment.

```bash
(cd packaging/aur && makepkg --printsrcinfo > .SRCINFO)
scripts/aur-publish.sh --check
(cd packaging/aur && makepkg --cleanbuild --check)
```

Keep package tests enabled. The mock Ollama test needs permission to bind an ephemeral loopback port. Test installation, upgrade, qualification, desktop launch, the user service, widget and removal on a disposable system. Verify the window title and both binaries' `--version` against `<pkgver>-<pkgrel>`. Commit and push the tested packaging pin.

After owner acceptance, publish and verify the GitHub release below, then run `scripts/aur-publish.sh` with **no arguments**. This repeats source verification and uses `gh` to confirm the latest public GitHub release tag and name match the full package version before uploading to the AUR. It does not run the package or install tests for you.

### Finish an approved release from Arch

There is no CI workflow (Arch-only scope), so run its checks on the Arch machine first: `cargo fmt --all --check`,
`cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace`, the Python suites in
`tests/`, `usage-meter/tests` and `unreal-guard/tests`, and the window tests (`cargo test -p asscode-app -- --ignored`, one
at a time on a private display).

After those and the package tests pass, use a clean checkout of the approved packaging
commit with its parent present. Run `scripts/finish-release.sh FULL_PACKAGING_COMMIT_SHA`
with your signed-in GitHub CLI and your usual AUR key. This publishes to both repositories.
The script checks the source pin, creates the tag if absent, waits for the release workflow,
verifies the checksum and GitHub provenance against that commit, then runs the AUR publisher.
You can repeat it with the same commit. It stops if the tag disagrees or the AUR has other changes.

## Optional Vulkan cross-check

Run `scripts/aur-publish.sh --check-gpu` on a Linux x86_64 machine with a hardware Vulkan compute device, Python 3.10+, `g++`, Vulkan headers and loader, `glslc` and `spirv-val`. It performs the standard source checks first. It compiles the local helper and shader in a temporary directory, then compares the Vulkan SHA-256 result for each regular file, the complete compressed archive and boundary vectors with Python's `hashlib.sha256`. A missing GPU, unsupported input, short result or mismatch fails the optional command. It never publishes.

One invocation processes one message. SHA-256 chains blocks within each message, so large individual files limit parallelism. The optional verifier caps messages at 2 MiB minus 9 bytes, total uncompressed file data at 48 MiB and the batch at 8192 entries including test vectors and the archive. It reads regular files directly from the verified archive in memory. The checksum helper and `spirv-val` are independent of the desktop renderer.

## GitHub releases

Push `vX.Y.Z-N` on the reviewed commit containing the matching AUR pin. The workflow checks the tag, workspace, AUR metadata, both binaries and tarball checksum. It requests a keyless GitHub Actions attestation and publishes the stable release as **Latest**. The dash denotes the Arch revision here.

After downloading the binary tarball and matching checksum, run `sha256sum --check --strict asscode-*.tar.gz.sha256` and `gh attestation verify asscode-*.tar.gz --repo TheAssFoundation/asscode` before installation. The README covers older releases from before the account rename.
