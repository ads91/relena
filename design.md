# Product Requirements & Technical Design Document: `relena-gridcraft`

| Metadata | Details |
| :--- | :--- |
| **Project Name** | **`relena-gridcraft`** *(Multi-Vendor Market Data & Quant Extension for GridCraft)* |
| **Companion Crates** | `relena-feed` (Multi-Vendor Telemetry Layer), `relena-quant` (Pricing & Curve Engine) |
| **Status** | Draft / Architecture Baseline |
| **Target Host Engine** | `storytold/gridcraft` (Rust `edition = "2024"`, `rustc >= 1.95`) |
| **Supported Vendors** | Bloomberg (`bbg`), LSEG / Refinitiv (`lseg`), Generic REST/WS (`custom`), Synthetic (`mock`) |
| **Primary Targets** | Native Desktop (`macOS`, `Windows`, `Linux`) & Browser WebAssembly (`wasm32-unknown-unknown`) |
| **CI/CD Environment** | GitHub Actions (`ubuntu-latest` official runners, zero proprietary vendor SDKs in CI) |

---

## 1. Executive Summary & Vision

**`relena-gridcraft`** is a custom distribution of **GridCraft** paired with **`relena-feed`**—a vendor-agnostic, pure-Rust market data extension crate. Inspired by *Relena Peacecraft* from *Mobile Suit Gundam Wing*, its core design philosophy is **peaceful interoperability across rival terminal ecosystems**, unifying Bloomberg, LSEG/Refinitiv, and internal bank feeds inside a single deterministic spreadsheet engine.

### Core Architectural Principles

1. **Vendor-Neutral Core (`ProviderId` Routing):** Every market data request normalizes into `(ProviderId, Symbol, Field, Overrides)`. Onboarding a new terminal vendor requires writing only a lightweight external sidecar adapter—zero changes to GridCraft's core formula engine.
2. **Dual Formula Ergonomics:**
   * **Vendor-Familiar Aliases:** Traders keep their muscle memory (`=BDP()`, `=BDH()`, `=BDS()` for Bloomberg; `=RDP()`, `=RDH()` for LSEG/Refinitiv).
   * **Unified Canonical Formula:** Quants and cross-asset sheets use `=MKT(provider, symbol, field)` (e.g., `=MKT("bbg", "USSW10 Curncy", "PX_LAST")` alongside `=MKT("lseg", "US10YT=RR", "YIELD")`) to cross-check or fail over across vendors in adjacent cells.
3. **Zero C++ SDK Coupling in CI/WASM:** All proprietary vendor libraries (`blpapi`, LSEG Workspace SDKs) live outside the Rust binary in thin sidecars or WebSocket relays, ensuring `relena-gridcraft` compiles cleanly on free GitHub Actions `ubuntu-latest` runners and in browser WASM.

---

## 2. Core Requirements

### 2.1 Functional Requirements

* **FR-1 (Unified & Vendor-Specific Formulas):**
  * Canonical live & historical formulas: `=MKT(provider, symbol, field, [overrides])` and `=MKTH(provider, symbol, field, start, end, [overrides])`.
  * Drop-in vendor sugar aliases that delegate directly to `MKT`/`MKTH`:
    * **Bloomberg:** `=BDP(symbol, field, [overrides])`, `=BDH(...)`, `=BDS(...)` -> routes to `provider = "bbg"`.
    * **LSEG / Refinitiv:** `=RDP(symbol, field, [overrides])`, `=RDH(...)` -> routes to `provider = "lseg"`.
* **FR-2 (Non-Blocking Cache Lookups):** Formula evaluation never blocks on network or IPC I/O. Uncached keys register an asynchronous subscription and immediately return `#N/A Requesting...`.
* **FR-3 (Per-Provider Subscription Deduplication):** Duplicate `(provider, symbol, field)` requests across any number of tabs collapse into a single upstream subscription per provider.
* **FR-4 (Reactive DAG Invalidation):** Incoming ticks update the shared cache and mark dependent spreadsheet cells dirty so downstream yield curves and pricing models recalculate automatically.
* **FR-5 (Per-Provider Transport Routing):** Support independent routing per provider at runtime (e.g., `bbg` routed to a local Terminal sidecar on `localhost:8194`, `lseg` routed to an internal WebSocket gateway, and `mock` active for unconfigured vendors).
* **FR-6 (Telemetry & Audit Formulas):** Expose `=RELENA_STATUS([provider])` (connection state, active subscription count, tick rate, latency) and `=RELENA_VERSION()` (Git commit hash of the compiled engine).

### 2.2 Non-Functional Requirements

* **NFR-1 (Layer 1 & WASM Purity):** Default compilation has zero C/C++ FFI or blocking OS socket dependencies, passing `cargo xtask layers` and compiling cleanly to `wasm32-unknown-unknown`.
* **NFR-2 (Free GitHub Actions CI/CD):** Full unit and end-to-end streaming integration tests run on standard `ubuntu-latest` runners using the built-in `mock` provider and containerized protocol emulators.
* **NFR-3 (Minimal Upstream Diff):** Integrates into the forked `relena-gridcraft` repo via <= 3 touched files to keep upstream rebasing against `storytold/gridcraft` trivial.

---

## 3. System Architecture

