#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
vendor_dir="${repo_root}/vendor/gridcraft"

if [[ ! -d "${vendor_dir}/.git" ]]; then
  mkdir -p "$(dirname "${vendor_dir}")"
  git clone --depth 1 https://github.com/storytold/gridcraft.git "${vendor_dir}"
fi

cp "${repo_root}/crates/relena-feed/src/lib.rs" \
  "${vendor_dir}/crates/functions/src/relena.rs"

export VENDOR_DIR="${vendor_dir}"
python3 - <<'PY'
from pathlib import Path
import os

root = Path(os.environ["VENDOR_DIR"])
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
    "use gridcraft_functions::{Arg, Ctx, FnSpec};",
    "use crate::{Arg, Ctx, FnSpec, Category};",
)
text = text.replace("gridcraft_functions::Category::AddIn", "Category::AddIn")
if "use gridcraft_functions::" in text or "gridcraft_functions::Category" in text:
    raise SystemExit("Could not adapt Relena imports to GridCraft's in-crate API")
relena.write_text(text)

app_manifest = root / "apps/gridcraft/Cargo.toml"
text = app_manifest.read_text()
dependency = "gridcraft-functions = { workspace = true }\n"
if dependency not in text:
    anchor = "gridcraft-engine = { workspace = true }\n"
    if anchor not in text:
        raise SystemExit("Could not locate desktop function dependency insertion point")
    text = text.replace(anchor, anchor + dependency, 1)
app_manifest.write_text(text)

app_main = root / "apps/gridcraft/src/main.rs"
text = app_main.read_text()
anchor = """        self.app.with_agent_input(|app| {
            app.logic(ctx);
            windows.logic(app, ctx);
            app.close_path(ctx);
        });
"""
integration = anchor + """        // Relena feed polling.
        let mock_provider = std::env::var("RELENA_PROVIDER")
            .is_ok_and(|provider| provider.eq_ignore_ascii_case("mock"));
        if mock_provider {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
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
anchor_at = text.find(anchor)
if anchor_at < 0:
    raise SystemExit("Could not locate GridCraft app logic integration point")
body_start = anchor_at + len(anchor)
body_end = text.find("\n    }\n    /// Forwards raw input", body_start)
if body_end < 0:
    raise SystemExit("Could not locate end of GridCraft app logic method")
body = text[body_start:body_end]
if "Relena mock update recalculation failed" in body:
    text = text[:body_start] + integration[len(anchor):] + text[body_end:]
elif "// Relena feed polling." not in body:
    text = text[:body_start] + integration[len(anchor):] + body
app_main.write_text(text)
PY

cd "${vendor_dir}"
cargo test -p gridcraft-functions relena
