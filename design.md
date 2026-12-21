# Product Requirements & Technical Design Document: `relena-gridcraft`

| Metadata | Details |
| :--- | :--- |
| **Project Name** | **`relena-gridcraft`** *(Excel-Compatible Finance Workbench for GridCraft)* |
| **Companion Crate** | `relena-feed` (Multi-Vendor Market Data Layer) |
| **Status** | Draft / Architecture Baseline |
| **Target Host Engine** | `storytold/gridcraft` (Rust `edition = "2024"`, `rustc >= 1.95`) |
| **Supported Data Sources** | Bloomberg (`bbg`), LSEG / Refinitiv (`lseg`), Godel Terminal, Generic REST/WS (`custom`), CSV/Excel import, Synthetic (`mock`) |
| **Primary Targets** | Native Desktop (`macOS`, `Windows`, `Linux`) & Browser WebAssembly (`wasm32-unknown-unknown`) |
| **CI/CD Environment** | GitHub Actions (`ubuntu-latest` official runners, no proprietary vendor SDKs in CI) |

---

## 1. Executive Summary & Vision

**`relena-gridcraft`** is a spreadsheet-first, open desktop and browser workbench for finance teams that currently depend on complex Excel files. It combines GridCraft's spreadsheet engine with familiar Excel operations, direct `.xlsx` compatibility, and optional live or historical market data. A heavy Excel workbook should open and continue working with its existing formulas, including Bloomberg and Refinitiv functions, rather than requiring users to rebuild it from scratch.

The primary goal is to let analysts build, refresh, review, and share serious finance workbooks without requiring formula expertise in a proprietary application or a rewrite in a general-purpose programming language.

Inspired by *Relena Peacecraft* from *Mobile Suit Gundam Wing*, the product philosophy is peaceful interoperability: data, formulas, and workbooks should move between tools and data providers rather than trapping users in one ecosystem.

### Core User Principles

1. **Spreadsheet First:** Users can type formulas and edit cells exactly where they expect in a familiar grid.
2. **Drop-In Compatibility:** Existing vendor formulas continue to work where their provider data is available; users do not need to translate Bloomberg or Refinitiv formulas into a proprietary GridCraft API.
3. **Excel Familiarity:** Support familiar formulas, cell references, ranges, tables, sorting, filtering, conditional formatting, and workbook interactions.
4. **Excel Interoperability:** Preserve the worksheet model and import/export `.xlsx` workbooks where practical, including formulas and formatting that the engine can represent.
5. **Data Access Without Lock-In:** Normalize market and reference data across vendors so users can compare, fail over, and migrate providers.
6. **Visible Calculation Behavior:** Formula dependencies, refresh state, data requests, errors, and external provenance remain inspectable.

---

## 2. Target Users and Workflows

### 2.1 Primary Users

- Investment banking and corporate finance analysts maintaining models and reports.
- Portfolio operations and performance teams aggregating positions and returns.
- Treasury, accounting, FP&A, and risk reporting teams maintaining recurring spreadsheets.
- Excel power users who need multi-file transforms, live data, and repeatable refreshes.

### 2.2 Representative Workflows

- Import a `.xlsx` workbook, review unsupported formulas, and recalculate the supported parts.
- Open a workbook containing `SUMIFS`, `XLOOKUP`, Bloomberg `BDP`/`BDH`, and Refinitiv `RDP`/`RDH` formulas, then calculate and refresh it in place.
- Join transaction and market-data tables using `XLOOKUP`, `INDEX/MATCH`, or workbook table operations.
- Build a reusable KPI sheet with named ranges, tables, formula blocks, and conditional formatting.
- Pull live or historical data from Bloomberg or LSEG, refresh the workbook, and inspect stale or failed requests.
- Export a report to `.xlsx` or share it as a reviewable artifact.

---

## 3. Core Requirements

### 3.1 Functional Requirements

#### FR-1: Excel-Compatible Formula Coverage

Provide a prioritized, documented formula library. The first implementation tier should cover the operations used in finance workbooks:

