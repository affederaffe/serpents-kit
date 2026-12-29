//! Translations of the text serpents-core produces for display (message previews,
//! privacy settings, errors), with Fluent: `i18n/<language>/serpents-core.ftl`.
//! The UI's own text is in its catalogue.

use std::sync::LazyLock;

use i18n_embed::fluent::{FluentLanguageLoader, fluent_language_loader};
use i18n_embed::{DesktopLanguageRequester, LanguageLoader};

#[derive(rust_embed::RustEmbed)]
#[folder = "i18n"]
struct Localizations;

pub static LOADER: LazyLock<FluentLanguageLoader> = LazyLock::new(|| {
    let loader: FluentLanguageLoader = fluent_language_loader!();
    loader.load_fallback_language(&Localizations).expect("English text is built in");
    // No invisible direction marks around inserted values: GTK lays out
    // mixed-direction text itself.
    loader.set_use_isolating(false);
    loader
});

/// The text for message `id` in the user's language.
#[macro_export]
macro_rules! fl {
    ($id:literal) => {
        i18n_embed_fl::fl!($crate::i18n::LOADER, $id)
    };
    ($id:literal, $($args:tt)*) => {
        i18n_embed_fl::fl!($crate::i18n::LOADER, $id, $($args)*)
    };
}

/// Selects the languages the desktop asks for (falling back to English).
pub fn init() {
    let requested = DesktopLanguageRequester::requested_languages();
    if let Err(e) = i18n_embed::select(&*LOADER, &Localizations, &requested) {
        log::warn!("translations unavailable: {e}");
    }
    // Selecting makes the texts anew, and forgets this.
    LOADER.set_use_isolating(false);
}