### 3.1 Multi-Vendor Telemetry Flow

```text
┌─────────────────────────────────────────────────────────────────────────┐
│                  relena-gridcraft Process (Native or WASM)              │
│                                                                         │
│  ┌──────────────────────────┐       ┌────────────────────────────────┐  │
│  │  Worksheet Cells (Layer 2)│       │    relena-feed (Layer 1)       │  │
│  │  =BDP("EURUSD Curncy",   │──────▶│   • Vendor Aliases (BDP, RDP)  │  │
│  │       "PX_LAST")         │       │   • Canonical =MKT() / =MKTH() │  │
│  │  =RDP("EUR=", "BID")     │◀──────│   • TelemetryCache (RwLock)    │  │
│  │  =BUILD_CURVE(B2:B20)    │       │   • SubscriptionRegistry       │  │
│  └──────────────────────────┘       └───────────────▲────────────────┘  │
│                                                     │                   │
└─────────────────────────────────────────────────────┼───────────────────┘
                                                      │ Control Channel /
                                                      │ In-Process Bus
           ┌──────────────────────────────────────────┼───────────────┐
           ▼                                          ▼               ▼
┌─────────────────────┐                ┌─────────────────────┐ ┌──────────────┐
│  Bloomberg Adapter  │                │    LSEG Adapter     │ │ Mock Engine  │
│  • blpapi Desktop   │                │  • Workspace / RFA  │ │ (Built-in    │
│  • B-PIPE / SAPI    │                │  • Elektron / RTO   │ │  GBM Ticks)  │
│  • blpapi-emu (CI)  │                │  • Internal WS GW   │ │              │
└─────────────────────┘                └─────────────────────┘ └──────────────┘
```

### 3.2 Repository Topology

1. **`relena-feed` (Vendor-Agnostic Market Data Crate):**
   * Implements `SubscriptionKey { provider, symbol, field, overrides }`, `TelemetryCache`, `SubscriptionRegistry`, canonical `=MKT()`/`=MKTH()` functions, vendor sugar wrappers (`=BDP()`, `=RDP()`), and the built-in `mock` simulator.
2. **`relena-quant` (Proprietary / Personal Pricing Library):**
   * Pure-Rust curve construction (`Arc<YieldCurve>` content-addressed handles), analytic pricers, and Rayon Monte Carlo/PDE solvers.
3. **`relena-adapters` (Optional Sidecar Bridges):**
   * Lightweight Python/Rust worker scripts (`bbg_bridge.py`, `lseg_bridge.py`) that subscribe to `relena-feed`'s active subscriptions over TCP/WebSocket and stream ticks back into the cache.
4. **`relena-gridcraft` (Fork of `storytold/gridcraft`):**
   * Wires `relena-feed` and `relena-quant` into `crates/functions` and hosts the GitHub Actions CI/CD pipeline.

---

## 4. Crate Layout (`relena-feed`)

```text
relena-feed/
├── Cargo.toml
└── src/
    ├── lib.rs                  # Public entry: register_relena_functions(), TelemetryStore
    ├── model.rs                # ProviderId ("bbg", "lseg", "mock"), SubscriptionKey, TickValue
    ├── cache.rs                # Thread-safe TelemetryCache + per-provider SubscriptionRegistry
    ├── formulas/
    │   ├── mod.rs
    │   ├── canonical.rs        # =MKT(provider, symbol, field), =MKTH(...)
    │   ├── bbg.rs              # =BDP(), =BDH(), =BDS() -> delegates to canonical("bbg", ...)
    │   ├── lseg.rs             # =RDP(), =RDH() -> delegates to canonical("lseg", ...)
    │   └── telemetry.rs        # =RELENA_STATUS(), =RELENA_VERSION()
    └── transport/
        ├── mod.rs              # FeedTransport trait
        ├── mock.rs             # Built-in multi-asset GBM tick generator (default feature)
        └── bridge.rs           # Control-channel & WebSocket ingestion protocol
```

---

## 5. GitHub Actions CI/CD Pipeline (`ubuntu-latest`)

1. **Architectural & Lint Check:** `cargo xtask layers` + `cargo clippy --workspace --all-targets -- -D warnings`.
2. **Multi-Vendor Unit Suite:** `cargo test -p relena-feed` — verifies that `=BDP()`, `=RDP()`, and `=MKT()` normalize cleanly into `SubscriptionKey`, deduplicate per provider, and transition smoothly from `#N/A Requesting...` to live float/matrix values.
3. **Headless Streaming E2E Test:** Runs `gridcraft-cli` in `mock` mode with a multi-vendor test sheet (`=BDP(...)` + `=RDP(...)` feeding a spread calculation cell `=B2-B3`), verifying reactive recalculation.
4. **Release Artifact Builds:**
   * **WASM Web Bundle:** `trunk build --release` (`apps/gridcraft-web`) -> static web artifact.
   * **Desktop Binaries:** Native Linux (`ubuntu-latest`) and Windows (`windows-latest` on release tags).

---

## 6. Next Action: Phase 1 Kickoff

To begin coding **`relena-feed`** against your local `gridcraft` clone on your Mac Mini, our immediate first step is inspecting `crates/functions/src/lib.rs` (and the built-in `ADD2` function) so our `FnSpec` registration matches GridCraft's exact Rust types.