- **Aggregation:** `SUM`, `SUMIF`, `SUMIFS`, `COUNT`, `COUNTA`, `COUNTIF`, `COUNTIFS`, `AVERAGE`, `AVERAGEIF`, `AVERAGEIFS`, `MIN`, `MAX`, `MINIFS`, `MAXIFS`
- **Logic:** `IF`, `IFS`, `AND`, `OR`, `NOT`, `IFERROR`, `IFNA`, `TRUE`, `FALSE`
- **Lookup and reference:** `XLOOKUP`, `VLOOKUP`, `HLOOKUP`, `INDEX`, `MATCH`, `XMATCH`, `CHOOSE`, `OFFSET`, `INDIRECT`
- **Text:** `TEXT`, `TEXTJOIN`, `CONCAT`, `CONCATENATE`, `LEFT`, `RIGHT`, `MID`, `LEN`, `TRIM`, `UPPER`, `LOWER`, `SUBSTITUTE`, `REPLACE`
- **Dates:** `DATE`, `TODAY`, `NOW`, `YEAR`, `MONTH`, `DAY`, `EOMONTH`, `EDATE`, `DATEDIF`, `YEARFRAC`, `WEEKDAY`, `WORKDAY`
- **Ranges and arrays:** `UNIQUE`, `FILTER`, `SORT`, `SORTBY`, `SEQUENCE`, `TRANSPOSE`, `ROWS`, `COLUMNS`
- **Table and workbook operations:** structured references, named ranges, sheet references, cross-sheet references, and direct cell ranges
- **Vendor market-data functions:** Preserve native Bloomberg syntax such as `=BDP(...)`, `=BDH(...)`, and `=BDS(...)`, and Refinitiv syntax such as `=RDP(...)` and `=RDH(...)`.

The implementation should publish formula support in a matrix and distinguish exact compatibility from approximate behavior.

#### FR-2: Excel Formula Editing and Discovery

- Preserve formulas when opening and saving supported `.xlsx` workbooks.
- Keep formula text editable directly in the formula bar and in cells.
- Provide a searchable formula reference organized by category and compatibility status.
- Display parameter names, plain-language descriptions, examples, and supported Excel behavior.
- Reuse selected ranges, table columns, and named ranges as function inputs.
- Support formula preview and dependency inspection without changing the workbook's stored formula.

#### FR-3: Data Transformation Actions

Provide visual actions that produce formulas or intermediate table steps:

- Import, append, join, filter, sort, group, aggregate, pivot, unpivot, deduplicate, and split.
- Create joins by exact match or configurable lookup key.
- Preview transformations on a bounded sample before applying them to the workbook.
- Surface row counts and errors at each step.
- Keep transformation steps inspectable and editable rather than hiding generated logic.

#### FR-4: Tables, Pivoting, and Reporting

- Support Excel-style tables with headers, totals, filters, and structured references.
- Support sorting and filtering in the grid.
- Provide pivot-style row, column, value, and filter fields.
- Support common value summaries: sum, count, average, minimum, maximum, and distinct count.
- Preserve table and pivot state across refreshes where possible.

#### FR-5: Workbook Interoperability

- Import `.xlsx` sheets, workbooks, formulas, styles, and supported cell types.
- Export `.xlsx` workbooks with formulas and formatting preserved where GridCraft and Excel representations match.
- Import and export CSV data with configurable delimiters and encodings.
- Report unsupported formulas and features with a visible, auditable import summary.
- Avoid silently replacing unsupported content.

#### FR-6: Reactive Formula Calculation

- Build a dependency graph for cells, ranges, tables, and external data.
- Recalculate invalidated downstream cells automatically.
- Recalculate in dependency order and prevent duplicate calculation work.
- Represent circular references as explicit errors.
- Display calculation status and the number of dirty or in-progress cells.

#### FR-7: Market and Reference Data

- Support canonical live and historical formulas: `=MKT(provider, symbol, field, [overrides])` and `=MKTH(provider, symbol, field, start, end, [overrides])`.
- Provide familiar vendor aliases:
  - Bloomberg: `=BDP(symbol, field, [overrides])`, `=BDH(...)`, `=BDS(...)`
  - LSEG / Refinitiv: `=RDP(symbol, field, [overrides])`, `=RDH(...)`
  - Godel Terminal: `=GDP(symbol, field, [credential_source])`, `=GDH(symbol, field, from, stop, [frequency], [credential_source])`
- Formula evaluation must never block on network or IPC I/O.
- Uncached requests should register a deduplicated subscription and return `#N/A` until data arrives.
- Deduplicate identical provider, symbol, field, and override requests.
- Support independent provider routing and a built-in mock provider for demos and CI.
- When a provider publishes a value, recalculate formulas so the updated result and its dependents appear without manual intervention.
- Expose connection and refresh status in formulas and in a visible workbook data panel.

