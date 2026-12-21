#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
vendor_dir="${GRIDCRAFT_DIR:-${repo_root}/vendor/gridcraft}"
gridcraft_ref="${GRIDCRAFT_REF:-main}"

if [[ ! -d "${vendor_dir}/.git" ]]; then
  mkdir -p "$(dirname "${vendor_dir}")"
  git clone --depth 1 --branch "${gridcraft_ref}" \
    https://github.com/storytold/gridcraft.git "${vendor_dir}"
fi

cp "${repo_root}/crates/relena-feed/src/lib.rs" \
  "${vendor_dir}/crates/functions/src/relena.rs"
mkdir -p "${vendor_dir}/crates/functions/src/relena"
cp "${repo_root}/crates/relena-feed/src/godel.rs" \
  "${vendor_dir}/crates/functions/src/relena/godel.rs"
cp "${repo_root}/apps/gridcraft/src/godel.rs" \
  "${vendor_dir}/apps/gridcraft/src/godel.rs"
cp "${repo_root}/apps/gridcraft/src/godel_ribbon.rs" \
  "${vendor_dir}/crates/ui-egui/src/ribbon/relena_godel.rs"

export VENDOR_DIR="${vendor_dir}"
python3 - <<'PY'
from pathlib import Path
import os
import re

root = Path(os.environ["VENDOR_DIR"])
release_version = os.environ.get("GRIDCRAFT_VERSION")
if release_version:
    if not re.fullmatch(r"\d{2}\.(?:[1-9]|1[0-2])\.(?:0|[1-9]\d*)", release_version):
        raise SystemExit("GRIDCRAFT_VERSION must be a SemVer-compatible YY.M.N version")
    manifest = root / "Cargo.toml"
    text = manifest.read_text()
    start = text.find("[workspace.package]")
    end = text.find("\n[", start + 1)
    if start < 0:
        raise SystemExit("Could not locate GridCraft workspace package metadata")
    if end < 0:
        end = len(text)
    section = text[start:end]
    section, replacements = re.subn(
        r'(?m)^version\s*=\s*"[^"]+"$',
        f'version = "{release_version}"',
        section,
        count=1,
    )
    if replacements != 1:
        raise SystemExit("Could not update GridCraft workspace version")
    manifest.write_text(text[:start] + section + text[end:])

lib = root / "crates/functions/src/lib.rs"
text = lib.read_text()

if 'pub mod relena;' not in text:
    anchor = "pub(crate) mod math;\n"
    if anchor not in text:
        raise SystemExit("Could not locate GridCraft function module insertion point")
    text = text.replace(anchor, anchor + "pub mod relena;\n", 1)

needle = "            database::specs(),\n"
replacement = "            database::specs(),\n            relena::specs(),\n"
if "            relena::specs(),\n" not in text:
    if needle not in text:
        raise SystemExit("Could not locate GridCraft formula registry insertion point")
    text = text.replace(needle, replacement, 1)
lib.write_text(text)

relena = root / "crates/functions/src/relena.rs"
text = relena.read_text()
text = text.replace(
    "use gridcraft_functions::{Arg, Category, Ctx, FnSpec};",
    "use crate::{Arg, Ctx, FnSpec, Category};",
)
text = text.replace("gridcraft_functions::Category::AddIn", "Category::AddIn")
if "use gridcraft_functions::" in text or "gridcraft_functions::Category" in text:
    raise SystemExit("Could not adapt Relena imports to GridCraft's in-crate API")
relena.write_text(text)

functions_manifest = root / "crates/functions/Cargo.toml"
text = functions_manifest.read_text()
serde_json_dependency = "serde_json = { workspace = true }\n"
if serde_json_dependency not in text:
    anchor = "regex = { workspace = true }\n"
    if anchor not in text:
        raise SystemExit("Could not locate GridCraft functions dependency insertion point")
    text = text.replace(anchor, anchor + serde_json_dependency, 1)
functions_manifest.write_text(text)

