use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use serpents_core::{StyledRange, TextStyle};
use crate::i18n::fl;
use crate::icon_menu::Entry;

/// A label in a message. For style sheets it is called `words`: libadwaita has rules by
/// which a `label` depends on the place of the row around it, so with each message that
/// comes in, GTK would go through all style rules again for all texts in the list.
pub fn words(text: Option<&str>) -> gtk::Label {
    gtk::Label::builder().css_name("words").label(text.unwrap_or_default()).build()
}

/// Opens `menu` at the pointer on right-click or long-press of `anchor`.
///
/// The popover is created per opening and unparented once it has closed, so
/// rows never finalize with a popover still attached and no reference cycle
/// (row → gesture → popover → row) keeps discarded rows alive.
pub fn context_menu(anchor: &impl IsA<gtk::Widget>, menu: &gio::MenuModel, long_press: bool) {
    let open = glib::clone!(
        #[weak(rename_to = anchor)] anchor.as_ref(),
        #[strong] menu,
        move |x: f64, y: f64| {
            let popover = gtk::PopoverMenu::from_model(Some(&menu));
            popover.set_has_arrow(false);
            popover.set_parent(&anchor);
            popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            // Unparent after the clicked item's action has been activated:
            // the action group lives on an ancestor of the popover.
            popover.connect_closed(|p| {
                glib::idle_add_local_once(glib::clone!(
                    #[strong] p,
                    move || p.unparent()
                ));
            });
            popover.popup();
        }
    );
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    click.connect_pressed(glib::clone!(
        #[strong] open,
        move |_, _, x, y| open(x, y)
    ));
    anchor.add_controller(click);
    if long_press {
        let long = gtk::GestureLongPress::new();
        long.connect_pressed(move |_, x, y| open(x, y));
        anchor.add_controller(long);
    }
}

/// JPEG/PNG/WebP bytes → texture (thumbnails); `None` for empty/invalid data.
/// Decodes a small embedded image (message thumbnails, stickers). Recycled list rows
/// ask again whenever they scroll back into view, so recent results are cached.
pub fn texture_from_bytes(bytes: &[u8]) -> Option<gdk::Texture> {
    use std::hash::{Hash, Hasher};
    thread_local! {
        static CACHE: std::cell::RefCell<lru::LruCache<u64, gdk::Texture>> =
            std::cell::RefCell::new(lru::LruCache::new(std::num::NonZeroUsize::new(256).unwrap()));
    }
    if bytes.is_empty() {
        return None;
    }
    let key = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut h);
        h.finish()
    };
    if let Some(t) = CACHE.with_borrow_mut(|c| c.get(&key).cloned()) {
        return Some(t);
    }
    let texture = gdk::Texture::from_bytes(&glib::Bytes::from(bytes)).ok()?;
    CACHE.with_borrow_mut(|c| c.put(key, texture.clone()));
    Some(texture)
}


/// Collapses every run of whitespace (including newlines) into one space, so
/// a preview always occupies exactly one ellipsized line. No more of it than such a
/// line can show.
pub fn one_line(text: &str) -> String {
    shortened(&joined(text), LINE)
}

/// The same with all of its text. Only a "word" of so many letters that none is one is
/// cut: the desktop would freeze on it as we did ([`has_endless_word`]).
pub fn whole_line(text: &str) -> String {
    text.split_whitespace().map(|w| shortened(w, LINE)).collect::<Vec<_>>().join(" ")
}

/// No line on a screen has so many letters.
const LINE: usize = 500;

fn joined(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `most` letters of `text`, for where it is only hinted at: laying out all of a
/// very long one takes too long.
pub fn shortened(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_string(),
    }
}

/// Whether `text` has a "word" longer than any real one, such as a line of a thousand `=`.
/// If its letters join, Pango shapes all that is left of the word for every line it
/// breaks between letters because there was no better place: 45,000 take 20 seconds,
/// each time. Where it may break anywhere, it is quick.
fn has_endless_word(text: &str) -> bool {
    text.split_whitespace().any(|w| w.len() > LINE)
}

