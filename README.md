<div align="center">
  <img src="assets/relena-peacecraft.jpeg" alt="relena-gridcraft banner" width="100%" style="border-radius: 8px;" />

  # `relena-gridcraft`
  **Market Data Vendor Overlay for GridCraft (https://github.com/storytold/gridcraft)**

  [![CI Status](https://shields.io<your-username>/relena-gridcraft/build-relena.yml?label=CI%2FCD&style=flat-square)](#)
  [![Rust](https://shields.io)](#)
  [![Target](https://shields.io)](#)
</div>

## Run Locally

cd /Users/andrewsanderson/Documents/dev/relena-gridcraft && ./scripts/build-fork.sh && cd vendor/gridcraft && cargo run --release -p gridcraft

## Desktop Installers

The **Relena test suite** workflow runs on every branch push and on pull requests targeting
`master`. Configure `Relena overlay tests` as a required status check in the `master` branch
protection rules so failing tests block merges. GitHub currently defaults this repository to
`main`; change the default branch in repository settings if PRs should target `master` by default.

Every push to `master` builds a macOS universal `.dmg` and Windows x64 `.msi` with the Relena
overlay, then creates a GitHub Release only after both installers succeed. Tags use strict
SemVer-compatible CalVer `YY.M.N`: the month is unpadded and the micro number starts at `0` and
increments for each release that month (for example, `26.12.0`, then `26.12.1`). The workflow pins
the upstream GridCraft snapshot currently validated with the overlay; the upstream `v0.20.0`
release predates changes required by the overlay. The same CalVer is embedded in the installers.

These initial packages are not developer-signed. macOS uses ad-hoc signing without notarization;
Windows installers are unsigned, so Gatekeeper or SmartScreen may show security warnings. Signed,
notarized packages require Apple Developer ID and Windows code-signing credentials.