functions_lib = root / "crates/functions/src/lib.rs"
text = functions_lib.read_text()
sheet_uid_method = "    fn sheet_uid(&self) -> Option<u64> { None }\n"
if sheet_uid_method not in text:
    anchor = "    fn date_system(&self) -> DateSystem;\n"
    if anchor not in text:
        raise SystemExit("Could not locate formula context identity insertion point")
    text = text.replace(
        anchor,
        anchor + "    /// Runtime identity of the sheet evaluating this formula, when available.\n" + sheet_uid_method,
        1,
    )
functions_lib.write_text(text)

calc_eval = root / "crates/calc/src/eval.rs"
text = calc_eval.read_text()
sheet_uid_impl = """    fn sheet_uid(&self) -> Option<u64> {
        self.ev.host.workbook().sheet(self.ev.sheet).map(|sheet| sheet.uid.get())
    }
"""
if sheet_uid_impl not in text:
    anchor = "impl Ctx for FnCtx<'_, '_> {\n"
    if anchor not in text:
        raise SystemExit("Could not locate formula evaluator context implementation")
    text = text.replace(anchor, anchor + sheet_uid_impl, 1)
calc_eval.write_text(text)

app_manifest = root / "apps/gridcraft/Cargo.toml"
text = app_manifest.read_text()
dependency = "gridcraft-functions = { workspace = true }\n"
anchor = "gridcraft-engine = { workspace = true }\n"
if dependency not in text:
    if anchor not in text:
        raise SystemExit("Could not locate desktop function dependency insertion point")
    text = text.replace(anchor, anchor + dependency, 1)
if "gridcraft-core = { workspace = true }\n" not in text:
    if dependency not in text:
        raise SystemExit("Could not locate desktop core dependency insertion point")
    text = text.replace(dependency, dependency + "gridcraft-core = { workspace = true }\n", 1)
native_anchor = "gridcraft-mcp = { workspace = true }\n"
native_dependencies = """reqwest = { version = "0.13", default-features = false, features = ["blocking", "json", "rustls"] }
"""
if "reqwest = { version = \"0.13\"" not in text:
    if native_anchor not in text:
        raise SystemExit("Could not locate native desktop dependency insertion point")
    text = text.replace(native_anchor, native_anchor + native_dependencies, 1)
platform_dependencies = {
    "[target.'cfg(target_os = \"macos\")'.dependencies]\n": 'keyring = { version = "3.6.3", default-features = false, features = ["apple-native"] }\n',
    "[target.'cfg(target_os = \"windows\")'.dependencies]\n": 'keyring = { version = "3.6.3", default-features = false, features = ["windows-native"] }\n',
    "[target.'cfg(target_os = \"linux\")'.dependencies]\n": 'keyring = { version = "3.6.3", default-features = false, features = ["linux-native-sync-persistent", "crypto-rust"] }\n',
}
for section, dependency in platform_dependencies.items():
    if dependency.strip() not in text:
        if section not in text:
            raise SystemExit(f"Could not locate platform dependency section: {section.strip()}")
        text = text.replace(section, section + dependency, 1)
app_manifest.write_text(text)

app_main = root / "apps/gridcraft/src/main.rs"
text = app_main.read_text()
if "mod godel;" not in text:
    anchor = "mod build_flavor;\n"
    if anchor not in text:
        raise SystemExit("Could not locate desktop module insertion point")
    text = text.replace(anchor, anchor + "mod godel;\n", 1)
modern_logic_anchor = """        self.app.with_agent_input(|app| {
            app.logic(ctx);
            windows.logic(app, ctx);
            app.close_path(ctx);
        });
"""
legacy_logic_anchor = """        self.app.logic(ctx);
        self.windows.logic(&mut self.app, ctx);
        self.app.close_path(ctx);
"""
if modern_logic_anchor in text:
    logic_anchor = modern_logic_anchor
elif legacy_logic_anchor in text:
    logic_anchor = legacy_logic_anchor
else:
    raise SystemExit("Could not locate GridCraft app logic integration point")