/// Lets `label` break its lines between words, or within one that is too long.
pub fn wrap_words(label: &gtk::Label, text: &str) {
    label.set_wrap(true);
    label.set_wrap_mode(if has_endless_word(text) { gtk::pango::WrapMode::Char } else { gtk::pango::WrapMode::WordChar });
}

/// The same for what is typed (or pasted) in `view`.
pub fn wrap_typed(view: &gtk::TextView) {
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.buffer().connect_changed(glib::clone!(
        #[weak] view,
        move |b| {
            let endless = has_endless_word(&b.text(&b.start_iter(), &b.end_iter(), false));
            view.set_wrap_mode(if endless { gtk::WrapMode::Char } else { gtk::WrapMode::WordChar });
        }
    ));
}

/// Where to end the first `most` letters of `text`: at a space, if there is one near, and
/// not within a link, which would lead elsewhere.
pub fn cut(text: &str, most: usize) -> usize {
    let Some((end, _)) = text.char_indices().nth(most) else { return text.len() };
    let link = text[..end].rfind(char::is_whitespace).map_or(0, |at| at + 1);
    let word = &text[link..text[end..].find(char::is_whitespace).map_or(text.len(), |at| end + at)];
    if text[link..end].chars().count() < most / 4 {
        return link;
    }
    let mut finder = linkify::LinkFinder::new();
    finder.url_must_have_scheme(false);
    finder.links(word).map(|l| link + l.start()..link + l.end()).find(|l| (l.start + 1..l.end).contains(&end)).map_or(end, |l| l.end)
}

/// Markup of one line of `text` with `query` in bold, from a little before it
/// on if it stands further back.
pub fn found_in(text: &str, query: &str) -> String {
    const BEFORE: usize = 16;
    let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
    let line: Vec<char> = joined(text).chars().collect();
    let folded: Vec<char> = line.iter().copied().map(fold).collect();
    let query: Vec<char> = one_line(query).chars().map(fold).collect();
    let escaped = |part: &[char]| glib::markup_escape_text(&part.iter().collect::<String>()).to_string();
    let Some(at) = folded.windows(query.len().max(1)).position(|w| w == query) else { return escaped(&line[..line.len().min(LINE)]) };
    let end = at + query.len();
    // At a word's beginning, if there is one that near.
    let from = if at > 2 * BEFORE { (at - BEFORE..at).find(|i| line[i - 1] == ' ').unwrap_or(at - BEFORE) } else { 0 };
    let dots = if from > 0 { "…" } else { "" };
    format!("{dots}{}<b>{}</b>{}", escaped(&line[from..at]), escaped(&line[at..end]), escaped(&line[end..line.len().min(end + LINE)]))
}

pub fn format_time(ts: i64) -> String {
    let Ok(dt) = glib::DateTime::from_unix_local(ts) else { return String::new() };
    let now = glib::DateTime::now_local().ok();
    let same_day = now
        .as_ref()
        .map(|n| n.ymd() == dt.ymd())
        .unwrap_or(false);
    let fmt = if same_day { fl!("format-time-today") } else { fl!("format-time-other-day") };
    dt.format(&fmt).map(|s| s.to_string()).unwrap_or_default()
}

pub fn format_day(ts: i64) -> String {
    glib::DateTime::from_unix_local(ts)
        .ok()
        .and_then(|d| crate::i18n::long_date(d.year(), d.month() as u8, d.day_of_month() as u8))
        .unwrap_or_default()
}

/// Whether `jid` is this account, under any of its addresses.
pub fn is_me(ui: &crate::Ui, jid: &str) -> bool {
    ui.backend.store().is_me(jid)
}

pub fn now() -> i64 {
    glib::real_time() / 1_000_000
}

