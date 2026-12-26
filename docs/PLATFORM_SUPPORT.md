# Platform support

Windows, Linux and macOS are equal targets (no platform assumptions outside `cfg` blocks). CI can build
and test on all three, but **since 2026-12-26 it runs on Windows only**, by the owner's instruction: Linux and
macOS are untested for everything merged since, until their workflows are started by hand. Nobody has recorded a check of the current app on a real Windows or macOS desktop.

| Platform | Release package (unsigned) | CI |
|---|---|---|
| Linux x86_64 (Debian/Ubuntu) | `.deb`, AppImage | by hand only (`ci`); the app is then also driven in a real window under Xvfb (`ui-evidence`) |
| Windows 10/11 x64 | setup program | every pull request and `main` (`windows`) |
| macOS Apple Silicon and Intel | `.dmg`, not notarized | by hand only (`ci`) |
| Linux x86_64 (Fedora, Arch, openSUSE) | AppImage, unverified there | none |
| Linux aarch64 | none; a source build is allowed with a warning | none, unverified |
| Windows ARM64 | none; the installer stops | none, not supported |

- **Release installers** are tested in CI with fake packages on each pull request that runs `ci`, and with
  the real packages when a release is built. These tests do not start the app.
- **Source installers** (`--source`) are code-reviewed only; no run on a real machine is recorded for the
  current version.
- Installing: [INSTALL.md](INSTALL.md). Build prerequisites: [DEVELOPMENT.md](DEVELOPMENT.md). What works:
  [STATUS.md](../STATUS.md).
