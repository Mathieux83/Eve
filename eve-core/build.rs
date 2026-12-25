// Embarque le build statique Eve Dashboard (eve-dashboard/dist) dans
// Eve Core pour servir le vrai Dashboard mobile sur GET /iphone
// (point 5.3). Ordre de build : npm run build (eve-dashboard) puis
// cargo build (eve-core). Sans dist, table vide : /iphone repond 503
// honnete, jamais ancienne page chat. Aucun secret dans les assets.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn collect(dir: &Path, base: &Path, out: &mut BTreeMap<String, PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, base, out);
        } else if let Ok(rel) = path.strip_prefix(base) {
            let url = format!("/{}", rel.to_string_lossy().replace(char::from(92), "/"));
            out.insert(url, path);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest.join("../eve-dashboard/dist");
    println!("cargo:rerun-if-changed={}", dist.display());
    let mut assets = BTreeMap::new();
    if dist.join("index.html").exists() {
        collect(&dist, &dist, &mut assets);
    }
    let mut code = String::from("pub static DASHBOARD_ASSETS: &[(&str, &[u8])] = &[\n");
    for (url, path) in &assets {
        println!("cargo:rerun-if-changed={}", path.display());
        code.push_str(&format!(
            "    ({url:?}, include_bytes!({:?})),\n",
            path.to_string_lossy()
        ));
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("dashboard_assets.rs");
    std::fs::write(out, code).unwrap();
}