/// How long a chat can be muted: action name, label, and until when (`-1`:
/// always), from `now`.
pub fn mute_choices(now: i64) -> [(&'static str, String, i64); 5] {
    [
        ("mute-2h", crate::i18n::fl!("mute-2-hours-short"), now + 2 * 3600),
        ("mute-8h", crate::i18n::fl!("mute-8-hours-short"), now + 8 * 3600),
        ("mute-day", crate::i18n::fl!("mute-1-day"), now + 86_400),
        ("mute-week", crate::i18n::fl!("mute-1-week"), now + 7 * 86_400),
        ("mute-always", crate::i18n::fl!("mute-always"), -1),
    ]
}

/// The Mute submenu of a chat's menus (`prefix`: the action group), or for a
/// muted chat "Unmute" alone.
pub fn mute_entry(prefix: &str, muted: bool) -> Entry {
    if muted {
        return Entry::new(fl!("unmute"), "audio-volume-high-symbolic", "purple", &format!("{prefix}.unmute"));
    }
    let choices = mute_choices(0).into_iter().map(|(action, label, _)| Entry::new(label, "alarm-symbolic", "purple", &format!("{prefix}.{action}")));
    Entry::submenu(fl!("mute"), "audio-volume-muted-symbolic", "purple", choices.collect())
}

/// Opens a local file with the default application.
pub fn open_file(ui: &std::rc::Rc<crate::Ui>, path: &std::path::Path) {
    let file = gtk::gio::File::for_path(path);
    gtk::FileLauncher::new(Some(&file)).launch(Some(&ui.window), gtk::gio::Cancellable::NONE, tell_failure(ui));
}

/// No app for it, say, or the portal refused; not that the user chose none.
fn tell_failure(ui: &std::rc::Rc<crate::Ui>) -> impl FnOnce(Result<(), glib::Error>) + 'static {
    let ui = std::rc::Rc::downgrade(ui);
    move |result| {
        if let (Err(e), Some(ui)) = (result, ui.upgrade())
            && !e.matches(gtk::DialogError::Dismissed)
            && !e.matches(gtk::DialogError::Cancelled)
        {
            ui.fail(fl!("could-not-open"), e);
        }
    }
}

/// Asks where to save a copy of a file of the app's own, suggesting `name` (or the
/// file's own name).
pub fn save_as(ui: &std::rc::Rc<crate::Ui>, file: &std::path::Path, name: Option<&str>) {
    let dialog = gtk::FileDialog::builder().title(fl!("save-as")).modal(true).build();
    dialog.set_initial_name(name.or_else(|| file.file_name().and_then(|n| n.to_str())));
    let file = file.to_path_buf();
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let Some(dest) = dialog.save_future(Some(&ui.window)).await.ok().and_then(|f| f.path()) else { return };
            // Only the content: in a sandbox the chosen file belongs to the
            // document portal, which may refuse to change its permissions.
            let copy = glib::clone!(
                #[strong] dest,
                move || std::io::copy(&mut std::fs::File::open(file)?, &mut std::fs::File::create(dest)?)
            );
            match gtk::gio::spawn_blocking(copy).await {
                Ok(Ok(_)) => {
                    let name = dest.file_name().unwrap_or(dest.as_os_str()).to_string_lossy().into_owned();
                    ui.toast(fl!("saved-to", path = name));
                }
                Ok(Err(e)) => ui.error(&e.into()),
                Err(_) => {}
            }
        }
    ));
}

pub fn open_uri(ui: &std::rc::Rc<crate::Ui>, uri: &str) {
    gtk::UriLauncher::new(uri).launch(Some(&ui.window), gtk::gio::Cancellable::NONE, tell_failure(ui));
}

/// The status mark of an own message: symbols only, no words. One tick when
/// sent, two when delivered, two in the accent colour when read (or played).
/// Colours an icon (or the icon in a button) where the theme has coloured
/// icons: blue, green, yellow, orange, red, pink or teal (see `themes`).
pub fn tint(widget: &impl IsA<gtk::Widget>, color: &str) {
    widget.add_css_class(&format!("tint-{color}"));
}

/// Someone's name gets the same colour everywhere, with such a theme.
pub const SENDER_COLORS: usize = 7;

pub fn sender_class(ui: &crate::Ui, jid: &str) -> String {
    // Messages may name them by different addresses: one person.
    let jid = ui.backend.store().person(jid);
    format!("sender-{}", jid.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b.into())) % SENDER_COLORS)
}

