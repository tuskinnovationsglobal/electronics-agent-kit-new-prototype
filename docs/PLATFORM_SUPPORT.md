# Platform support

Windows, Linux and macOS are equal targets (no platform assumptions outside `cfg` blocks). CI builds and
tests on all three. Nobody has recorded a check of the current app on a real Windows or macOS desktop.

| Platform | Release package (unsigned) | CI |
|---|---|---|
| Linux x86_64 (Debian/Ubuntu) | `.deb`, AppImage | every pull request; the app is also driven in a real window under Xvfb |
| Windows 10/11 x64 | setup program | every pull request |
| macOS Apple Silicon and Intel | `.dmg`, not notarized | every commit on `main` |
| Linux x86_64 (Fedora, Arch, openSUSE) | AppImage, unverified there | none |
| Linux aarch64 | none; a source build is allowed with a warning | none, unverified |
| Windows ARM64 | none; the installer stops | none, not supported |

- **Release installers** are tested in CI with fake packages on each pull request that runs `ci`, and with
  the real packages when a release is built. These tests do not start the app.
- **Source installers** (`--source`) are code-reviewed only; no run on a real machine is recorded for the
  current version.
- Installing: [INSTALL.md](INSTALL.md). Build prerequisites: [DEVELOPMENT.md](DEVELOPMENT.md). What works:
  [STATUS.md](../STATUS.md).
