<div align="center">
  <img src="assets/relena-peacecraft.jpeg" alt="Relena GridCraft" width="100%" />
</div>

# Relena GridCraft

**A finance-focused market-data overlay for [GridCraft](https://github.com/storytold/gridcraft).**

[![Relena tests](https://github.com/ads91/relena-gridcraft/actions/workflows/relena-tests.yml/badge.svg?branch=master)](https://github.com/ads91/relena-gridcraft/actions/workflows/relena-tests.yml)
[![Rust 1.95+](https://img.shields.io/badge/Rust-1.95%2B-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Desktop targets](https://img.shields.io/badge/Targets-macOS%20universal%20%7C%20Windows%20x64-blue)](https://github.com/ads91/relena-gridcraft/releases)

Relena GridCraft applies provider functions and desktop controls to the upstream GridCraft
spreadsheet app. The goal is to make finance workbooks more useful outside Excel while preserving
familiar spreadsheet workflows. Provider support is being developed incrementally; it does not yet
cover every function or service offered by commercial add-ins.

## Market-data functions

### Godel Terminal

The native desktop app supports:

```text
=GDP("AAPL:US", "PRICE")
=GDH("AAPL:US", "PRICE", DATE(2025,1,1), DATE(2025,2,1), "1D")
```

`GDP` returns the latest value. Its automatic refresh defaults to once per minute and can be
changed per sheet in the **Godel** ribbon. `GDH` returns a spilled `Date` and value table; its stop
date is exclusive and its default frequency is daily.

Add the API key from the **Godel** ribbon. It is stored in the operating system's keychain, not in
the workbook or formula. Requests are serialized with a short interval between calls, so a sheet
with many `GDP` formulas may take longer to refresh. These provider functions currently work in
the native desktop app, not the browser build.

### Bloomberg

The `BDP` formula adapter can communicate with a native Bloomberg sidecar. The sidecar and
Bloomberg API SDK are not included in the standard desktop installers, and live use requires a
supported Bloomberg environment and entitlements.

## Build and test locally

Requirements: Git and Rust 1.95 or later.

From the repository root:

```sh
./scripts/build-fork.sh
cd vendor/gridcraft
cargo run --release -p gridcraft
```

The build script creates the ignored `vendor/gridcraft` checkout if needed, applies the Relena
overlay, and runs the focused Relena tests. Set `GRIDCRAFT_REF` to choose the upstream ref when
creating a fresh vendor checkout; the automated workflows currently pin `v0.20.0`. If
`vendor/gridcraft` already exists, the script reuses that checkout without changing its ref.

To run the focused tests again after applying the overlay:

```sh
cd vendor/gridcraft
cargo test -p gridcraft-functions relena
```

## CI and releases

The **Relena test suite** workflow runs on branch pushes and pull requests targeting `master`.
Require the `Relena overlay tests` check in the `master` branch protection rules to block merges
when tests fail.

Each push to `master` builds a macOS universal DMG and a Windows x64 MSI. A GitHub Release is
created only after both builds succeed. Release tags use SemVer-compatible CalVer `YY.M.N`, with
the micro number starting at `0` each month (for example, `26.12.0`, then `26.12.1`). See
[GitHub Releases](https://github.com/ads91/relena-gridcraft/releases).

The installers are not developer-signed: macOS uses ad-hoc signing without notarization, and the
Windows MSI is unsigned. Gatekeeper or SmartScreen may therefore show security warnings. The
repository currently defaults to `main`; change the default branch in GitHub settings if new PRs
should target `master` by default.