/// A message's state: a tick in a circle once sent, a second circle in front
/// of the first once delivered, both filled once read. A clock while it is
/// sent, a warning if it could not be.
pub fn ticks(status: serpents_core::MessageStatus) -> gtk::Widget {
    use serpents_core::MessageStatus::*;
    /// Height of the circles, about that of the time beside them.
    const SIZE: i32 = 13;
    let (tooltip, class) = match status {
        Pending => (fl!("status-sending"), "pending"),
        Sent => (fl!("status-sent"), "sent"),
        Delivered => (fl!("status-delivered"), "delivered"),
        Read | Played => (fl!("status-read"), "read"),
        Failed => (fl!("status-not-sent"), "failed"),
    };
    let widget: gtk::Widget = match status {
        Pending | Failed => {
            let icon = gtk::Image::from_icon_name(if status == Pending { "document-open-recent-symbolic" } else { "dialog-warning-symbolic" });
            icon.set_pixel_size(SIZE);
            icon.upcast()
        }
        _ => {
            let circles = if status == Sent { 1 } else { 2 };
            let filled = matches!(status, Read | Played);
            let area = gtk::DrawingArea::builder().content_width(tick_width(SIZE, circles)).content_height(SIZE).build();
            area.set_draw_func(move |area, cr, width, height| draw_ticks(cr, area.color(), width, height, circles, filled));
            area.upcast()
        }
    };
    widget.set_valign(gtk::Align::Center);
    widget.add_css_class("ticks");
    widget.add_css_class(class);
    widget.set_tooltip_text(Some(&tooltip));
    widget.update_property(&[gtk::accessible::Property::Label(&tooltip)]);
    widget
}

/// Line width of the circles and ticks.
const TICK_LINE: f64 = 1.3;
/// How far the front circle stands beside the one behind it, in radii: with the
/// gap around it, it
/// covers half of it.
const TICK_SHIFT: f64 = 1.0;

fn tick_width(size: i32, circles: i32) -> i32 {
    let r = f64::from(size) / 2.0;
    (f64::from(size) + if circles > 1 { TICK_SHIFT * r + TICK_LINE } else { 0.0 }).ceil() as i32
}

fn draw_ticks(cr: &gtk::cairo::Context, color: gtk::gdk::RGBA, width: i32, height: i32, circles: i32, filled: bool) {
    use std::f64::consts::TAU;
    let r = f64::from(height) / 2.0 - TICK_LINE / 2.0;
    let cy = f64::from(height) / 2.0;
    let front = f64::from(width) - r - TICK_LINE / 2.0;
    cr.set_line_width(TICK_LINE);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    let paint = |cr: &gtk::cairo::Context| {
        cr.set_operator(gtk::cairo::Operator::Over);
        cr.set_source_rgba(color.red().into(), color.green().into(), color.blue().into(), color.alpha().into());
    };
    // The one behind first; the front one's place is cut out of it, with a gap.
    if circles > 1 {
        let back = front - TICK_SHIFT * r;
        paint(cr);
        cr.arc(back, cy, r, 0.0, TAU);
        let _ = if filled { cr.fill() } else { cr.stroke() };
        cr.set_operator(gtk::cairo::Operator::Clear);
        cr.arc(front, cy, r + TICK_LINE, 0.0, TAU);
        let _ = cr.fill();
    }
    paint(cr);
    cr.arc(front, cy, r, 0.0, TAU);
    let _ = if filled { cr.fill() } else { cr.stroke() };
    // The tick: drawn, or cut out of the filled circle.
    if filled {
        cr.set_operator(gtk::cairo::Operator::Clear);
    }
    cr.move_to(front - 0.45 * r, cy + 0.02 * r);
    cr.line_to(front - 0.12 * r, cy + 0.34 * r);
    cr.line_to(front + 0.45 * r, cy - 0.32 * r);
    let _ = cr.stroke();
}