#### FR-8: Data Provenance and Auditability

- Show provider, symbol, field, retrieval time, source status, and refresh method for external data.
- Allow users to compare values and histories from multiple providers.
- Track when a workbook was calculated and which source values participated in the result.
- Preserve formula text and source configuration in exported or shared workbooks.

#### FR-9: Collaboration and Sharing

- Support local native files and browser-hosted workbook sessions.
- Preserve formatting and formula intent for review and handoff.
- Provide a read-only review mode for reports.
- Export report-ready PDF or image representations in later phases.

### 3.2 Non-Functional Requirements

- **NFR-1 (WASM Purity):** Default compilation must use no proprietary vendor SDK or blocking OS socket dependencies and must compile to `wasm32-unknown-unknown`.
- **NFR-2 (Deterministic Core):** Calculation and formula parsing must be reproducible from the same inputs.
- **NFR-3 (Performance):** Formula results and data transform previews must remain responsive for typical finance sheets; large range operations must avoid blocking the UI thread.
- **NFR-4 (CI/CD):** Unit and end-to-end tests must run on standard GitHub-hosted runners using mock providers and local fixtures.
- **NFR-5 (Access and Security):** Keep source-side credentials outside formulas and in platform-native secure storage or explicit sidecar configuration.
- **NFR-6 (Upstream Maintainability):** Keep GridCraft integration isolated behind explicit extension points to minimize upstream rebasing changes.

---

## 4. System Architecture

### 4.1 Excel-to-GridCraft Flow

```text
┌─────────────────────────────────────────────────────────────────────┐
│                    relena-gridcraft Application                     │
│                                                                     │
│  ┌────────────────────┐       ┌──────────────────────────────────┐  │
│  │ Workbook Grid      │       │ Formula & Data Tooling           │  │
│  │ • typed formulas   │──────▶│ • formula reference              │  │
│  │ • ranges/tables    │       │ • workbook transformations       │  │
│  │ • formatting      │◀──────│ • dependency inspector           │  │
│  │ • validation      │       │ • import/export                    │  │
│  └────────────────────┘       └──────────────────┬───────────────┘  │
│                                                    │                 │
│                                 ┌──────────────────▼───────────────┐ │
│                                 │ Calculation and Workbook Core  │ │
│                                 │ • reactive DAG                 │ │
│                                 │ • formula engine               │ │
│                                 │ • range/table operations       │ │
│                                 │ • external data cache          │ │
│                                 └──────────────────┬───────────────┘ │
└────────────────────────────────────────────────────┼─────────────────┘
                                                     │
                              ┌──────────────────────┼───────────────────┐
                              ▼                      ▼                   ▼
                       Bloomberg Bridge       LSEG / Custom Bridge    Local Files
                       (out-of-process)        (out-of-process)       CSV / XLSX
```

### 4.2 Market Data Flow

- Workbook formulas submit normalized `SubscriptionKey` values containing provider, symbol, field, and overrides.
- A shared cache tracks the latest value and request state.
- A registry collapses duplicate subscriptions by provider.
- Each provider is assigned an in-process or external transport.
- Incoming values update the cache and invalidate dependent cells.
- Native and browser builds use transport adapters appropriate to their environment.

### 4.3 Repository Topology

1. **`relena-feed` (Vendor-Agnostic Data Crate):**
   - Defines provider IDs, subscription keys, cache state, transport traits, formulas, and built-in fixtures.
2. **`relena-adapters` (Optional Sidecars):**
   - Bridges Bloomberg, LSEG, and internal WebSocket APIs to the browser/native host without proprietary SDK coupling.
3. **`relena-gridcraft` (GridCraft Distribution):**
   - Wires formula registration and workbook tooling into the host engine.
   - Owns `.xlsx` interoperability, formula tooling, and product-specific UI.

---

## 5. Formula and UI Integration

### 5.1 Formula Registration

Formula extensions should follow GridCraft's existing `FnSpec` and argument conventions rather than introducing a separate runtime. The first coding step is to inspect `crates/functions/src/lib.rs` and the built-in `ADD2` function, then implement the smallest registration-compatible formula set.

### 5.2 Formula Reference

