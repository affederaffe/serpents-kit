//! Translations of the UI with Fluent: `i18n/<language>/serpents-gtk.ftl`, built
//! into the binary. `fl!("message-id", name = value)` gives a message in the
//! user's language; English is the fallback.

use std::sync::LazyLock;

use i18n_embed::fluent::{FluentLanguageLoader, fluent_language_loader};
use i18n_embed::{DesktopLanguageRequester, LanguageLoader};
use icu_datetime::DateTimeFormatter;
use icu_datetime::fieldsets::YMDE;
use icu_datetime::input::Date;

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
macro_rules! fl {
    ($id:literal) => {
        i18n_embed_fl::fl!($crate::i18n::LOADER, $id)
    };
    ($id:literal, $($args:tt)*) => {
        i18n_embed_fl::fl!($crate::i18n::LOADER, $id, $($args)*)
    };
}
pub(crate) use fl;

/// Selects the languages the desktop asks for, for the UI and the libraries.
pub fn init() {
    let requested = DesktopLanguageRequester::requested_languages();
    if let Err(e) = i18n_embed::select(&*LOADER, &Localizations, &requested) {
        log::warn!("translations unavailable: {e}");
    }
    // Selecting makes the texts anew, and forgets this.
    LOADER.set_use_isolating(false);
    serpents_core::i18n::init();
}

/// The locale the app's text is shown in: the catalogue's language, with the
/// region the desktop asks for in that language (English text on a British
/// desktop: `en-GB`).
fn current_locale() -> String {
    let shown = LOADER.current_language();
    DesktopLanguageRequester::requested_languages()
        .into_iter()
        .find(|l| l.language == shown.language)
        .unwrap_or(shown)
        .to_string()
}

/// A date with its weekday, written as the app's current language does ("Saturday,
/// 12 December 2026"). Not the system's date setting (`LC_TIME`), which may
/// name months in another language than the text around them.
pub fn long_date(year: i32, month: u8, day: u8) -> Option<String> {
    thread_local! {
        static FORMATTER: Option<DateTimeFormatter<YMDE>> = long_date_formatter(&current_locale());
    }
    let date = Date::try_new_iso(year, month, day).ok()?;
    FORMATTER.with(|f| f.as_ref().map(|f| f.format(&date).to_string()))
}

fn long_date_formatter(locale: &str) -> Option<DateTimeFormatter<YMDE>> {
    let locale: icu_locale_core::Locale = locale.parse().ok()?;
    DateTimeFormatter::try_new(locale.into(), YMDE::long()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_has_the_shown_language() {
        let locale = current_locale();
        assert_eq!(locale.split('-').next(), Some(LOADER.current_language().language.as_str()));
    }

    #[test]
    fn dates_follow_the_language() {
        let date = Date::try_new_iso(2026, 12, 5).unwrap();
        let text = |locale: &str| long_date_formatter(locale).unwrap().format(&date).to_string();
        assert_eq!(text("en-GB"), "Saturday, 5 December 2026");
        assert_eq!(text("en-US"), "Saturday, December 5, 2026");
        assert_eq!(text("de-DE"), "Samstag, 5. Dezember 2026");
    }


    #[test]
    fn english_text_with_values_and_plurals() {
        assert_eq!(fl!("member-count", count = 1), "1 member");
        assert_eq!(fl!("member-count", count = 12), "12 members");
        assert_eq!(fl!("groups-in-common-count", count = 0), "No groups in common");
        assert_eq!(fl!("activity-one", name = "Anna", activity = "typing"), "Anna is typing…");
        assert_eq!(fl!("activity", activity = "recording"), "recording audio…");
        // No invisible direction marks around inserted values.
        assert!(!fl!("last-seen", time = "12:00").contains(['\u{2068}', '\u{2069}']));
    }
}