/// The web and e-mail addresses in a text: as they are written, and where they lead.
pub fn links(text: &str) -> Vec<(String, String)> {
    let mut finder = linkify::LinkFinder::new();
    finder.url_must_have_scheme(false);
    finder.links(text).filter_map(|l| Some((l.as_str().to_string(), target(l.kind(), l.as_str())?))).collect()
}

/// Where an address in a text leads.
fn target(kind: &linkify::LinkKind, address: &str) -> Option<String> {
    match kind {
        linkify::LinkKind::Url if address.contains("://") => Some(address.to_string()),
        linkify::LinkKind::Url => Some(format!("https://{address}")),
        linkify::LinkKind::Email => Some(format!("mailto:{address}")),
        _ => None,
    }
}

/// Where a link leads that shows hidden text.
pub const SPOILER: &str = "spoiler:";

/// Pango markup for message text in its styles, with every web address (with or
/// without `https://`) and e-mail address made clickable. A label shows exactly `text`
/// from it, but hidden parts unreadable (and a link to [`SPOILER`]) unless `revealed`.
pub fn message_markup(text: &str, styles: &[StyledRange], revealed: bool) -> String {
    let mut finder = linkify::LinkFinder::new();
    finder.url_must_have_scheme(false);
    // Ranges from elsewhere: none that ends within a letter.
    let good = |s: &&StyledRange| s.start < s.end && text.is_char_boundary(s.start) && text.is_char_boundary(s.end);
    let styles: Vec<&StyledRange> = styles.iter().filter(good).collect();
    let mut out = String::with_capacity(text.len() + 16);
    for span in finder.spans(text) {
        let href = span.kind().and_then(|k| target(k, span.as_str()));
        // Pieces in which every letter has the same styles.
        let mut cuts: Vec<usize> = styles.iter().flat_map(|s| [s.start, s.end]).filter(|c| (span.start() + 1..span.end()).contains(c)).collect();
        cuts.extend([span.start(), span.end()]);
        cuts.sort_unstable();
        cuts.dedup();
        for piece in cuts.windows(2) {
            let (start, end) = (piece[0], piece[1]);
            let has = |style| styles.iter().any(|s| s.style == style && s.start <= start && end <= s.end);
            let hidden = has(TextStyle::Spoiler) && !revealed;
            let t = if hidden { serpents_core::without_spoilers(&text[start..end], &[StyledRange { start: 0, end: end - start, style: TextStyle::Spoiler }]) } else { text[start..end].to_string() };
            let mut t = glib::markup_escape_text(&t).to_string();
            for (style, tag) in [(TextStyle::Bold, "b"), (TextStyle::Italic, "i"), (TextStyle::Strikethrough, "s"), (TextStyle::Monospace, "tt")] {
                if has(style) {
                    t = format!("<{tag}>{t}</{tag}>");
                }
            }
            // Not where a hidden link leads either.
            let href = if hidden { Some(SPOILER) } else { href.as_deref() };
            out += &match href {
                Some(href) => format!("<a href=\"{}\">{t}</a>", glib::markup_escape_text(href)),
                None => t,
            };
        }
    }
    out
}

/// `child` at `width` × `height`, or less wide in a narrow window. A `GtkPicture`
/// asks for its picture's own size (a screenshot: 1600 px wide), and a size request
/// only sets the least it gets: the message bubble would grow to the picture's width.
pub fn fixed_size(child: &impl IsA<gtk::Widget>, width: i32, height: i32) -> gtk::Widget {
    crate::loose::Loose::shrink(child, width, height).upcast()
}

#[cfg(test)]
mod tests {
    use super::{cut, found_in, has_endless_word, message_markup, mute_choices, one_line, whole_line};
    use serpents_core::{StyledRange, TextStyle};

    fn linkify(text: &str) -> String {
        message_markup(text, &[], false)
    }