- Reference entries include category, description, parameter schemas, examples, and support status.
- Selecting a reference entry may insert an editable function template with placeholders.
- Range selection can populate placeholders while a formula is being authored.
- Recently used and workbook-local functions are promoted in search results.
- Unsupported or partially supported functions are clearly labeled.

### 5.3 Function Metadata

Each function should expose enough metadata for formula editing and the formula reference:

```text
name
category
description
argument schema
return shape
example
compatibility status
calculation volatility
external data dependencies
```

---

## 6. Crate Layout

```text
relena-gridcraft/
├── apps/
│   ├── gridcraft-desktop/
│   └── gridcraft-web/
├── crates/
│   ├── relena-feed/
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── model.rs
│   │       ├── cache.rs
│   │       ├── formulas/
│   │       │   ├── mod.rs
│   │       │   ├── canonical.rs
│   │       │   ├── bbg.rs
│   │       │   ├── lseg.rs
│   │       │   └── telemetry.rs
│   │       └── transport/
│   │           ├── mod.rs
│   │           ├── mock.rs
│   │           └── bridge.rs
│   └── workbook-tools/
│       ├── xlsx/
│       ├── formulas/
│       ├── pivot/
│       └── transform/
└── relena-adapters/
    ├── bbg_bridge.py
    └── lseg_bridge.py
```

---

## 7. Delivery Plan

### Phase 1: Host and Formula Foundation

1. Inspect GridCraft's formula registration and workbook APIs.
2. Register a small baseline set: arithmetic, `IF`, `SUM`, `AVERAGE`, `VLOOKUP`, `XLOOKUP`, `SUMIFS`, and `COUNTIFS`.
3. Verify range, table, and cross-sheet references.
4. Add formula metadata needed by the reference and formula editor.

### Phase 2: Formula and Workbook Transformation Tools

1. Build the searchable formula reference.
2. Add formula-template insertion and parameter editing.
3. Add range selection and formula preview.
4. Add basic filter, sort, deduplicate, join, and aggregation actions.

### Phase 3: Workbook Interoperability

1. Add `.xlsx` import/export for the implemented formula and formatting subset.
2. Add unsupported-feature reporting.
3. Add CSV import/export and append workflows.
4. Add named ranges and table preservation.

### Phase 4: Data Connectivity

1. Implement `relena-feed`, cache, subscription registry, and mock provider.
2. Add `MKT`, `MKTH`, Bloomberg aliases, and LSEG aliases.
3. Implement provider sidecars and refresh controls.
4. Add provenance and data-status views.

The initial `BDP` increment uses an asynchronous request queue, an in-memory response cache, and an opt-in mock provider (`RELENA_PROVIDER=mock`). Provider responses request a workbook recalculation. Live Bloomberg requests use the loopback sidecar described below; mock values are test data, not market quotes.

To run the desktop build with the mock provider, use `RELENA_PROVIDER=mock RELENA_MOCK_VALUE=123.45 cargo run --release -p gridcraft -- /path/to/workbook.xlsx` from the generated `vendor/gridcraft` directory. Every unresolved BDP request receives the configured mock number; without mock mode, unresolved requests remain `#N/A`.

#### Bloomberg native adapter

The native C++ helper uses Bloomberg's supported BLPAPI SDK and `//blp/refdata`; GridCraft starts it automatically when a workbook first queues a Bloomberg request. The helper binds to loopback on a dynamically assigned port and exits when GridCraft closes. The application distribution places `relena-bloomberg-sidecar.exe` and the unmodified `blpapi3_64.dll` beside `GridCraft.exe`; the CMake install step also installs the SDK license notices. No Python installation at runtime or separate manual sidecar launch is required.

