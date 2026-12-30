//! Folders that all apps with this UI share, in the user's data folder.

use std::path::PathBuf;

/// The shared folder `name` (`$XDG_DATA_HOME/<name>`). `None` if this app keeps to
/// itself: it was started with a profile of its own (`<APP>_DATA_DIR`), or its
/// Flatpak has no permission for the folder (`--filesystem=xdg-data/<name>:create`).
pub fn dir(name: &str) -> Option<PathBuf> {
    let id = crate::service::get().id().to_uppercase();
    if std::env::var_os(format!("{id}_DATA_DIR")).is_some() {
        return None;
    }
    let dirs = directories::BaseDirs::new()?;
    // In a Flatpak, XDG_DATA_HOME is the app's own, and what is written to a folder
    // that was not let in would be gone when the app ends.
    if let Ok(info) = std::fs::read_to_string("/.flatpak-info") {
        let base = std::env::var_os("HOST_XDG_DATA_HOME").map_or_else(|| dirs.home_dir().join(".local/share"), PathBuf::from);
        return lets_in(&info, name).then(|| base.join(name));
    }
    Some(dirs.data_dir().join(name))
}

/// Whether a Flatpak with this `/.flatpak-info` may write to the shared folder.
fn lets_in(info: &str, name: &str) -> bool {
    info.lines()
        .filter_map(|l| l.strip_prefix("filesystems="))
        .flat_map(|l| l.split(';'))
        .filter_map(|f| f.strip_prefix("xdg-data/")?.strip_prefix(name))
        .any(|rest| matches!(rest, "" | ":create" | ":rw"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_if_the_sandbox_lets_it_in() {
        let info = "[Context]\nshared=network;\nfilesystems=xdg-data/speech-models:create;xdg-data/serpents-kit;\n";
        assert!(lets_in(info, "speech-models") && lets_in(info, "serpents-kit"));
        assert!(!lets_in(info, "speech") && !lets_in(info, "serpents-kit-2"));
        assert!(!lets_in("[Context]\nfilesystems=xdg-data/speech-models:ro;xdg-music;\n", "speech-models"));
        assert!(!lets_in("[Application]\nname=org.example.App\n", "speech-models"));
    }
}