    #[test]
    fn very_long_texts() {
        let joke = "=".repeat(45_000);
        assert!(has_endless_word(&format!("so {joke}")) && !has_endless_word(&"word ".repeat(9_000)));
        assert_eq!((one_line(&joke).chars().count(), one_line("a\n b").as_str()), (501, "a b"));
        assert_eq!(found_in(&format!("{joke} needle {joke}"), "needle").matches('=').count(), 16 - 1 + 500 - 1);
        assert_eq!((cut("short", 10), cut(&joke, 3_000)), (5, 3_000));
        let long = "word ".repeat(9_000);
        assert_eq!(whole_line(&long), long.trim_end());
        assert_eq!(whole_line(&format!("see\n{joke} there")).chars().count(), 4 + 501 + 6);
        // At a space; never in the middle of a letter, or of a link.
        assert_eq!(cut("some words and more of them", 21), 20);
        assert_eq!(cut(&"é".repeat(30), 20), 40);
        let link = format!("https://example.org/{}", "a".repeat(100));
        assert_eq!(cut(&format!("{link} end"), 50), link.len());
    }

    #[test]
    fn styles_and_hidden_text() {
        let range = |start, end, style| StyledRange { start, end, style };
        let styled = |t, s: &[StyledRange]| message_markup(t, s, false);
        // Overlapping, and around a link.
        assert_eq!(
            styled("a <b> c", &[range(0, 5, TextStyle::Bold), range(2, 7, TextStyle::Italic)]),
            "<b>a </b><i><b>&lt;b&gt;</b></i><i> c</i>"
        );
        assert_eq!(styled("at x.org", &[range(3, 4, TextStyle::Monospace)]), "at <a href=\"https://x.org\"><tt>x</tt></a><a href=\"https://x.org\">.org</a>");
        let hidden = [range(3, 11, TextStyle::Spoiler)];
        let markup = message_markup("By é x.org!", &hidden, false);
        assert_eq!(markup, "By <a href=\"spoiler:\">▒ </a><a href=\"spoiler:\">▒▒▒▒▒</a>!");
        assert!(message_markup("By é x.org!", &hidden, true).contains("https://x.org"));
        // In the middle of a letter, or beyond the end.
        assert_eq!(styled("é", &[range(0, 1, TextStyle::Bold), range(0, 9, TextStyle::Bold)]), "é");
    }

    #[test]
    fn found_text_is_bold() {
        assert_eq!(found_in("Über\n<b> den", "ÜBER"), "<b>Über</b> &lt;b&gt; den");
        assert_eq!(found_in("none here", "x"), "none here");
        assert_eq!(found_in(&format!("{}needle end", "word ".repeat(8)), "Needle"), "…word word word <b>needle</b> end");
    }

    #[test]
    fn chats_mute_for_2_hours_8_hours_a_day_a_week_or_always() {
        crate::i18n::init();
        let ends: Vec<_> = mute_choices(1_000).iter().map(|(name, _, until)| (*name, *until)).collect();
        assert_eq!(
            ends,
            [
                ("mute-2h", 1_000 + 7_200),
                ("mute-8h", 1_000 + 28_800),
                ("mute-day", 1_000 + 86_400),
                ("mute-week", 1_000 + 604_800),
                ("mute-always", -1)
            ]
        );
        assert!(mute_choices(0).iter().all(|(_, label, _)| !label.is_empty() && !label.contains("mute-")));
    }

    #[test]
    fn links_are_marked_up() {
        assert_eq!(linkify("no links here"), "no links here");
        assert_eq!(linkify("see https://a.de/x?y=1&z=2."), "see <a href=\"https://a.de/x?y=1&amp;z=2\">https://a.de/x?y=1&amp;z=2</a>.");
        assert_eq!(linkify("(www.example.org)"), "(<a href=\"https://www.example.org\">www.example.org</a>)");
        assert_eq!(linkify("https://de.wikipedia.org/wiki/Foo_(Bar)"), "<a href=\"https://de.wikipedia.org/wiki/Foo_(Bar)\">https://de.wikipedia.org/wiki/Foo_(Bar)</a>");
        assert_eq!(linkify("a <b> & http://example.com/ z"), "a &lt;b&gt; &amp; <a href=\"http://example.com/\">http://example.com/</a> z");
        assert_eq!(linkify("mail me@example.de"), "mail <a href=\"mailto:me@example.de\">me@example.de</a>");
        assert_eq!(linkify("www. nothing"), "www. nothing");
    }
}
