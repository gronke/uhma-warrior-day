//! Bakes the frontend into `$OUT_DIR/dist` in pure Rust: web_modules vendors the npm packages
//! pinned in `web/package.json`, compiles `web/*.ts` and `web/*.scss`, and renders
//! `web/index.html.tera` with the import map. `src/lib.rs` embeds the result.

use std::path::PathBuf;

use web_modules::build::{BuildOptions, build};
use web_modules::vendor::specs_from_package_json;

fn main() {
    let web = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("dist");

    // The manifest never reaches the output, so the source walk does not watch it.
    println!("cargo::rerun-if-changed=web/package.json");
    let specs = specs_from_package_json(&web.join("package.json"))
        .expect("read the browser dependencies from web/package.json");

    build(&BuildOptions {
        specs: &specs,
        roots: std::slice::from_ref(&web),
        out: &out,
        mount: "/web_modules",
        // web/index.html.tera renders index.html, so no fallback page is needed.
        html: "",
        template: None,
        processors: Default::default(),
        output: Default::default(),
    })
    .expect("build the frontend");
}
