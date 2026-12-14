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
    text = text.replace("pub(crate) mod math;\n", "pub(crate) mod math;\npub mod relena;\n")

needle = "            database::specs(),\n"
replacement = "            database::specs(),\n            relena::specs(),\n"
if needle in text and "            relena::specs(),\n" not in text:
    text = text.replace(needle, replacement)
lib.write_text(text)

relena = root / "crates/functions/src/relena.rs"
text = relena.read_text()
text = text.replace(
    "use gridcraft_functions::{Arg, Ctx, FnSpec};",
    "use crate::{Arg, Ctx, FnSpec, Category};",
)
text = text.replace("gridcraft_functions::Category::AddIn", "Category::AddIn")
text = text.replace(
    "pub fn bdp_spec() -> FnSpec {",
    "pub(crate) fn specs() -> Vec<FnSpec> {\n    vec![bdp_spec()]\n}\n\npub fn bdp_spec() -> FnSpec {",
)
relena.write_text(text)
PY

cd "${vendor_dir}"
cargo test -p gridcraft-functions relena