Build the helper with a Bloomberg C++ SDK downloaded from the [official API Library page](https://professional.bloomberg.com/support/api-library/). Point `BLPAPI_ROOT` at the extracted SDK directory. The SDK's `License.txt` permits redistribution of copies with its notices included; CMake installs the Bloomberg and bundled third-party notices. On Windows, install the resulting helper, `blpapi3_64.dll`, and `licenses/` into the same release directory as `GridCraft.exe`:

```sh
./scripts/build-fork.sh
(cd vendor/gridcraft && cargo build --release -p gridcraft)
cmake -S sidecar -B vendor/gridcraft/target/bloomberg-sidecar \
  -DBLPAPI_ROOT="C:/path/to/blpapi_cpp_3.26.11.1"
cmake --build vendor/gridcraft/target/bloomberg-sidecar --config Release
cmake --install vendor/gridcraft/target/bloomberg-sidecar \
  --prefix vendor/gridcraft/target/release
```

For development, set `RELENA_BLOOMBERG_SIDECAR` to the helper's path if it is not beside the GridCraft executable. `RELENA_SIDECAR_ADDR` can point at an already-running compatible loopback helper instead. Bloomberg API access, entitlements, network access, and authentication remain the operator's responsibility; B-PIPE settings can be provided through `RELENA_BPIPE_HOST`, `RELENA_BPIPE_PORT`, `RELENA_BPIPE_AUTH_OPTIONS`, and, where required, `RELENA_BPIPE_TLS_CLIENT_CREDENTIALS`, `RELENA_BPIPE_TLS_CLIENT_CREDENTIALS_PASSWORD`, and `RELENA_BPIPE_TLS_TRUST_MATERIAL`. Do not commit credentials or put them in workbook formulas.

Bloomberg's API Library page states that its Linux and macOS ARM API libraries cannot connect Bloomberg Professional Terminal users through Desktop API; those builds are for Server API/B-PIPE. Use B-PIPE on macOS ARM. On a supported Windows Terminal setup, existing `=BDP(symbol, field, ...)` formulas default to Desktop API. Set `RELENA_BLOOMBERG_SOURCE=bpipe` to change that default, or use `=RELENA_BDP(source, symbol, field, ...)` to select `"desktop"` or `"bpipe"` per formula (the source may be a cell reference). Both sources keep independent cache keys. Bloomberg is the default provider; `RELENA_PROVIDER=mock` remains available for test data.

#### Godel Terminal formulas

The desktop overlay provides asynchronous `GDP` and `GDH` formulas backed by Godel's `POST /v1-beta/panels` endpoint:

```text
=GDP("AAPL:US", "PRICE")
=GDP(A2, B2, "keychain")
=GDH("AAPL:US", "PRICE", DATE(2025,1,1), DATE(2025,2,1), "1D", "file")
=GDH("AAPL:US", "PRICE", DATE(2025,1,1), DATE(2025,2,1), "file")
```

`GDP` returns the latest value. `GDH` returns a two-column spilled table (`Date`, then the requested field); dates are ISO-8601 UTC text, and the `stop` date is exclusive. Historical requests default to `1D`. When omitting frequency, the credential source can be supplied as the fifth argument as shown above. Godel's `1S`, `1M` (one minute), and `1H` frequencies require its Intraday Price History add-on.

The optional credential source is a non-secret selector: `"auto"`, `"keychain"`, `"file"`, or `"environment"`. Auto tries the OS keychain, `.secrets/godel-terminal-api-key` (or `GODEL_API_KEY_FILE`), then `GODEL_API_KEY`. The **Godel** ribbon tab provides the API-key dialog and a per-sheet **Refresh This Sheet** action. GDP refresh defaults to every minute; use the presets or enter a custom interval in seconds, or choose Manual. The setting is stored as hidden sheet-scoped workbook metadata, not in the formula signature. Automatic refresh waits for outstanding latest-value requests on that sheet to finish before starting another cycle. `GDH` history remains cached until manually refreshed. No API key is placed in a formula or workbook. Requests are paced to stay within Godel's published 60-requests-per-minute limit, so sheets with many GDP formulas may refresh more slowly than their selected interval. HTTP failures are logged and surfaced as cell errors. Historical responses that require Godel cursor paging currently return an error; narrow the date range.

This adapter is currently native-desktop only; it has not been tested against a live Godel account. The formula queue, response decoding, and request-body construction have offline tests. Do not send a Godel key to a browser build: a hosted GridCraft deployment needs a server-side credential/proxy design instead.

### Phase 5: Reporting and Repeatable Workflows

1. Add pivot-style summaries and conditional formatting.
2. Add refresh-all and recalculation status controls.
3. Add workbook snapshots and review/export flows.
4. Add templates for recurring finance reporting patterns.

---

## 8. Success Measures

- Users can import a representative Excel workbook and identify exactly what is and is not supported.
- Common lookup and aggregation formulas recalculate with correct Excel-compatible behavior.
- Existing Excel formulas open and remain editable in place.
- External data refresh updates all dependent cells without blocking the interface.
- New provider adapters require no changes to the core formula engine.
- Native and WASM builds use the same formula and workbook APIs.
