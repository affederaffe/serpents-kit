//! `serpents-gtk`'s UI with made-up chats.
//!
//!     cargo run -p serpents-demo                all features
//!     cargo run -p serpents-demo -- --plain     only what every messenger has
//!     cargo run -p serpents-demo -- --link      starts with the code to scan
//!     tools/walk.sh                        tries everything, without a screen
//!
//! What is written goes nowhere; the data folder is a temporary one, gone
//! when the window closes (`DEMO_DATA_DIR` names another, which stays).

mod backend;
mod content;
mod fling;
mod pictures;
mod service;
mod walk;

use std::path::PathBuf;
use std::sync::Arc;

use serpents_gtk::{App, Texts, glib, gtk};

const ID: &str = "io.github.affederaffe.kit.Demo";
const DATA_DIR: &str = "DEMO_DATA_DIR";

fn asked_for(option: &str) -> bool {
    std::env::args().any(|a| a == option)
}

fn main() -> glib::ExitCode {
    serpents_core::service::set(&service::Demo);
    let own_dir = std::env::var_os(DATA_DIR).is_none().then(|| std::env::temp_dir().join(format!("serpents-demo-{}", std::process::id())));
    if let Some(dir) = &own_dir {
        // SAFETY: nothing else runs yet that could read the environment.
        unsafe { std::env::set_var(DATA_DIR, dir) };
    }
    let dir = PathBuf::from(std::env::var_os(DATA_DIR).unwrap_or_default());
    if let Err(e) = pictures::install_icons(&dir.join("icons"), ID) {
        eprintln!("cannot write to {}: {e}", dir.display());
        return glib::ExitCode::FAILURE;
    }
    let ended = serpents_gtk::run(App {
        id: ID,
        version: env!("CARGO_PKG_VERSION"),
        website: "",
        issues: "",
        license: gtk::License::MitX11,
        icons: Box::leak(dir.join("icons").to_string_lossy().into_owned().into_boxed_str()),
        linked: |_| !asked_for("--link"),
        start: |config| {
            let (demo, events) = backend::Demo::start(config, !asked_for("--plain"), !asked_for("--link"))?;
            if asked_for("--walk") {
                walk::start(match () {
                    () if asked_for("--end") => walk::Walk::End,
                    () if asked_for("--fling") => walk::Walk::Fling,
                    () if asked_for("--link") => walk::Walk::Link,
                    () if asked_for("--plain") => walk::Walk::Plain,
                    () => walk::Walk::All,
                });
            }
            Ok((Arc::new(demo), events))
        },
        open: |_| Err(serpents_core::Fault::App.into()),
        texts: Texts {
            scan_hint: || "Nothing to scan: this goes on by itself.".into(),
            privacy_note: || "Made-up chats. Nothing is sent anywhere.".into(),
            about: || "serpents-gtk with made-up chats.".into(),
            empty_note: || "Everything here is made up.".into(),
        },
        switches: Vec::new,
        harmless: &[],
    }, &["serpents-demo".into()]);
    if let Some(dir) = own_dir {
        let _ = std::fs::remove_dir_all(dir);
    }
    if walk::failed() { glib::ExitCode::FAILURE } else { ended }
}
