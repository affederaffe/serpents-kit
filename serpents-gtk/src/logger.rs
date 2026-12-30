//! The log on the terminal: warnings and errors, or what `RUST_LOG` asks for.

use log::{Level, Log, Metadata, Record};

/// A library's message that sounds worse than it is: the library, and how it begins.
pub type Harmless = (&'static str, &'static str);

/// `env_logger`, with some messages of libraries counted as what they are.
struct Logger {
    out: env_logger::Logger,
    harmless: &'static [Harmless],
}

/// The level a message deserves.
fn level(harmless: &[Harmless], target: &str, level: Level, text: &str) -> Level {
    let known = |(library, begins): &Harmless| {
        target.strip_prefix(library).is_some_and(|rest| rest.is_empty() || rest.starts_with("::")) && text.starts_with(begins)
    };
    if level < Level::Debug && harmless.iter().any(known) { Level::Debug } else { level }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.out.enabled(metadata)
    }

    fn log(&self, record: &Record) {
        // Most say what they are.
        if !self.harmless.iter().any(|(library, _)| record.target().starts_with(library)) {
            return self.out.log(record);
        }
        let level = level(self.harmless, record.target(), record.level(), &record.args().to_string());
        self.out.log(
            &Record::builder()
                .level(level)
                .target(record.target())
                .args(*record.args())
                .module_path(record.module_path())
                .file(record.file())
                .line(record.line())
                .build(),
        );
    }

    fn flush(&self) {
        self.out.flush();
    }
}

pub fn init(harmless: &'static [Harmless]) {
    let out = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).build();
    let most = out.filter();
    if log::set_boxed_logger(Box::new(Logger { out, harmless })).is_ok() {
        log::set_max_level(most);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_messages_count_less() {
        let harmless = [("sound", "No stream"), ("sound", "State: Started")];
        let level = |target, text| level(&harmless, target, Level::Error, text);
        assert_eq!(level("sound::device", "No stream, no delay"), Level::Debug);
        assert_eq!(level("sound", "State: Started"), Level::Debug);
        // Others of that library, and the same of another one.
        assert_eq!(level("sound::device", "State: Error"), Level::Error);
        assert_eq!(level("soundness", "No stream"), Level::Error);
        assert_eq!(super::level(&harmless, "sound", Level::Trace, "No stream"), Level::Trace);
    }
}