integration = logic_anchor + """        // Relena feed polling.
        let provider = std::env::var("RELENA_PROVIDER")
            .unwrap_or_else(|_| "bloomberg".to_string());
        let mock_provider = provider.eq_ignore_ascii_case("mock");
        let bloomberg_provider = provider.eq_ignore_ascii_case("bloomberg");
        if mock_provider || bloomberg_provider {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if mock_provider {
            let value = std::env::var("RELENA_MOCK_VALUE")
                .unwrap_or_else(|_| "100.0".to_string())
                .parse::<f64>();
            match value {
                Ok(value) => match gridcraft_functions::relena::mock_respond_to_pending_number(value) {
                    Ok(_) => {}
                    Err(error) => log::error!("Relena mock provider failed: {error}"),
                },
                Err(error) => log::error!("Invalid RELENA_MOCK_VALUE: {error}"),
            }
        }
        if bloomberg_provider {
            match gridcraft_functions::relena::has_queued_bdp_requests() {
                Ok(true) => {
                    static SIDECAR_START: std::sync::OnceLock<
                        Result<String, gridcraft_functions::relena::FeedError>,
                    > = std::sync::OnceLock::new();
                    match SIDECAR_START.get_or_init(
                        gridcraft_functions::relena::ensure_bloomberg_sidecar_started,
                    ) {
                        Ok(address) => {
                            if let Err(error) =
                                gridcraft_functions::relena::dispatch_bdp_requests(address)
                            {
                                log::error!(
                                    "Relena Bloomberg transport could not dispatch requests: {error}"
                                );
                            }
                        }
                        Err(error) => {
                            static SIDECAR_START_ERROR_LOGGED: std::sync::OnceLock<()> =
                                std::sync::OnceLock::new();
                            if SIDECAR_START_ERROR_LOGGED.set(()).is_ok() {
                                log::error!("Relena Bloomberg sidecar failed to start: {error}");
                            }
                        }
                    }
                }
                Ok(false) => {}
                Err(error) => log::error!("Relena BDP queue status failed: {error}"),
            }
        }
        match gridcraft_functions::relena::take_update_flag() {
            Ok(true) => {
                if let Err(error) = self.app.session.execute("formulas.calculateNow", json!({})) {
                    log::error!("Relena update recalculation failed: {error}");
                }
                ctx.request_repaint();
            }
            Ok(false) => {}
            Err(error) => log::error!("Relena update status failed: {error}"),
        }
"""
anchor_at = text.find(logic_anchor)
body_start = anchor_at + len(logic_anchor)
body_end = text.find("    }\n    /// Forwards raw input", body_start)
if body_end < 0:
    raise SystemExit("Could not locate end of GridCraft app logic method")
body = text[body_start:body_end]
if "// Relena feed polling." not in body:
    body = integration[len(logic_anchor):]
update_block = """        let mut relena_updated = false;
        match gridcraft_functions::relena::take_update_flag() {
            Ok(updated) => relena_updated |= updated,
            Err(error) => log::error!("Relena update status failed: {error}"),
        }
        match godel::take_update_flag() {
            Ok(updated) => relena_updated |= updated,
            Err(error) => log::error!("{error}"),
        }
        if relena_updated {
            if let Err(error) = self.app.session.execute("formulas.calculateNow", json!({})) {
                log::error!("Relena update recalculation failed: {error}");
            }
            ctx.request_repaint();
        }
"""
if "let mut relena_updated = false;" in body:
    update_start = body.find("        let mut relena_updated = false;")
    logic_start = body.find("        godel::logic(ctx);", update_start)
    if logic_start >= 0:
        body = body[:update_start] + update_block + "        godel::logic(ctx);\n" + body[logic_start + len("        godel::logic(ctx);\n"):]
    else:
        body = body[:update_start] + update_block + "        godel::logic(ctx);\n"
