//! Bakes the frontend into `$OUT_DIR/dist` in pure Rust: web_modules vendors the npm packages
//! pinned in `web/package.json`, compiles `web/*.ts` and `web/*.scss`, and renders
//! `web/index.html.tera` with the import map. `src/lib.rs` embeds the result.
//!
//! With `UHMA_FRONTEND_DIST` set, the build copies that directory instead: the image workflow
//! builds the frontend with the web-modules CLI in a networked step, so the sealed cargo build
//! never reaches the network.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use web_modules::build::{BuildOptions, build};
use web_modules::vendor::specs_from_package_json;

fn main() {
    let web = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("dist");

    println!("cargo::rerun-if-env-changed=UHMA_FRONTEND_DIST");
    if let Some(prebuilt) = std::env::var_os("UHMA_FRONTEND_DIST") {
        let prebuilt = PathBuf::from(prebuilt);
        println!("cargo::rerun-if-changed={}", prebuilt.display());
        copy_frontend(&prebuilt, &out).expect("copy the prebuilt frontend from UHMA_FRONTEND_DIST");
        return;
    }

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

/// Replaces `out` with a copy of `prebuilt`, hidden files included.
fn copy_frontend(prebuilt: &Path, out: &Path) -> io::Result<()> {
    if out.exists() {
        fs::remove_dir_all(out)?;
    }
    copy_tree(prebuilt, out)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