else:
    old_update_start = integration.find("        match gridcraft_functions::relena::take_update_flag() {")
    if old_update_start < 0:
        raise SystemExit("Could not locate Relena update handling in overlay")
    old_update = integration[old_update_start:]
    if old_update not in body:
        raise SystemExit("Could not locate original Relena update handling in app")
    body = body.replace(old_update, update_block, 1)
    body += "        godel::logic(ctx);\n"
logic_call = """        let refresh_sheets = self
            .app
            .session
            .active()
            .map(|doc| godel::refresh_sheets(&doc.wb))
            .unwrap_or_default();
        godel::logic(ctx, &refresh_sheets);
"""
body = body.replace("        godel::logic(ctx);\n", "")
body = body.replace(logic_call, "")
update_start = body.find("        let mut relena_updated = false;")
if update_start < 0:
    raise SystemExit("Could not locate combined Relena update handling")
body = body[:update_start] + logic_call + body[update_start:]
text = text[:body_start] + body + text[body_end:]
ui_anchor = """        gridcraft_ui_egui::framework::before_ui(ui.ctx(), &*frame);
        let windows = &mut self.windows;
"""
ui_replacement = """        gridcraft_ui_egui::framework::before_ui(ui.ctx(), &*frame);
        godel::ui(ui);
        let windows = &mut self.windows;
"""
if "godel::ui(ui.ctx());" in text:
    text = text.replace("godel::ui(ui.ctx());", "godel::ui(ui);", 1)
elif "godel::ui(ui);" not in text:
    if ui_anchor not in text:
        legacy_ui_anchor = """        gridcraft_ui_egui::framework::before_ui(ui.ctx(), &*frame);
        self.windows.show(&mut self.app, ui);
"""
        if legacy_ui_anchor not in text:
            raise SystemExit("Could not locate desktop UI integration point")
        text = text.replace(
            legacy_ui_anchor,
            """        gridcraft_ui_egui::framework::before_ui(ui.ctx(), &*frame);
        godel::ui(ui);
        self.windows.show(&mut self.app, ui);
""",
            1,
        )
    else:
        text = text.replace(ui_anchor, ui_replacement, 1)
app_main.write_text(text)

ribbon = root / "crates/ui-egui/src/ribbon.rs"
text = ribbon.read_text()
if "mod relena_godel;" not in text:
    anchor = "mod review;\n"
    if anchor not in text:
        raise SystemExit("Could not locate ribbon module insertion point")
    text = text.replace(anchor, anchor + "mod relena_godel;\n", 1)
if "use relena_godel::controls as godel_controls;" not in text:
    anchor = "use review::review;\n"
    if anchor not in text:
        raise SystemExit("Could not locate ribbon import insertion point")
    text = text.replace(anchor, anchor + "use relena_godel::controls as godel_controls;\n", 1)
tabs_anchor = 'pub const TABS: &[&str] = &['
tabs_start = text.find(tabs_anchor)
if tabs_start < 0:
    raise SystemExit("Could not locate ribbon tab list")
tabs_end = text.find("];", tabs_start)
if tabs_end < 0:
    raise SystemExit("Could not locate end of ribbon tab list")
tabs = text[tabs_start:tabs_end]
if '"Godel"' not in tabs:
    if '"Automate"' not in tabs:
        raise SystemExit("Could not locate final ribbon tab insertion point")
    text = text[:tabs_end].replace('"Automate"', '"Automate", "Godel"', 1) + text[tabs_end:]
old_godel_match = '                            "Godel" => godel_controls(ui),\n'
new_godel_match = '                            "Godel" => godel_controls(app, ui),\n'
if new_godel_match not in text:
    if old_godel_match in text:
        text = text.replace(old_godel_match, new_godel_match, 1)
    else:
        match_anchor = '                            "Automate" => automate(app, ui),\n'
        if match_anchor not in text:
            raise SystemExit("Could not locate ribbon tab handler insertion point")
        text = text.replace(match_anchor, match_anchor + new_godel_match, 1)
ribbon.write_text(text)
PY

cd "${vendor_dir}"
cargo test -p gridcraft-functions relena
