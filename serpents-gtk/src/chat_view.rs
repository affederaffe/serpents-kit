//! Right pane: one conversation (or channel), its messages and the composer.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use serpents_core::backend::{Backend, Supported};
use serpents_core::media::AttachKind;
use serpents_core::info::ME;
use serpents_core::{ChatActivity, ChatKind, ChatMessage, Content, MsgKey, PinDuration, StyledRange};

use crate::composer::Composer;
use crate::{Ui, dialogs, util};
use crate::edit_bubble::EditBubble;
use crate::recorder::{Meter, Recorder};
use crate::row::Row;
use crate::slide::Slide;
use crate::i18n::fl;
use crate::icon_menu::Entry as MenuEntry;
use crate::message_line::MessageLine;

/// Messages put into the list on opening, and added per step when scrolling up.
/// GTK's ListView builds widgets for up to ~200 of its items, not just the visible
/// ones, so the model starts small and grows only as far as the user scrolls back.
/// A menu action on a chat (by JID).
type ChatHandler = fn(&Rc<Ui>, &str);
/// A menu action on one message.
type MessageHandler = Box<dyn Fn(&Rc<Ui>, &ChatMessage)>;

const PAGE: u32 = 40;
/// Read before and after a message that is shown out of the middle of a chat.
const AROUND: u32 = 20;
/// Rows shown at once when a chat opens; the rest of the page follows in
/// batches of [`ROW_BATCH`] between frames.
const FIRST_ROWS: usize = 8;
const ROW_BATCH: usize = 16;
/// Most model items (messages, day separators, top row) held at once. GTK's
/// ListView builds rows for about 200 items and estimates the height of the
/// rest; with rows of different heights that estimate keeps changing, and
/// touchpad scrolling then jumps up and down (GNOME/gtk#6344). So the model is
/// a window that always fits: scrolling up drops the newest, scrolling down
/// (back) drops the oldest, and both are read from the cache again on return.
const MAX_ENTRIES: u32 = 120;
/// More messages are read when so many screens are left of those in the list.
const AHEAD: f64 = 3.0;
/// Rows put into the list per frame while one scrolls.
const FEED: usize = 20;

/// Fetching older messages from the phone, shown in the list's top row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PhoneHistory {
    /// Nothing asked yet (or the last answer brought messages).
    Idle,
    /// Waiting for the phone; `attempt` 1 names the chat by its other address.
    Loading { attempt: u8 },
    /// No answer within the time limit (phone offline, or it ignored the request).
    NoAnswer,
    /// The phone could not be asked (e.g. no connection): not its fault.
    NotAsked,
    /// The phone answered without messages although it says more remain.
    NothingSent,
    /// More remain on the phone, but it does not share them with linked devices.
    PhoneOnly,
    /// The phone answered without anything older: the chat's beginning.
    Exhausted,
}

/// A text of more letters than this is shown in parts: [`BEGINNING`] first, then [`MORE`]
/// with every click. Laying out a row takes the longer the more text it has, and it is
/// done often.
const LONG: usize = 5_000;
const BEGINNING: usize = 3_000;
const MORE: usize = 10_000;

/// How long to wait for the phone before trying the other address, then giving up.
const PHONE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// One row of the message list.
enum Entry {
    /// "Load older messages": more from the cache or, when it is exhausted, from the phone.
    Older,
    /// A spinner while the chat's messages load (just after opening it).
    Loading,
    /// A day separator.
    Day(String),
    Message(Box<ChatMessage>),
}
/// Who is typing (or recording) in one chat: sender → activity, until when.
type Typers = HashMap<String, (ChatActivity, i64)>;

const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

pub struct ChatView {
    pub root: adw::ToolbarView,
    pub header: adw::HeaderBar,
    /// To the chat list, where only one of the two is shown.
    pub back: gtk::Button,
    title: ChatTitle,
    header_avatar: gtk::Box,
    call_button: gtk::Button,
    video_button: gtk::Button,
    info_button: gtk::Button,
    /// In the title bar only where there is room: the avatar, and the button to the
    /// chat's info, which is in the menu, too.
    pub roomy: [gtk::Box; 2],
    menu_button: gtk::MenuButton,
    /// The chat that its menu is for.
    menu_of: RefCell<Option<String>>,
    /// What is in it.
    menu: Rc<RefCell<Vec<MenuEntry>>>,
    /// Whether the open chat's person is blocked, once that is known.
    blocked: RefCell<Option<(String, bool)>>,
    stack: gtk::Stack,
    /// The message list's model; [`ChatView::view`] builds widgets only for visible rows.
    model: gio::ListStore,
    view: gtk::ListView,
    channel_list: gtk::ListBox,
    banner: gtk::Revealer,
    /// The pinned messages, above the others.
    pins: Rc<crate::pin_bar::PinBar>,
    /// Below the messages: where one writes, and what belongs to that.
    pub bottom: gtk::Box,
    /// Behind the messages; `themes` says what.
    pub backdrop: crate::backdrop::Backdrop,
    banner_title: gtk::Label,
    banner_text: gtk::Label,
    entry: Composer,
    record: gtk::Button,
    /// Around it: it slides to the other end of the text box while recording.
    record_place: Slide,
    /// What there is to add to a message; not while recording.
    tools: gtk::Box,
    /// In the place of the text box while recording.
    meter: Meter,
    /// Ends a recording without sending it.
    discard: gtk::Button,
    composer: gtk::Box,
    /// The commands of the menu for files.
    composer_actions: gio::SimpleActionGroup,
    /// Where files can be dropped, and what says so.
    drop_area: gtk::Box,
    drop_hint: gtk::Label,
    /// Files that go with the next message.
    tray: Rc<crate::tray::Tray>,
    /// In place of the composer while a stranger's request is open.
    request: Request,
    sticker_button: gtk::MenuButton,
    /// Message id → its model item, for updates in place.
    rows: RefCell<HashMap<String, glib::BoxedAnyObject>>,
    /// Older messages are being added from the cache; ignore further edge hits.
    loading_older: Cell<bool>,
    /// Rows read already, which get into the list a few per frame: above and below it.
    coming_older: RefCell<VecDeque<glib::BoxedAnyObject>>,
    coming_newer: RefCell<VecDeque<glib::BoxedAnyObject>>,
    /// Whether rows are being put in, frame by frame.
    feeding: Cell<bool>,
    /// By message: how many letters of a long text are shown.
    read_on: RefCell<HashMap<String, usize>>,
    /// With `coming_newer`, the list gets to the newest message.
    newer_to_end: Cell<bool>,
    coast: std::cell::OnceCell<Rc<crate::coast::Coast>>,
    /// The chat was opened, but not yet with the window in front.
    opened_unseen: Cell<bool>,
    /// Newer messages are being added back from the cache.
    loading_newer: Cell<bool>,
    /// The list ends with the chat's newest message (not trimmed off below).
    at_end: Rc<Cell<bool>>,
    /// The view is at the very bottom, and follows new messages.
    following: Rc<Cell<bool>>,
    scroll: Rc<Cell<u64>>,
    to_bottom: gtk::Button,
    jump: gtk::Revealer,
    /// How many messages wait below, on the button that goes there.
    unread: Rc<Cell<u32>>,
    unread_badge: gtk::Label,
    /// Bumped per chat opened: results of a background query for an earlier
    /// chat are dropped.
    load_generation: Cell<u64>,
    /// Older messages from the phone, and a counter that voids stale timeouts.
    phone: Cell<PhoneHistory>,
    phone_generation: Cell<u64>,
    /// The freshly filled list has been scrolled to its end; until then the
    /// scroll position is meaningless and must not trigger loading.
    settled: Rc<Cell<bool>>,
    current: RefCell<Option<String>>,
    reply_to: RefCell<Option<MsgKey>>,
    /// The message being edited has its own text box.
    editing: RefCell<glib::WeakRef<EditBubble>>,
    /// What is being recorded, and for which chat.
    recorder: RefCell<Option<(Recorder, String)>>,
    /// Our own typing: the chat we told we are typing, and when we last did.
    typing_to: RefCell<Option<(String, i64)>>,
    /// Tells that chat we stopped, once typing has paused for a while.
    typing_pause: RefCell<Option<glib::SourceId>>,
    /// Text put into the composer by the app (a draft), not typed.
    composer_quiet: Cell<bool>,
    /// Who is typing (or recording) where: chat → sender → activity, until when.
    typing: RefCell<HashMap<String, Typers>>,
    /// The header's line when nobody is typing: online / last seen, or the
    /// chat's own (disappearing messages).
    presence_line: RefCell<String>,
    info_line: RefCell<String>,
    /// For the header's typing line (names of group members).
    title_ui: RefCell<Option<std::rc::Weak<Ui>>>,
    view_once: Cell<bool>,
    send: gtk::Button,
    /// Sender names are being re-read (and should be again once done).
    names_refreshing: Cell<bool>,
    names_again: Cell<bool>,
    sender_labels: RefCell<HashMap<String, (String, Option<String>)>>,
}

/// Someone unknown wrote: talk to them, or not?
struct Request {
    root: gtk::Box,
    text: gtk::Label,
    accept: gtk::Button,
    delete: gtk::Button,
    block: gtk::Button,
}

impl Request {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.set_margin_start(18);
        root.set_margin_end(18);
        root.set_margin_top(12);
        root.set_margin_bottom(18);
        root.set_visible(false);
        let text = gtk::Label::new(None);
        text.set_wrap(true);
        text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        text.set_justify(gtk::Justification::Center);
        text.set_max_width_chars(60);
        root.append(&text);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_halign(gtk::Align::Center);
        let button = |label: String, class: &str| {
            let b = gtk::Button::with_label(&label);
            b.add_css_class("pill");
            b.add_css_class(class);
            row.append(&b);
            b
        };
        let block = button(fl!("block"), "destructive-action");
        let delete = button(fl!("delete"), "flat");
        let accept = button(fl!("request-accept"), "suggested-action");
        root.append(&row);
        Self { root, text, accept, delete, block }
    }

    fn show(&self, visible: bool, name: &str, kind: ChatKind) {
        self.root.set_visible(visible);
        if visible {
            let text = if kind == ChatKind::Group { fl!("request-group", name = name) } else { fl!("request-person", name = name) };
            self.text.set_label(&text);
        }
    }

    fn connect(&self, ui: &Rc<Ui>) {
        #[derive(Clone, Copy, PartialEq)]
        enum Answer {
            Accept,
            Delete,
            Block,
        }
        for (button, answer) in [(&self.accept, Answer::Accept), (&self.delete, Answer::Delete), (&self.block, Answer::Block)] {
            button.connect_clicked(glib::clone!(
                #[weak] ui,
                move |_| {
                    let Some(chat) = ui.chat.current() else { return };
                    ui.spawn(glib::clone!(
                        #[strong(rename_to = backend)] ui.backend,
                        async move {
                            let requests = backend.requests().supported()?;
                            match answer {
                                Answer::Accept => requests.accept_request(&chat).await,
                                _ => requests.decline_request(&chat, answer == Answer::Block).await,
                            }
                        }
                    ), move |ui, _| {
                        if answer != Answer::Accept {
                            ui.chat.close(ui);
                        }
                    });
                }
            ));
        }
    }
}

/// Left-aligned chat name with a status line below it (hidden when empty).
struct ChatTitle {
    root: gtk::Box,
    title: gtk::Label,
    subtitle: gtk::Label,
}

impl ChatTitle {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_valign(gtk::Align::Center);
        root.set_margin_start(4);
        let title = gtk::Label::new(None);
        title.add_css_class("heading");
        let subtitle = gtk::Label::new(None);
        subtitle.add_css_class("caption");
        subtitle.add_css_class("dim-label");
        subtitle.set_visible(false);
        for l in [&title, &subtitle] {
            l.set_xalign(0.0);
            l.set_single_line_mode(true);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            root.append(l);
        }
        Self { root, title, subtitle }
    }

    fn set_title(&self, text: &str) {
        self.title.set_label(text);
        self.title.set_tooltip_text(Some(text));
    }

    fn set_subtitle(&self, text: &str) {
        self.subtitle.set_label(text);
        self.subtitle.set_visible(!text.is_empty());
    }
}

impl ChatView {
    /// Only with what `backend` can do.
    pub fn new(backend: &dyn Backend) -> Self {
        let title = ChatTitle::new();
        title.set_title(crate::app_name());
        let header = adw::HeaderBar::new();
        // Name and status sit left, next to the avatar, not centred.
        header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let header_avatar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        // A box around it: whether there is something to show is decided within.
        let roomy = [gtk::Box::default(), gtk::Box::default()];
        roomy[0].append(&header_avatar);
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.set_tooltip_text(Some(&fl!("back")));
        header.pack_start(&back);
        header.pack_start(&roomy[0]);
        header.pack_start(&title.root);
        let call_button = gtk::Button::from_icon_name("call-start-symbolic");
        call_button.set_tooltip_text(Some(&fl!("voice-call")));
        let video_button = gtk::Button::from_icon_name("camera-video-symbolic");
        video_button.set_tooltip_text(Some(&fl!("video-call")));
        let info_button = gtk::Button::from_icon_name("help-about-symbolic");
        info_button.set_tooltip_text(Some(&fl!("chat-info")));
        // Without an open chat, there is nothing in it.
        let menu_button = gtk::MenuButton::builder().icon_name("view-more-symbolic").sensitive(false).build();
        let menu: Rc<RefCell<Vec<MenuEntry>>> = Rc::default();
        // Its widgets are made when it is opened.
        menu_button.set_create_popup_func(glib::clone!(
            #[strong] menu,
            move |b| {
                if b.popover().is_none() {
                    b.set_popover(Some(&crate::icon_menu::popover(&menu.borrow())));
                }
            }
        ));
        for b in [&call_button, &video_button] {
            b.set_visible(backend.calls().is_some());
        }
        util::tint(&call_button, "green");
        util::tint(&video_button, "pink");
        util::tint(&info_button, "blue");
        // Nobody to call or look at until a chat is opened.
        for b in [&call_button, &video_button, &info_button] {
            b.set_sensitive(false);
        }
        header.pack_end(&menu_button);
        roomy[1].append(&info_button);
        header.pack_end(&roomy[1]);
        header.pack_end(&video_button);
        header.pack_end(&call_button);

        // A recycling list: the model holds every loaded message, the view
        // builds (and reuses) widgets only for the rows on screen.
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let view = gtk::ListView::new(Some(gtk::NoSelection::new(Some(model.clone()))), None::<gtk::ListItemFactory>);
        view.add_css_class("background");
        view.add_css_class("message-list");
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_vexpand(true);
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        // The threshold too: below it, the width would depend on how narrow the
        // rows can get, and change while they are added.
        let clamp = adw::ClampScrollable::builder().maximum_size(900).tightening_threshold(900).child(&view).build();
        scroller.set_child(Some(&clamp));

        // Reply / edit banner above the composer: the quoted message in a frame,
        // as it will appear in the reply.
        let banner_title = gtk::Label::new(None);
        banner_title.add_css_class("quote-sender");
        banner_title.add_css_class("caption-heading");
        let banner_text = gtk::Label::new(None);
        banner_text.add_css_class("dim-label");
        banner_text.add_css_class("caption");
        for l in [&banner_title, &banner_text] {
            l.set_xalign(0.0);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.set_single_line_mode(true);
        }
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 1);
        frame.add_css_class("quote");
        frame.add_css_class("composer-quote");
        frame.set_hexpand(true);
        frame.append(&banner_title);
        frame.append(&banner_text);
        let cancel = gtk::Button::from_icon_name("window-close-symbolic");
        cancel.add_css_class("flat");
        cancel.add_css_class("circular");
        cancel.set_valign(gtk::Align::Center);
        cancel.set_tooltip_text(Some(&fl!("cancel")));
        let banner_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        banner_box.set_margin_start(12);
        banner_box.set_margin_end(12);
        banner_box.set_margin_top(6);
        banner_box.append(&frame);
        banner_box.append(&cancel);
        let banner = gtk::Revealer::builder().child(&banner_box).build();

        // Composer.
        let attach_menu = gio::Menu::new();
        for (label, action, there) in [
            (fl!("attach-media"), "composer.media", true),
            (fl!("attach-view-once"), "composer.view-once", true),
            (fl!("attach-document"), "composer.document", true),
            (fl!("attach-audio"), "composer.audio", true),
            (fl!("attach-sticker"), "composer.sticker", backend.stickers().is_some()),
            (fl!("attach-gif"), "composer.gif", true),
            (fl!("attach-contact"), "composer.contact", backend.contact_cards().is_some()),
            (fl!("attach-location"), "composer.location", backend.locations().is_some()),
            (fl!("attach-poll"), "composer.poll", backend.polls().is_some()),
            (fl!("attach-event"), "composer.event", backend.events().is_some()),
        ] {
            if there {
                attach_menu.append(Some(&label), Some(action));
            }
        }
        let attach = gtk::MenuButton::builder().icon_name("mail-attachment-symbolic").menu_model(&attach_menu).tooltip_text(fl!("attach")).build();
        let emoji_chooser = gtk::EmojiChooser::new();
        let emoji = gtk::MenuButton::builder().icon_name("face-smile-symbolic").popover(&emoji_chooser).tooltip_text(fl!("emoji")).build();
        let sticker_button = gtk::MenuButton::builder().icon_name(crate::stickers::icon()).tooltip_text(fl!("stickers")).visible(backend.stickers().is_some()).build();
        let entry = Composer::new(&fl!("type-a-message"));
        let record = gtk::Button::builder().icon_name("audio-input-microphone-symbolic").tooltip_text(fl!("record-voice-message")).build();
        let record_place = Slide::new(&record);
        let meter = Meter::new();
        let discard = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text(fl!("discard-recording")).visible(false).build();
        discard.add_css_class("circular");
        let send = gtk::Button::from_icon_name(&crate::icon("send"));
        send.add_css_class("suggested-action");
        send.add_css_class("circular");
        util::tint(&attach, "teal");
        util::tint(&emoji, "yellow");
        util::tint(&sticker_button, "pink");
        util::tint(&record, "red");
        let composer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        composer.set_margin_start(12);
        composer.set_margin_end(12);
        composer.add_css_class("composer");
        // Before the menu button gets in: GTK finds the commands of a menu only in
        // what was around it from the beginning.
        let composer_actions = gio::SimpleActionGroup::new();
        composer.insert_action_group("composer", Some(&composer_actions));
        let tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for w in [tools.upcast_ref::<gtk::Widget>(), entry.root.upcast_ref(), meter.root.upcast_ref(), record_place.upcast_ref(), discard.upcast_ref(), send.upcast_ref()] {
            // Buttons stay at the bottom while the text box grows.
            if w != entry.root.upcast_ref::<gtk::Widget>() {
                w.set_valign(gtk::Align::End);
            }
            composer.append(w);
        }
        for w in [attach.upcast_ref::<gtk::Widget>(), emoji.upcast_ref(), sticker_button.upcast_ref()] {
            tools.append(w);
        }
        let bottom = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bottom.append(&banner);
        let tray = crate::tray::Tray::new();
        bottom.append(&tray.root);
        bottom.append(&composer);
        let request = Request::new();
        bottom.append(&request.root);

        let chat_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        // Scrolled away from the newest message: a floating button jumps back.
        let to_bottom = gtk::Button::from_icon_name("go-bottom-symbolic");
        let at_end = Rc::new(Cell::new(true));
        for c in ["circular", "jump-to-bottom"] {
            to_bottom.add_css_class(c);
        }
        to_bottom.set_tooltip_text(Some(&fl!("jump-to-newest")));
        let following = Rc::new(Cell::new(true));
        let unread = Rc::new(Cell::new(0));
        let unread_badge = gtk::Label::new(None);
        unread_badge.add_css_class("unread-badge");
        unread_badge.add_css_class("numeric");
        unread_badge.set_halign(gtk::Align::Center);
        unread_badge.set_valign(gtk::Align::Start);
        unread_badge.set_can_target(false);
        unread_badge.set_visible(false);
        // The number sits on the button's upper edge.
        to_bottom.set_margin_top(10);
        let with_badge = gtk::Overlay::new();
        with_badge.set_child(Some(&to_bottom));
        with_badge.add_overlay(&unread_badge);
        let jump = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .child(&with_badge)
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .margin_end(18)
            .margin_bottom(18)
            .can_target(false)
            .build();
        let list_area = gtk::Overlay::new();
        // A theme's background colour and picture, or the chat's own.
        let backdrop = crate::backdrop::Backdrop::new();
        list_area.set_child(Some(&backdrop.widget));
        list_area.add_overlay(&scroller);
        list_area.set_measure_overlay(&scroller, true);
        list_area.add_overlay(&jump);
        // While files are dragged over the chat.
        let drop_hint = gtk::Label::builder().label(fl!("drop-to-attach")).wrap(true).justify(gtk::Justification::Center).visible(false).can_target(false).build();
        drop_hint.add_css_class("drop-hint");
        drop_hint.add_css_class("title-2");
        list_area.add_overlay(&drop_hint);
        // Whatever comes: the title bar's buttons stay in the window.
        let pins = crate::pin_bar::PinBar::new();
        chat_box.append(&pins.root);
        chat_box.append(&crate::loose::Loose::cut(&list_area));
        {
            let adj = scroller.vadjustment();
            let update = glib::clone!(
                #[weak] jump,
                #[strong] at_end,
                #[strong] following,
                #[strong] unread,
                move |adj: &gtk::Adjustment| {
                    show_jump(&jump, adj, at_end.get(), following.get(), unread.get());
                }
            );
            // Less room for the messages (a taller text box, a smaller window)
            // is taken at their bottom: they move up with it, as far as it reaches.
            let seen = Rc::new(Cell::new((adj.value(), adj.page_size())));
            adj.connect_page_size_notify(glib::clone!(
                #[strong] seen,
                move |adj| {
                    let (value, page) = seen.get();
                    seen.set((value, adj.page_size()));
                    adj.set_value(value + page - adj.page_size());
                }
            ));
            adj.connect_changed(glib::clone!(
                #[strong] seen,
                move |adj| seen.set((adj.value(), adj.page_size()))
            ));
            let s = seen;
            adj.connect_value_changed(glib::clone!(
                #[strong] update,
                #[strong] at_end,
                #[strong] following,
                move |a| {
                    s.set((a.value(), a.page_size()));
                    following.set(at_end.get() && below(a) <= AT_BOTTOM);
                    update(a);
                }
            ));
            adj.connect_changed(move |a| update(a));
        }
        chat_box.append(&bottom);

        let channel_list = gtk::ListBox::new();
        channel_list.set_selection_mode(gtk::SelectionMode::None);
        channel_list.add_css_class("boxed-list");
        let channel_scroller = gtk::ScrolledWindow::new();
        channel_scroller.set_vexpand(true);
        let channel_clamp = adw::Clamp::builder().maximum_size(700).child(&channel_list).margin_top(12).margin_bottom(12).build();
        channel_scroller.set_child(Some(&channel_clamp));

        let stack = gtk::Stack::new();
        stack.add_named(
            &adw::StatusPage::builder()
                .icon_name(crate::app().id)
                .title(crate::app_name())
                .description(format!("{}\n{}", fl!("empty-state"), (crate::app().texts.empty_note)()))
                .build(),
            Some("empty"),
        );
        stack.add_named(&chat_box, Some("chat"));
        stack.add_named(&channel_scroller, Some("channel"));

        let root = adw::ToolbarView::new();
        root.add_top_bar(&header);
        root.set_content(Some(&stack));

        let view = Self {
            root,
            header,
            back,
            title,
            header_avatar,
            call_button,
            video_button,
            info_button,
            roomy,
            menu_button,
            stack,
            model,
            view,
            channel_list,
            banner,
            pins,
            bottom,
            backdrop,
            banner_title,
            banner_text,
            entry,
            record,
            record_place,
            tools,
            meter,
            discard,
            composer,
            composer_actions,
            drop_area: chat_box.clone(),
            drop_hint,
            tray,
            sticker_button,
            rows: RefCell::new(HashMap::new()),
            loading_older: Cell::new(false),
            coming_older: RefCell::default(),
            coming_newer: RefCell::default(),
            feeding: Cell::new(false),
            read_on: Default::default(),
            newer_to_end: Cell::new(false),
            coast: std::cell::OnceCell::new(),
            opened_unseen: Cell::new(false),
            loading_newer: Cell::new(false),
            at_end,
            following,
            scroll: Rc::default(),
            to_bottom,
            jump,
            unread,
            unread_badge,
            load_generation: Cell::new(0),
            phone: Cell::new(PhoneHistory::Idle),
            phone_generation: Cell::new(0),
            settled: Rc::new(Cell::new(false)),
            current: RefCell::new(None),
            reply_to: RefCell::new(None),
            editing: RefCell::default(),
            recorder: RefCell::new(None),
            typing_to: RefCell::new(None),
            typing_pause: RefCell::new(None),
            composer_quiet: Cell::new(false),
            typing: RefCell::default(),
            presence_line: RefCell::default(),
            info_line: RefCell::default(),
            title_ui: RefCell::new(None),
            request,
            view_once: Cell::new(false),
            menu_of: RefCell::new(None),
            menu,
            blocked: RefCell::default(),
            send,
            names_refreshing: Cell::new(false),
            names_again: Cell::new(false),
            sender_labels: RefCell::default(),
        };
        cancel.connect_clicked(glib::clone!(
            #[strong(rename_to = banner)] view.banner,
            move |_| banner.set_reveal_child(false)
        ));
        emoji_chooser.connect_emoji_picked(glib::clone!(
            #[strong(rename_to = entry)] view.entry,
            move |_, e| entry.insert(e)
        ));
        view
    }

    pub fn connect(&self, ui: &Rc<Ui>) {
        self.connect_message_list(ui);
        self.request.connect(ui);
        crate::drop::connect(ui, &self.drop_area, &self.drop_hint);
        crate::drop::connect_paste(ui, self.entry.view());
        crate::stickers::attach_panel(ui, &self.sticker_button);
        self.pins.connect(ui);
        self.entry.connect_send(glib::clone!(
            #[strong] ui,
            move || ui.chat.send_current(&ui)
        ));
        self.send.connect_clicked(glib::clone!(
            #[strong] ui,
            move |_| ui.chat.send_current(&ui)
        ));
        self.entry.connect_changed(glib::clone!(
            #[strong] ui,
            move |e| {
                if ui.chat.current().is_none() {
                    return;
                }
                if ui.chat.composer_quiet.get() {
                    return;
                }
                if e.text().is_empty() {
                    ui.chat.stop_typing(&ui);
                } else {
                    ui.chat.typed(&ui);
                }
            }
        ));
        self.record.connect_clicked(glib::clone!(
            #[strong] ui,
            move |_| ui.chat.start_recording(&ui)
        ));
        self.discard.connect_clicked(glib::clone!(
            #[strong] ui,
            move |_| ui.chat.discard_recording(&ui)
        ));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[strong] ui,
            move |_, key, _, _| {
                if key != gtk::gdk::Key::Escape || ui.chat.recorder.borrow().is_none() {
                    return glib::Propagation::Proceed;
                }
                ui.chat.discard_recording(&ui);
                glib::Propagation::Stop
            }
        ));
        self.composer.add_controller(keys);
        self.call_button.connect_clicked(glib::clone!(
            #[strong] ui,
            move |_| {
                if let Some(jid) = ui.chat.current() {
                    dialogs::start_call(&ui, &jid);
                }
            }
        ));
        self.video_button.connect_clicked(glib::clone!(
            #[strong] ui,
            move |_| {
                if let Some(jid) = ui.chat.current() {
                    dialogs::start_video_call(&ui, &jid);
                }
            }
        ));
        self.menu_button.connect_active_notify(glib::clone!(
            #[weak] ui,
            move |b| {
                if !b.is_active() {
                    // Later: what was chosen in it is still to be done.
                    glib::idle_add_local_once(move || ui.chat.refresh_header(&ui));
                }
            }
        ));
        self.info_button.connect_clicked(glib::clone!(
            #[strong] ui,
            move |_| {
                if let Some(jid) = ui.chat.current() {
                    dialogs::chat_info(&ui, &jid);
                }
            }
        ));
        let banner = self.banner.clone();
        banner.connect_reveal_child_notify(glib::clone!(
            #[strong] ui,
            move |b| {
                if !b.reveals_child() {
                    let marked = ui.chat.marked();
                    ui.chat.reply_to.replace(None);
                    ui.chat.refresh_marked(&ui, marked.as_ref(), None);
                }
            }
        ));

        // Composer attachments.
        let group = &self.composer_actions;
        let file_kinds: [(&str, AttachKind, bool); 6] = [
            ("media", AttachKind::Media, false),
            ("view-once", AttachKind::Media, true),
            ("document", AttachKind::Document, false),
            ("audio", AttachKind::Audio, false),
            ("sticker", AttachKind::Sticker, false),
            ("gif", AttachKind::Gif, false),
        ];
        for (name, kind, once) in file_kinds {
            let a = gio::SimpleAction::new(name, None);
            a.connect_activate(glib::clone!(
                #[strong] ui,
                move |_, _| {
                    ui.chat.view_once.set(once);
                    ui.chat.pick_and_send(&ui, kind);
                }
            ));
            group.add_action(&a);
        }
        let simple: [(&str, ChatHandler); 4] = [
            ("contact", dialogs::send_contact),
            ("location", dialogs::send_location),
            ("poll", dialogs::create_poll),
            ("event", dialogs::create_event),
        ];
        for (name, f) in simple {
            let a = gio::SimpleAction::new(name, None);
            a.connect_activate(glib::clone!(
                #[strong] ui,
                move |_, _| {
                    if let Some(jid) = ui.chat.current() {
                        f(&ui, &jid);
                    }
                }
            ));
            group.add_action(&a);
        }
    }

    pub fn current(&self) -> Option<String> {
        self.current.borrow().clone()
    }

    /// A message of `chat` changed, or went: perhaps it was pinned.
    pub fn pins_changed(&self, ui: &Rc<Ui>, chat: &str) {
        if self.current().as_deref() == Some(chat) {
            self.pins.refresh(ui, Some(chat));
        }
    }

    pub fn open(&self, ui: &Rc<Ui>, jid: &str) {
        self.open_chat(ui, jid, None);
    }

    /// Opens a chat at one of its messages: its id and time.
    pub fn open_at(&self, ui: &Rc<Ui>, jid: &str, id: &str, ts: i64) {
        self.open_chat(ui, jid, Some((id, ts)));
    }

    fn open_chat(&self, ui: &Rc<Ui>, jid: &str, at: Option<(&str, i64)>) {
        // The chat left keeps what was typed; the one opened gets its own back.
        if self.current().as_deref() != Some(jid) {
            self.stop_typing(ui);
            // The last chat's "online" is not this one's.
            self.presence_line.replace(String::new());
        }
        let previous = self.current.replace(Some(jid.to_string()));
        if previous.as_deref() != Some(jid) {
            self.read_on.borrow_mut().clear();
            if let Some(prev) = &previous {
                self.save_draft(ui, prev);
                // Its row shows the draft now that the chat is closed.
                ui.sidebar.refresh_row(ui, prev);
            }
            self.leave_chat(ui);
            self.banner.set_reveal_child(false);
            self.load_draft(ui, jid);
            self.tray.show(Some(jid));
            ui.sidebar.refresh_row(ui, jid);
            ui.sidebar.chat_opened(ui, jid, previous.as_deref());
        }
        // However it was opened, the chat list highlights it.
        ui.sidebar.select_current(ui);
        self.banner.set_reveal_child(false);
        ui.themes.show_chat(ui, Some(jid));
        self.pins.refresh(ui, Some(jid));
        self.stack.set_visible_child_name("chat");
        let callable = dialogs::can_call(ui, jid);
        self.call_button.set_visible(callable);
        self.video_button.set_visible(callable);
        self.info_button.set_visible(crate::chat_info::has(ui, jid));
        self.menu_button.set_visible(true);
        for b in [&self.call_button, &self.video_button, &self.info_button] {
            b.set_sensitive(true);
        }
        self.refresh_header(ui);
        match at {
            Some((id, ts)) => self.show_message(ui, id, ts, previous.as_deref() == Some(jid)),
            None => self.reload_messages(ui),
        }
        ui.panes.set_show_content(true);
        self.opened_unseen.set(true);
        self.mark_seen(ui);
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[to_owned] jid,
            async move {
                if backend.store().kind_of(&jid) == ChatKind::Direct {
                    let _ = backend.subscribe_presence(&jid).await;
                }
            }
        ));
        // From a search, the keys stay with the list of what was found.
        if at.is_none() {
            self.entry.grab_focus();
        }
    }

    /// Shows one message of the open chat in the middle of the view, and marks
    /// it for a moment. If it is not in the list (`loaded`: that holds this
    /// chat's messages), the messages around it are read into it.
    fn show_message(&self, ui: &Rc<Ui>, id: &str, ts: i64, loaded: bool) {
        if loaded && self.rows.borrow().get(id).is_some_and(|obj| self.position_of(obj).is_some()) {
            return self.scroll_to_message(id);
        }
        let Some(jid) = self.current() else { return };
        self.loading_older.set(false);
        self.loading_newer.set(false);
        self.phone_generation.set(self.phone_generation.get() + 1);
        self.settled.set(false);
        self.following.set(false);
        let generation = self.load_generation.get() + 1;
        self.load_generation.set(generation);
        let store = ui.backend.shared_store();
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            #[to_owned] id,
            async move {
                let job = gio::spawn_blocking(move || {
                    // Those of the same second are in the second part.
                    let before = store.messages(&jid, AROUND, Some(ts)).unwrap_or_default();
                    let after = store.messages_after(&jid, AROUND, ts).unwrap_or_default();
                    let reached_end = after.len() < AROUND as usize;
                    (with_days(before.into_iter().chain(after).collect()), reached_end, store.history_complete(&jid))
                });
                let Ok((messages, reached_end, complete)) = job.await else { return };
                let chat = &ui.chat;
                if chat.load_generation.get() != generation {
                    return; // another chat was opened meanwhile
                }
                chat.phone.set(if complete { PhoneHistory::Exhausted } else { PhoneHistory::Idle });
                chat.at_end.set(reached_end);
                chat.forget_rows();
                let mut items = chat.entries_for(&messages);
                items.insert(0, glib::BoxedAnyObject::new(Entry::Older));
                chat.model.splice(0, chat.model.n_items(), &items);
                chat.scroll_to_message(&id);
            }
        ));
    }

    /// Scrolls until a message in the list is in the middle of the view (or as
    /// near as the list's ends let it be).
    fn scroll_to_message(&self, id: &str) {
        let Some(pos) = self.rows.borrow().get(id).and_then(|obj| self.position_of(obj)) else { return };
        let scroll = self.new_scroll();
        self.view.scroll_to(pos, gtk::ListScrollFlags::NONE, None);
        // The list knows a row's place and height only once it is laid out.
        let (frames, steady) = (Cell::new(0), Cell::new(0));
        self.view.add_tick_callback(glib::clone!(
            #[strong(rename_to = settled)] self.settled,
            #[to_owned] id,
            move |view, _| {
                if !scroll.is_current() {
                    return glib::ControlFlow::Break;
                }
                frames.set(frames.get() + 1);
                let place = row_of(view, &id).and_then(|row| Some((row.compute_bounds(view)?, row)));
                let Some(((bounds, row), adj)) = place.zip(view.vadjustment()) else {
                    view.scroll_to(pos, gtk::ListScrollFlags::NONE, None);
                    return if frames.get() < 30 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break };
                };
                // A message taller than the view: its beginning.
                let (top, height) = (f64::from(bounds.y()), f64::from(bounds.height()));
                let wanted = adj.value() + top - ((adj.page_size() - height) / 2.0).max(0.0);
                let wanted = wanted.clamp(adj.lower(), (adj.upper() - adj.page_size()).max(adj.lower()));
                if (wanted - adj.value()).abs() < 2.0 {
                    steady.set(steady.get() + 1);
                } else {
                    steady.set(0);
                    adj.set_value(wanted);
                }
                if steady.get() < 3 && frames.get() < 30 {
                    return glib::ControlFlow::Continue;
                }
                settled.set(true);
                row.add_css_class("found");
                glib::timeout_add_local_once(std::time::Duration::from_millis(1500), glib::clone!(
                    #[weak] row,
                    move || {
                        row.remove_css_class("found");
                    }
                ));
                glib::ControlFlow::Break
            }
        ));
    }

    /// A new scrolling by code ends the one before.
    fn new_scroll(&self) -> Scroll {
        self.scroll.set(self.scroll.get() + 1);
        if let Some(coast) = self.coast.get() {
            coast.stop();
        }
        Scroll { number: self.scroll.get(), newest: self.scroll.clone() }
    }

    pub fn focus_composer(&self) {
        if self.current().is_some() {
            self.entry.grab_focus();
        }
    }

    /// A chat was deleted: if it is the open one, back to the start page. What was
    /// typed and what waits there to be sent goes with it.
    pub fn forget(&self, ui: &Rc<Ui>, jid: &str) {
        if self.current().as_deref() != Some(jid) {
            return;
        }
        self.stop_typing(ui);
        self.tray.take();
        self.composer_quiet.set(true);
        self.entry.set_text("");
        self.composer_quiet.set(false);
        self.close(ui);
    }

    /// Back to the start page, as before any chat was opened.
    pub fn close(&self, ui: &Rc<Ui>) {
        let Some(chat) = self.current.take() else { return };
        ui.sidebar.leave_search(ui);
        self.save_draft(ui, &chat);
        self.leave_chat(ui);
        self.reply_to.replace(None);
        self.banner.set_reveal_child(false);
        self.entry.set_text("");
        self.tray.show(None);
        self.reload_messages(ui);
        ui.themes.show_chat(ui, None);
        self.stack.set_visible_child_name("empty");
        self.presence_line.replace(String::new());
        self.info_line.replace(String::new());
        self.title.set_title(crate::app_name());
        self.title.set_subtitle("");
        while let Some(c) = self.header_avatar.first_child() {
            self.header_avatar.remove(&c);
        }
        for b in [&self.call_button, &self.video_button, &self.info_button] {
            b.set_sensitive(false);
        }
        self.set_menu(vec![]);
        ui.panes.set_show_content(false);
    }

    pub fn refresh_header(&self, ui: &Rc<Ui>) {
        let Some(jid) = self.current() else { return };
        if ui.backend.store().kind_of(&jid) == ChatKind::Newsletter {
            return;
        }
        // Nobody written to yet (from the address book): everything in the
        // header is theirs all the same, not the last chat's.
        let chat = ui.backend.store().chat(&jid).ok().flatten().unwrap_or_else(|| serpents_core::ChatSummary::without_messages(&jid));
        self.show_unread(chat.unread);
        let name = crate::sidebar::display_name(ui, &chat);
        self.title.set_title(&name);
        while let Some(c) = self.header_avatar.first_child() {
            self.header_avatar.remove(&c);
        }
        self.header_avatar.append(&crate::avatars::chat_picture_clickable(ui, &chat.jid, &name, 32));
        let mut subtitle = String::new();
        if chat.ephemeral > 0 {
            subtitle = fl!("disappearing-messages-subtitle", timer = dialogs::timer_label(chat.ephemeral));
        }
        let request = chat.request && ui.backend.requests().is_some();
        self.composer.set_visible(!request);
        self.request.show(request, &name, chat.kind);
        self.info_line.replace(subtitle);
        self.title_ui.replace(Some(Rc::downgrade(ui)));
        self.update_subtitle();
        self.renew_menu(ui, &chat);
    }

    /// The chat's menu as the chat is now. A new menu would close an open one: that
    /// stays, and is renewed when it is closed.
    fn renew_menu(&self, ui: &Rc<Ui>, chat: &serpents_core::ChatSummary) {
        if self.menu_button.is_active() && self.menu_of.borrow().as_ref() == Some(&chat.jid) {
            return;
        }
        self.menu_of.replace(Some(chat.jid.clone()));
        self.menu_button.insert_action_group("conv", Some(&conversation_actions(ui, chat)));
        let blocked = self.blocked.borrow().as_ref().filter(|(who, _)| *who == chat.jid).map(|b| b.1);
        self.set_menu(conversation_menu(ui, chat, blocked));
        if blocked.is_none() {
            self.ask_if_blocked(ui, chat);
        }
    }

    fn set_menu(&self, entries: Vec<MenuEntry>) {
        self.menu_button.set_sensitive(!entries.is_empty());
        self.menu.replace(entries);
        self.menu_button.set_popover(None::<&gtk::Popover>);
    }

    /// Whether the person of a chat is blocked is with the service, not here.
    fn ask_if_blocked(&self, ui: &Rc<Ui>, chat: &serpents_core::ChatSummary) {
        if chat.kind != ChatKind::Direct || ui.backend.store().is_me(&chat.jid) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = jid)] chat.jid,
            async move {
                if let Ok(blocked) = ui.backend.is_blocked(&jid).await {
                    ui.chat.set_blocked(&ui, &jid, blocked);
                }
            }
        ));
    }

    /// Someone is blocked, or not any more.
    pub fn set_blocked(&self, ui: &Rc<Ui>, jid: &str, blocked: bool) {
        if self.current().as_deref() != Some(jid) {
            return;
        }
        let known = Some((jid.to_string(), blocked));
        if self.blocked.replace(known.clone()) != known
            && let Ok(Some(chat)) = ui.backend.store().chat(jid)
        {
            self.renew_menu(ui, &chat);
        }
    }

    /// Builds row widgets on demand, and loads older messages when the top is reached.
    fn connect_message_list(&self, ui: &Rc<Ui>) {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            item.set_activatable(false);
            item.set_selectable(false);
            item.set_focusable(false);
            item.set_child(Some(&Row::default()));
        });
        // The factory lives in the view, which `Ui` owns: hold `Ui` weakly.
        let weak = Rc::downgrade(ui);
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let (Some(ui), Some(bin), Some(obj)) = (
                weak.upgrade(),
                item.child().and_downcast::<Row>(),
                item.item().and_downcast::<glib::BoxedAnyObject>(),
            ) else {
                return;
            };
            let widget = match &*obj.borrow::<Entry>() {
                Entry::Older => older_row(&ui, ui.chat.phone.get()),
                Entry::Loading => loading_row(),
                Entry::Day(day) => day_separator(day),
                Entry::Message(m) => {
                    bin.set_message(m.key.id.as_str());
                    message_row(&ui, m)
                }
            };
            bin.set_child(Some(&widget));
        });
        factory.connect_unbind(|_, item| {
            if let Some(bin) = item.downcast_ref::<gtk::ListItem>().and_then(|i| i.child()).and_downcast::<Row>() {
                bin.set_child(None::<&gtk::Widget>);
                bin.set_message("");
                bin.remove_css_class("found");
            }
        });
        self.view.set_factory(Some(&factory));

        // Nearing the top pulls in the next page from the local cache, so
        // scrolling back continues without a stop.
        if let Some(scroller) = self.view.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() {
            let weak = Rc::downgrade(ui);
            if let Some(child) = scroller.child() {
                let weak = weak.clone();
                let _ = self.coast.set(crate::coast::Coast::attach(&scroller, &child, move |top| {
                    let Some(ui) = weak.upgrade() else { return true };
                    let ended = if top { ui.chat.phone.get() == PhoneHistory::Exhausted } else { ui.chat.at_end.get() };
                    // The list can be at its edge without having got there by scrolling. It
                    // does not move then, which is what else reads more.
                    if !ended {
                        glib::idle_add_local_once(move || if top { ui.chat.load_older_from_cache(&ui) } else { ui.chat.load_newer_from_cache(&ui) });
                    }
                    ended
                }));
            }
            let last = Cell::new(0.0);
            scroller.vadjustment().connect_value_changed(move |adj| {
                // Only while scrolling up: a short chat is "near the top" even at its end.
                let previous = last.replace(adj.value());
                let up = adj.value() < previous;
                let down = adj.value() > previous;
                let Some(ui) = weak.upgrade() else { return };
                let ahead = ahead(adj, ui.chat.model.n_items() + PAGE > MAX_ENTRIES);
                // Arrived at what came meanwhile: it is seen now.
                if ui.chat.unread.get() > 0 {
                    ui.chat.mark_seen(&ui);
                }
                if up && adj.upper() > adj.page_size() && adj.value() < ahead {
                    // Later: the adjustment must not change while it notifies.
                    glib::idle_add_local_once(glib::clone!(
                        #[strong] ui,
                        move || ui.chat.load_older_from_cache(&ui)
                    ));
                } else if down && !ui.chat.at_end.get() && below(adj) < ahead {
                    // Back towards messages trimmed off below: read them again.
                    glib::idle_add_local_once(glib::clone!(
                        #[strong] ui,
                        move || ui.chat.load_newer_from_cache(&ui)
                    ));
                }
            });
        }

        // Jump to the newest message; reloaded first if it was trimmed off.
        self.to_bottom.connect_clicked(glib::clone!(
            #[weak] ui,
            move |_| {
                ui.chat.go_to_newest(&ui);
            }
        ));
    }

    /// Drops model items beyond [`MAX_ENTRIES`] from the bottom (after adding
    /// older ones above); the newest messages are then no longer in the list.
    fn trim_bottom(&self) {
        let over = self.model.n_items().saturating_sub(MAX_ENTRIES);
        if over > 0 {
            self.drop_items(self.model.n_items() - over, over);
            // No day separator without messages after it.
            if let Some(last) = self.model.item(self.model.n_items() - 1).and_downcast::<glib::BoxedAnyObject>()
                && matches!(&*last.borrow::<Entry>(), Entry::Day(_))
            {
                self.model.remove(self.model.n_items() - 1);
            }
            self.at_end.set(false);
        }
    }

    /// Drops model items beyond [`MAX_ENTRIES`] from the top (below the top
    /// row), after adding newer ones below.
    fn trim_top(&self) {
        let over = self.model.n_items().saturating_sub(MAX_ENTRIES);
        if over > 0 {
            self.drop_items(1, over);
        }
        // The first message keeps its day separator.
        if over > 0
            && let Some(first) = self.model.item(1).and_downcast::<glib::BoxedAnyObject>()
        {
            let day = match &*first.borrow::<Entry>() {
                Entry::Message(m) => Some(util::format_day(m.timestamp)),
                _ => None,
            };
            if let Some(day) = day {
                self.model.insert(1, &glib::BoxedAnyObject::new(Entry::Day(day)));
            }
        }
    }

    /// Removes `count` model items from `from` on, and the registration of the messages
    /// among them.
    fn drop_items(&self, from: u32, count: u32) {
        for obj in (from..from + count).filter_map(|i| self.model.item(i).and_downcast::<glib::BoxedAnyObject>()) {
            if let Entry::Message(m) = &*obj.borrow::<Entry>() {
                self.rows.borrow_mut().remove(&m.key.id);
            }
        }
        self.model.splice(from, count, &[] as &[glib::BoxedAnyObject]);
    }

    /// The newest message in the list, or about to be.
    fn newest_loaded(&self) -> Option<ChatMessage> {
        self.coming_newer.borrow().iter().rev().find_map(message_of).or_else(|| {
            (0..self.model.n_items()).rev().find_map(|i| message_of(&self.model.item(i).and_downcast()?))
        })
    }

    /// Scrolling back down after older messages pushed the newest out: the next
    /// page of newer cached messages goes below (queried on a worker thread).
    fn load_newer_from_cache(&self, ui: &Rc<Ui>) {
        if self.at_end.get() || self.loading_older.get() || self.is_feeding() || self.loading_newer.replace(true) {
            return;
        }
        let (Some(chat), Some(newest)) = (self.current(), self.newest_loaded()) else {
            self.loading_newer.set(false);
            return;
        };
        let generation = self.load_generation.get();
        let newest_id = newest.key.id.clone();
        let store = ui.backend.shared_store();
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            async move {
                // From the newest loaded message's second on (it and its
                // same-second neighbours are skipped by id).
                let job = gio::spawn_blocking(move || {
                    with_days(store.messages_after(&chat, PAGE + 1, newest.timestamp).unwrap_or_default())
                });
                let newer = job.await.unwrap_or_default();
                let chat = &ui.chat;
                chat.loading_newer.set(false);
                if chat.load_generation.get() != generation || chat.newest_loaded().is_none_or(|m| m.key.id != newest_id) {
                    return; // another chat was opened meanwhile, or other rows came
                }
                let reached_end = newer.len() < (PAGE + 1) as usize;
                let mut items = chat.entries_for(&newer);
                // The first new message may continue the list's last day.
                let last_day = chat.newest_loaded().map(|m| util::format_day(m.timestamp));
                if let Some(first) = items.first()
                    && matches!(&*first.borrow::<Entry>(), Entry::Day(d) if Some(d) == last_day.as_ref())
                {
                    items.remove(0);
                }
                chat.newer_to_end.set(reached_end);
                chat.coming_newer.borrow_mut().extend(items);
                chat.feed(&ui);
            }
        ));
    }

    /// Fills the list with the chat's newest messages. The query (and the date
    /// formatting) runs on a worker thread; only the model update is on the UI thread.
    fn reload_messages(&self, ui: &Rc<Ui>) {
        self.loading_older.set(false);
        self.loading_newer.set(false);
        self.at_end.set(true);
        self.phone_generation.set(self.phone_generation.get() + 1);
        self.settled.set(false);
        let generation = self.load_generation.get() + 1;
        self.load_generation.set(generation);
        let Some(jid) = self.current() else {
            self.forget_rows();
            self.model.remove_all();
            return;
        };
        // Right away: the newest message (one indexed read from the cache) under
        // a spinner, so the chat is there at once; the rest follows.
        let newest = with_days(ui.backend.store().messages(&jid, 1, None).unwrap_or_default());
        self.forget_rows();
        let mut items = vec![glib::BoxedAnyObject::new(Entry::Loading)];
        items.extend(self.entries_for(&newest));
        self.model.splice(0, self.model.n_items(), &items);
        self.view.scroll_to(self.model.n_items().saturating_sub(1), gtk::ListScrollFlags::NONE, None);

        let store = ui.backend.shared_store();
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            async move {
                let job = gio::spawn_blocking(move || {
                    let messages = with_days(store.messages(&jid, PAGE, None).unwrap_or_default());
                    (messages, store.history_complete(&jid))
                });
                let Ok((messages, complete)) = job.await else { return };
                let chat = &ui.chat;
                if chat.load_generation.get() != generation {
                    return; // another chat was opened meanwhile
                }
                // Known to be complete: no top row, no requests.
                chat.phone.set(if complete { PhoneHistory::Exhausted } else { PhoneHistory::Idle });
                chat.forget_rows();
                let mut items = chat.entries_for(&messages);
                // Building a row takes a few ms (it is some 30 widgets), and the list
                // builds every row it holds, not just the visible ones: all at once,
                // that froze the window for a good fraction of a second. So the
                // newest rows come first, under the spinner, and the older ones
                // follow in small batches between frames.
                let older = items.drain(..items.len().saturating_sub(FIRST_ROWS)).collect::<Vec<_>>();
                items.insert(0, glib::BoxedAnyObject::new(Entry::Loading));
                chat.model.splice(0, chat.model.n_items(), &items);
                chat.scroll_to_end();
                // Meanwhile no loading of more from the top (`loading_older` is the
                // guard for that); the top row returns at the end.
                chat.loading_older.set(true);
                let older = RefCell::new(older);
                glib::idle_add_local(glib::clone!(
                    #[weak] ui,
                    #[upgrade_or] glib::ControlFlow::Break,
                    move || {
                        let chat = &ui.chat;
                        if chat.load_generation.get() != generation {
                            return glib::ControlFlow::Break; // another chat was opened
                        }
                        let mut older = older.borrow_mut();
                        let from = older.len().saturating_sub(ROW_BATCH);
                        let batch: Vec<_> = older.drain(from..).collect();
                        chat.model.splice(1, 0, &batch);
                        if !older.is_empty() {
                            return glib::ControlFlow::Continue;
                        }
                        chat.model.splice(0, 1, &[glib::BoxedAnyObject::new(Entry::Older)]);
                        chat.loading_older.set(false);
                        glib::ControlFlow::Break
                    }
                ));
            }
        ));
    }

    /// Model items for `messages` (oldest first, each with its day label), with a
    /// separator before each new day, registered for in-place updates.
    fn entries_for(&self, messages: &[(ChatMessage, String)]) -> Vec<glib::BoxedAnyObject> {
        let mut items = Vec::with_capacity(messages.len() + 8);
        let mut last_day = "";
        let mut rows = self.rows.borrow_mut();
        for (m, day) in messages {
            if rows.contains_key(&m.key.id) {
                continue;
            }
            if day != last_day {
                items.push(glib::BoxedAnyObject::new(Entry::Day(day.clone())));
                last_day = day;
            }
            let obj = glib::BoxedAnyObject::new(Entry::Message(Box::new(m.clone())));
            rows.insert(m.key.id.clone(), obj.clone());
            items.push(obj);
        }
        items
    }

    /// The oldest message in the list, or about to be.
    fn oldest_loaded(&self) -> Option<ChatMessage> {
        self.coming_older.borrow().iter().find_map(message_of).or_else(|| {
            (0..self.model.n_items()).find_map(|i| message_of(&self.model.item(i).and_downcast()?))
        })
    }

    /// Inserts the next page of cached messages above the current ones (queried on
    /// a worker thread); the view keeps the rows on screen in place. `done` gets
    /// how many messages were added.
    fn prepend_older(&self, ui: &Rc<Ui>, done: impl FnOnce(&Rc<Ui>, usize) + 'static) {
        let generation = self.load_generation.get();
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            async move {
                loop {
                    let (Some(chat), Some(oldest)) = (ui.chat.current(), ui.chat.oldest_loaded()) else {
                        done(&ui, 0);
                        return;
                    };
                    // `before` is exclusive; one second later (plus one, for the oldest loaded
                    // message itself) and the id check catch messages sent in the same second.
                    let store = ui.backend.shared_store();
                    let job = gio::spawn_blocking(move || {
                        with_days(store.messages(&chat, PAGE + 1, Some(oldest.timestamp + 1)).unwrap_or_default())
                    });
                    let older = job.await.unwrap_or_default();
                    // Rows put in below take away some at the top.
                    while ui.chat.load_generation.get() == generation && !ui.chat.coming_newer.borrow().is_empty() {
                        glib::timeout_future(std::time::Duration::from_millis(20)).await;
                    }
                    if ui.chat.load_generation.get() != generation {
                        return; // another chat was opened meanwhile
                    }
                    if ui.chat.oldest_loaded().is_some_and(|m| m.key.id == oldest.key.id) {
                        let added = ui.chat.insert_older(&ui, &older);
                        done(&ui, added);
                        return;
                    }
                }
            }
        ));
    }

    /// Whether rows are waiting to get into the list.
    fn is_feeding(&self) -> bool {
        !self.coming_older.borrow().is_empty() || !self.coming_newer.borrow().is_empty()
    }

    /// Puts what waits into the list, [`FEED`] rows per frame. With every change, GTK takes
    /// time for all rows there are, and more for the new ones: many small changes cost more
    /// frames than few larger ones.
    fn feed(&self, ui: &Rc<Ui>) {
        if self.feeding.replace(true) {
            return;
        }
        self.view.add_tick_callback(glib::clone!(
            #[weak] ui,
            #[upgrade_or] glib::ControlFlow::Break,
            move |_, _| {
                let chat = &ui.chat;
                let older = {
                    let mut coming = chat.coming_older.borrow_mut();
                    let from = coming.len().saturating_sub(FEED);
                    coming.split_off(from)
                };
                let newer = {
                    let mut coming = chat.coming_newer.borrow_mut();
                    let some = coming.len().min(FEED);
                    coming.drain(..some).collect::<Vec<_>>()
                };
                if older.is_empty() && newer.is_empty() {
                    chat.feeding.set(false);
                    // Someone waits at the lower end by now: scrolling on, which is what
                    // else reads more, does nothing there.
                    if !chat.at_end.get() && chat.view.vadjustment().is_some_and(|a| below(&a) < a.page_size()) {
                        chat.load_newer_from_cache(&ui);
                    }
                    return glib::ControlFlow::Break;
                }
                if !older.is_empty() {
                    // Below the "load older" row; the view keeps the rows on screen in place.
                    chat.model.splice(1, 0, &Vec::from(older));
                    chat.trim_bottom();
                }
                if !newer.is_empty() {
                    chat.model.splice(chat.model.n_items(), 0, &newer);
                    chat.trim_top();
                    if chat.coming_newer.borrow().is_empty() && chat.newer_to_end.get() {
                        chat.at_end.set(true);
                    }
                }
                glib::ControlFlow::Continue
            }
        ));
    }

    /// Forgets the rows of the list, and those still to come.
    fn forget_rows(&self) {
        self.rows.borrow_mut().clear();
        self.coming_older.borrow_mut().clear();
        self.coming_newer.borrow_mut().clear();
    }

    fn insert_older(&self, ui: &Rc<Ui>, older: &[(ChatMessage, String)]) -> usize {
        let items = self.entries_for(older);
        let added = items.iter().filter(|o| matches!(&*o.borrow::<Entry>(), Entry::Message(_))).count();
        if added == 0 {
            return 0;
        }
        // The old first separator repeats the day if the new page ends on it.
        let last_new_day = older.last().map(|(_, d)| d);
        let repeats = |first: &glib::BoxedAnyObject| matches!(&*first.borrow::<Entry>(), Entry::Day(d) if Some(d) == last_new_day);
        let mut coming = self.coming_older.borrow_mut();
        if let Some(first) = coming.front() {
            if repeats(first) {
                coming.pop_front();
            }
        } else if self.model.item(1).and_downcast::<glib::BoxedAnyObject>().is_some_and(|f| repeats(&f)) {
            self.model.remove(1);
        }
        for row in items.into_iter().rev() {
            coming.push_front(row);
        }
        drop(coming);
        self.feed(ui);
        added
    }

    /// Scrolled to the top: more from the local cache, and once that is used up,
    /// automatically from the phone.
    fn load_older_from_cache(&self, ui: &Rc<Ui>) {
        if !self.settled.get() || self.loading_newer.get() || self.is_feeding() || self.loading_older.replace(true) {
            return;
        }
        self.prepend_older(ui, |ui, added| {
            let chat = &ui.chat;
            chat.loading_older.set(false);
            if added == 0 && chat.phone.get() == PhoneHistory::Idle {
                chat.request_from_phone(ui, 0);
            }
        });
    }

    /// The top row's button: the cache first, then the phone (also after "no answer").
    fn load_older(&self, ui: &Rc<Ui>) {
        self.prepend_older(ui, |ui, added| {
            if added == 0 && !matches!(ui.chat.phone.get(), PhoneHistory::Loading { .. }) {
                ui.chat.request_from_phone(ui, 0);
            }
        });
    }

    fn set_phone(&self, state: PhoneHistory) {
        self.phone.set(state);
        self.refresh_top_row();
    }

    /// Redraws the top row, which shows the phone state.
    fn refresh_top_row(&self) {
        let top_is_older = self
            .model
            .item(0)
            .and_downcast::<glib::BoxedAnyObject>()
            .is_some_and(|o| matches!(&*o.borrow::<Entry>(), Entry::Older));
        if top_is_older {
            // A new item, not `items_changed`: ListView keeps the widget of an
            // unchanged item object and would not rebind it.
            self.model.splice(0, 1, &[glib::BoxedAnyObject::new(Entry::Older)]);
        }
    }

    /// Asks the phone for 50 older messages and waits for the answer
    /// ([`Self::history_loaded`]). Without one in [`PHONE_TIMEOUT`], asks once more
    /// naming the chat by its other address, then reports "no answer".
    fn request_from_phone(&self, ui: &Rc<Ui>, attempt: u8) {
        let Some(chat) = self.current() else { return };
        let generation = self.phone_generation.get() + 1;
        self.phone_generation.set(generation);
        self.set_phone(PhoneHistory::Loading { attempt });
        // The request (it may wait for the connection) and the time limit run side by side.
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[strong] ui,
            async move {
                let sent = backend.load_older(&chat, 50, attempt > 0).await;
                if ui.chat.phone_generation.get() != generation {
                    return;
                }
                match sent {
                    Ok(true) => {}
                    // No other address to try: the first request stands unanswered.
                    Ok(false) => ui.chat.set_phone(PhoneHistory::NoAnswer),
                    Err(e) => {
                        ui.error(&e);
                        ui.chat.set_phone(PhoneHistory::NotAsked);
                    }
                }
            }
        ));
        glib::timeout_add_local_once(PHONE_TIMEOUT, glib::clone!(
            #[strong] ui,
            move || {
                if ui.chat.phone_generation.get() != generation
                    || ui.chat.phone.get() != (PhoneHistory::Loading { attempt })
                {
                    return; // answered, failed, or another chat
                }
                if attempt == 0 {
                    ui.chat.request_from_phone(&ui, 1);
                } else {
                    ui.chat.set_phone(PhoneHistory::NoAnswer);
                }
            }
        ));
    }

    /// The phone answered for `chat` (older messages, or a push of its own). `end`
    /// is its word on whether more remain; only "complete" ends the chat's history.
    pub fn history_loaded(&self, ui: &Rc<Ui>, chat: &str, end: serpents_core::HistoryEnd) {
        use serpents_core::HistoryEnd;
        let Some(current) = self.current() else { return };
        if end == HistoryEnd::Complete {
            let _ = ui.backend.store().set_history_complete(chat);
        }
        // The answer may name the chat by another address of the same person.
        if !ui.backend.store().same_person(&current, chat) {
            return;
        }
        if end == HistoryEnd::Complete {
            let _ = ui.backend.store().set_history_complete(&current);
        }
        self.prepend_older(ui, move |ui, added| ui.chat.answer_applied(added, end));
    }

    fn answer_applied(&self, added: usize, end: serpents_core::HistoryEnd) {
        use serpents_core::HistoryEnd;
        if !matches!(self.phone.get(), PhoneHistory::Loading { .. }) {
            self.refresh_top_row();
            return;
        }
        // Voids the pending timeout.
        self.phone_generation.set(self.phone_generation.get() + 1);
        self.set_phone(match end {
            HistoryEnd::Complete => PhoneHistory::Exhausted,
            _ if added > 0 => PhoneHistory::Idle,
            HistoryEnd::NoAccess | HistoryEnd::OnDemandLimit => PhoneHistory::PhoneOnly,
            // More remain, yet none came: no automatic retries, which would loop.
            HistoryEnd::MoreOnPhone | HistoryEnd::Unknown => PhoneHistory::NothingSent,
        });
    }

    /// Shows the newest message: read again first if it is not in the list.
    fn go_to_newest(&self, ui: &Rc<Ui>) {
        if self.at_end.get() {
            self.scroll_to_end();
        } else {
            self.reload_messages(ui);
        }
    }

    fn scroll_to_end(&self) {
        /// The end has to stay the end for this many frames.
        const STEADY: u32 = 3;
        fn to_last(view: &gtk::ListView) {
            let n = view.model().map(|m| m.n_items()).unwrap_or(0);
            if n > 0 {
                view.scroll_to(n - 1, gtk::ListScrollFlags::NONE, None);
            }
        }
        let scroll = self.new_scroll();
        self.following.set(true);
        // After the model change has been laid out.
        glib::idle_add_local_once(glib::clone!(
            #[strong(rename_to = view)] self.view,
            #[strong(rename_to = settled)] self.settled,
            move || {
                if !scroll.is_current() {
                    return;
                }
                to_last(&view);
                // The list learns a new row's height only once it is shown, and
                // then ends further down: there too.
                let (frames, steady) = (Cell::new(0), Cell::new(0));
                view.add_tick_callback(move |view, _| {
                    if !scroll.is_current() {
                        return glib::ControlFlow::Break;
                    }
                    let at_end = view.vadjustment().is_none_or(|a| a.value() + a.page_size() >= a.upper() - 1.0);
                    if at_end {
                        steady.set(steady.get() + 1);
                    } else {
                        steady.set(0);
                        to_last(view);
                    }
                    frames.set(frames.get() + 1);
                    if steady.get() < STEADY && frames.get() < 30 {
                        return glib::ControlFlow::Continue;
                    }
                    // Positions from now on are the user's.
                    settled.set(true);
                    glib::ControlFlow::Break
                });
            }
        ));
    }

    /// The model position of a registered item.
    fn position_of(&self, obj: &glib::BoxedAnyObject) -> Option<u32> {
        self.model.find(obj)
    }

    /// Adds new messages to the open chat in one change of the list.
    pub fn add_messages(&self, ui: &Rc<Ui>, messages: &[ChatMessage]) {
        let Some(current) = self.current() else { return };
        let mut fresh: Vec<&ChatMessage> = Vec::new();
        for m in messages.iter().filter(|m| m.key.chat == current) {
            if self.rows.borrow().contains_key(&m.key.id) {
                self.replace_message(ui, m);
            } else if !fresh.iter().any(|f| f.key.id == m.key.id) {
                fresh.push(m);
            }
        }
        if fresh.is_empty() {
            return;
        }
        if !self.at_end.get() {
            // The newest messages are not in the list (scrolled far back): they are
            // read from the cache on the way down; one's own goes straight there.
            if fresh.iter().any(|m| m.key.from_me) {
                self.reload_messages(ui);
            }
            return;
        }
        // Others' messages do not take one away from what one reads further up:
        // the button to the bottom counts them.
        let follow = self.following.get() || fresh.iter().any(|m| m.key.from_me);
        let mut last_day = (0..self.model.n_items()).rev().find_map(|i| {
            let obj = self.model.item(i).and_downcast::<glib::BoxedAnyObject>()?;
            match &*obj.borrow::<Entry>() {
                Entry::Message(m) => Some(util::format_day(m.timestamp)),
                Entry::Day(d) => Some(d.clone()),
                Entry::Older | Entry::Loading => None,
            }
        });
        let mut items = Vec::with_capacity(fresh.len() * 2);
        for m in &fresh {
            let day = util::format_day(m.timestamp);
            if last_day.as_deref() != Some(day.as_str()) {
                items.push(glib::BoxedAnyObject::new(Entry::Day(day.clone())));
                last_day = Some(day);
            }
            let obj = glib::BoxedAnyObject::new(Entry::Message(Box::new((*m).clone())));
            self.rows.borrow_mut().insert(m.key.id.clone(), obj.clone());
            items.push(obj);
        }
        self.model.splice(self.model.n_items(), 0, &items);
        if !follow {
            return;
        }
        self.trim_top();
        self.scroll_to_end();
        if fresh.iter().any(|m| !m.key.from_me) {
            self.mark_seen(ui);
        }
    }

    /// Marks the open chat as read if the user can have seen it: only while the window has
    /// the focus, and only with the chat's end in view (what came in while reading further
    /// up is not seen yet), or when it was just opened.
    pub fn mark_seen(&self, ui: &Rc<Ui>) {
        if !ui.window.is_active() {
            return;
        }
        if self.opened_unseen.replace(false) || self.following.get() {
            self.show_unread(0);
            self.mark_current_read(ui);
        }
    }

    /// The rows got other heights: the newest message stays in view.
    pub fn stay_at_end(&self) {
        if self.following.get() {
            self.scroll_to_end();
        }
    }

    /// The number on the button that goes to the bottom.
    fn show_unread(&self, count: u32) {
        self.unread.set(count);
        self.unread_badge.set_label(&if count > 99 { "99+".to_string() } else { count.to_string() });
        self.unread_badge.set_visible(count > 0);
        if let Some(adj) = self.view.vadjustment() {
            show_jump(&self.jump, &adj, self.at_end.get(), self.following.get(), count);
        }
    }

    /// Marks the open chat as read, if anything in it is unread.
    fn mark_current_read(&self, ui: &Rc<Ui>) {
        let Some(chat) = self.current() else { return };
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            async move {
                let _ = backend.mark_read(&chat).await;
            }
        ));
    }

    /// Swaps a message's data; only its row (if on screen) is rebuilt.
    pub fn replace_message(&self, _ui: &Rc<Ui>, m: &ChatMessage) {
        let old = self.rows.borrow().get(&m.key.id).cloned();
        // Nothing to redraw (a receipt that changed nothing shown, say). A
        // system message is worded with names that are not in the message.
        let names = matches!(&m.content, Content::Info(i) if i.people().next().is_some());
        if !names && old.as_ref().is_some_and(|o| matches!(&*o.borrow::<Entry>(), Entry::Message(x) if **x == *m)) {
            return;
        }
        if let Some(pos) = old.and_then(|o| self.position_of(&o)) {
            // A new item object: ListView does not rebind an unchanged one.
            let obj = glib::BoxedAnyObject::new(Entry::Message(Box::new(m.clone())));
            self.rows.borrow_mut().insert(m.key.id.clone(), obj.clone());
            self.model.splice(pos, 1, &[obj]);
        }
    }

    /// Builds a message's row anew.
    fn redraw(&self, id: &str) {
        let Some(old) = self.rows.borrow().get(id).cloned() else { return };
        if let Some((pos, m)) = self.position_of(&old).zip(message_of(&old)) {
            let obj = glib::BoxedAnyObject::new(Entry::Message(Box::new(m)));
            self.rows.borrow_mut().insert(id.to_string(), obj.clone());
            self.model.splice(pos, 1, &[obj]);
        }
    }

    /// Re-reads every loaded message of an open group chat, so sender names follow
    /// newly learnt phone numbers and push names. Only visible rows are rebuilt.
    /// A group sender's name, and the name they gave themselves when they are
    /// not a contact; looked up once per sender until names change.
    fn sender_label(&self, ui: &Ui, sender: &str) -> (String, Option<String>) {
        if let Some(l) = self.sender_labels.borrow().get(sender) {
            return l.clone();
        }
        let store = ui.backend.store();
        let push = (!serpents_core::service::get().trusts_own_names() && store.saved_name(sender).is_none() && store.phone_number(sender).is_some())
            .then(|| store.push_name(sender))
            .flatten();
        let label = (store.display_name(sender), push);
        self.sender_labels.borrow_mut().insert(sender.to_string(), label.clone());
        label
    }

    pub fn refresh_sender_names(&self, ui: &Rc<Ui>) {
        // Names may have changed: looked up again as rows are rebuilt.
        self.sender_labels.borrow_mut().clear();
        let Some(chat) = self.current().filter(|c| ui.backend.store().kind_of(c) == ChatKind::Group) else { return };
        // One re-read at a time; a request meanwhile runs once more afterwards.
        if self.names_refreshing.replace(true) {
            self.names_again.set(true);
            return;
        }
        let ids: Vec<String> = self.rows.borrow().keys().cloned().collect();
        let store = ui.backend.shared_store();
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            async move {
                let job = {
                    gio::spawn_blocking(glib::clone!(
                        #[strong] chat,
                        move || ids.iter().filter_map(|id| store.message(&chat, id).ok().flatten()).collect::<Vec<_>>()
                    ))
                };
                let messages = job.await.unwrap_or_default();
                let view = &ui.chat;
                if view.current().as_deref() == Some(chat.as_str()) {
                    // Only rows that changed are redrawn.
                    for m in &messages {
                        view.replace_message(&ui, m);
                    }
                }
                view.names_refreshing.set(false);
                if view.names_again.replace(false) {
                    view.refresh_sender_names(&ui);
                }
            }
        ));
    }

    pub fn remove_message(&self, key: &MsgKey) {
        let obj = self.rows.borrow_mut().remove(&key.id);
        if let Some(pos) = obj.and_then(|o| self.position_of(&o)) {
            self.model.remove(pos);
        }
    }

    // -------------------------------------------------------------- typing

    /// How long a "typing" lasts without being renewed (WhatsApp renews it
    /// every few seconds while someone types).
    const TYPING_TTL: i64 = 25;

    /// Someone started or stopped typing (or recording) in `chat`.
    pub fn show_activity(&self, ui: &Rc<Ui>, chat: &str, sender: &str, activity: ChatActivity) {
        {
            let mut typing = self.typing.borrow_mut();
            let people = typing.entry(chat.to_string()).or_default();
            match activity {
                ChatActivity::Paused => {
                    people.remove(sender);
                }
                a => {
                    people.insert(sender.to_string(), (a, util::now() + Self::TYPING_TTL));
                }
            }
            if people.is_empty() {
                typing.remove(chat);
            }
        }
        if activity != ChatActivity::Paused {
            // Expires unless renewed (the sender may have gone offline mid-word).
            glib::timeout_add_local_once(std::time::Duration::from_secs(Self::TYPING_TTL as u64 + 1), glib::clone!(
                #[strong] ui,
                #[to_owned] chat,
                move || {
                    ui.chat.expire_typing(&ui, &chat);
                }
            ));
        }
        self.typing_changed(ui, chat);
    }

    /// A message from `sender` ends their typing.
    pub fn message_arrived(&self, ui: &Rc<Ui>, chat: &str, sender: &str) {
        // The message may name its sender by another address of theirs.
        let store = ui.backend.store();
        let removed = {
            let mut typing = self.typing.borrow_mut();
            let removed = typing.get_mut(chat).is_some_and(|people| {
                let before = people.len();
                people.retain(|who, _| !store.same_person(who, sender));
                people.len() < before
            });
            if typing.get(chat).is_some_and(|p| p.is_empty()) {
                typing.remove(chat);
            }
            removed
        };
        if removed {
            self.typing_changed(ui, chat);
        }
    }

    fn expire_typing(&self, ui: &Rc<Ui>, chat: &str) {
        let now = util::now();
        let changed = {
            let mut typing = self.typing.borrow_mut();
            let Some(people) = typing.get_mut(chat) else { return };
            let before = people.len();
            people.retain(|_, (_, until)| *until > now);
            let changed = people.len() != before;
            if people.is_empty() {
                typing.remove(chat);
            }
            changed
        };
        if changed {
            self.typing_changed(ui, chat);
        }
    }

    fn typing_changed(&self, ui: &Rc<Ui>, chat: &str) {
        if self.current().as_deref() == Some(chat) {
            self.update_subtitle();
        }
        ui.sidebar.refresh_row(ui, chat);
    }

    /// "typing…", "Anna is typing…", "Anna and Ben are typing…",
    /// "recording audio…" for `chat`, if anyone is.
    pub fn typing_text(&self, ui: &Ui, chat: &str) -> Option<String> {
        let typing = self.typing.borrow();
        let people = typing.get(chat).filter(|p| !p.is_empty())?;
        let recording = people.values().all(|(a, _)| *a == ChatActivity::Recording);
        // "typing" or "recording", for the messages' selectors.
        let doing = if recording { "recording" } else { "typing" };
        if ui.backend.store().kind_of(chat) != ChatKind::Group {
            return Some(fl!("activity", activity = doing));
        }
        let mut names: Vec<String> = people.keys().map(|s| self.sender_label(ui, s).0).collect();
        names.sort();
        Some(match names.as_slice() {
            [one] => fl!("activity-one", name = one.as_str(), activity = doing),
            [a, b] => fl!("activity-two", first = a.as_str(), second = b.as_str(), activity = doing),
            [a, rest @ ..] => fl!("activity-many", first = a.as_str(), count = rest.len(), activity = doing),
            [] => fl!("activity", activity = doing),
        })
    }

    pub fn show_presence(&self, jid: &str, online: bool, last_seen: Option<i64>) {
        if self.current().as_deref() != Some(jid) {
            return;
        }
        let text = if online {
            fl!("online")
        } else {
            last_seen.map(|t| fl!("last-seen", time = util::format_time(t))).unwrap_or_default()
        };
        self.presence_line.replace(text);
        self.update_subtitle();
    }

    /// The header's second line: who is typing, else online / last seen, else
    /// the chat's own line.
    fn update_subtitle(&self) {
        let Some(chat) = self.current() else { return };
        let typing = self.title_ui.borrow().as_ref().and_then(|ui| ui.upgrade()).and_then(|ui| self.typing_text(&ui, &chat));
        let text = typing
            .or_else(|| Some(self.presence_line.borrow().clone()).filter(|t| !t.is_empty()))
            .unwrap_or_else(|| self.info_line.borrow().clone());
        self.title.set_subtitle(&text);
    }

    // ------------------------------------------------- our own typing state

    /// The user typed: tells the chat (again every few seconds while typing
    /// goes on), and that it stopped once typing pauses.
    fn typed(&self, ui: &Rc<Ui>) {
        let Some(chat) = self.current() else { return };
        let now = util::now();
        let due = match &*self.typing_to.borrow() {
            Some((c, at)) => *c != chat || now - at >= 8,
            None => true,
        };
        if due {
            self.typing_to.replace(Some((chat.clone(), now)));
            glib::spawn_future_local(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong] chat,
                async move {
                    let _ = backend.send_activity(&chat, ChatActivity::Typing).await;
                }
            ));
        }
        if let Some(t) = self.typing_pause.take() {
            t.remove();
        }
        let id = glib::timeout_add_local_once(std::time::Duration::from_secs(5), glib::clone!(
            #[strong] ui,
            move || {
                ui.chat.typing_pause.replace(None);
                ui.chat.stop_typing(&ui);
            }
        ));
        self.typing_pause.replace(Some(id));
    }

    /// Tells the chat we were typing in that we stopped (if we told it we were).
    fn stop_typing(&self, ui: &Rc<Ui>) {
        if let Some(t) = self.typing_pause.take() {
            t.remove();
        }
        if let Some((chat, _)) = self.typing_to.take() {
            glib::spawn_future_local(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move {
                    let _ = backend.send_activity(&chat, ChatActivity::Paused).await;
                }
            ));
        }
    }

    pub fn start_reply(&self, ui: &Rc<Ui>, key: &MsgKey, preview: &str) {
        let previous = self.reply_to.borrow().clone();
        self.reply_to.replace(Some(key.clone()));
        self.banner_title.set_label(&sender_label(ui, key));
        self.banner_text.set_label(&util::one_line(preview));
        self.banner_text.set_tooltip_text(Some(&util::shortened(preview.trim(), LONG)));
        self.banner.set_reveal_child(true);
        self.refresh_marked(ui, previous.as_ref(), Some(key));
        self.entry.grab_focus();
    }

    /// A message's text in a bubble beside it, to be changed.
    pub fn start_edit(&self, ui: &Rc<Ui>, m: &ChatMessage) {
        if self.editing.borrow().upgrade().is_some_and(|e| e.is_open()) {
            return;
        }
        let id = m.key.id.clone();
        let find = glib::clone!(
            #[weak(rename_to = view)] self.view,
            #[upgrade_or] None,
            move |layer: &gtk::Widget| {
                let bubble = bubble_of(&row_of(&view, &id)?)?;
                let seen = view.ancestor(gtk::ScrolledWindow::static_type())?.compute_bounds(layer)?;
                // Only what is in view of a long one.
                bubble.compute_bounds(layer)?.intersection(&seen)
            }
        );
        let save = glib::clone!(
            #[weak] ui,
            #[strong(rename_to = key)] m.key,
            move |text: String| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] key,
                    async move { backend.edit(&key, &text).await }
                ), |_, _| {});
            }
        );
        let bubble = EditBubble::open(ui, m.content.text().unwrap_or_default(), find, save);
        self.editing.replace(bubble.downgrade());
    }

    /// What belongs to the chat that is being left ends: an edit, a recording.
    fn leave_chat(&self, ui: &Rc<Ui>) {
        if let Some(edit) = self.editing.borrow().upgrade() {
            edit.close(ui);
        }
        if self.recorder.borrow().is_some() {
            self.discard_recording(ui);
            ui.toast(fl!("recording-discarded"));
        }
    }

    /// The message being replied to (its bubble is framed).
    fn marked(&self) -> Option<MsgKey> {
        self.reply_to.borrow().clone()
    }

    /// Rebuilds the rows that gain or lose the frame.
    fn refresh_marked(&self, ui: &Rc<Ui>, old: Option<&MsgKey>, new: Option<&MsgKey>) {
        for key in [old, new].into_iter().flatten() {
            if old.is_some() && old == new {
                continue;
            }
            if let Ok(Some(m)) = ui.backend.store().message(&key.chat, &key.id) {
                self.replace_message(ui, &m);
            }
        }
    }

    // -------------------------------------------------------------- drafts

    /// Keeps what was typed in `chat` (when leaving it, or once sent: then none).
    fn save_draft(&self, ui: &Rc<Ui>, chat: &str) {
        let text = self.entry.text();
        if ui.sidebar.set_draft(ui, chat, &text) {
            let store = ui.backend.shared_store();
            gio::spawn_blocking(glib::clone!(
                #[to_owned] chat,
                move || {
                    let _ = store.set_draft(&chat, &text);
                }
            ));
        }
    }

    fn load_draft(&self, ui: &Rc<Ui>, chat: &str) {
        let text = ui.sidebar.draft(chat).unwrap_or_default();
        self.composer_quiet.set(true);
        self.entry.set_text(&text);
        self.composer_quiet.set(false);
    }

    /// When the app closes: the open chat's draft, written before the app exits.
    pub fn save_draft_on_quit(&self, ui: &Rc<Ui>) {
        let Some(chat) = self.current() else { return };
        let _ = ui.backend.store().set_draft(&chat, &self.entry.text());
    }

    fn send_current(&self, ui: &Rc<Ui>) {
        let Some(chat) = self.current() else { return };
        if self.recorder.borrow().is_some() {
            return self.send_recording(ui);
        }
        let text = self.entry.text();
        let files = self.tray.take();
        if !files.is_empty() {
            self.stop_typing(ui);
            return self.send_files(ui, files, false);
        }
        if text.trim().is_empty() {
            return;
        }
        self.entry.set_text("");
        self.stop_typing(ui);
        // Before the banner closes: that ends the reply.
        let reply = self.reply_to.borrow().clone();
        self.banner.set_reveal_child(false);
        self.save_draft(ui, &chat);
        let backend = ui.backend.clone();
        self.go_to_newest(ui);
        ui.spawn(
            async move { backend.send_text(&chat, &text, reply.as_ref().map(|k| k.id.as_str())).await },
            |_, _| {},
        );
    }

    /// Sends a sticker from the panel (as a reply, if one is being written).
    pub fn send_sticker(&self, ui: &Rc<Ui>, hash: &str) {
        let Some(chat) = self.current() else { return };
        let reply = self.reply_to.borrow().as_ref().map(|k| k.id.clone());
        self.banner.set_reveal_child(false);
        self.go_to_newest(ui);
        ui.spawn(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[to_owned] hash,
            async move { backend.stickers().supported()?.send_sticker(&chat, &hash, reply.as_deref()).await }
        ), |_, _| {});
    }

    fn pick_and_send(&self, ui: &Rc<Ui>, kind: AttachKind) {
        let Some(chat) = self.current() else { return };
        let view_once = self.view_once.get();
        let dialog = gtk::FileDialog::new();
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            async move {
                let path = match dialog.open_future(Some(&ui.window)).await {
                    Ok(file) => file.path(),
                    Err(e) if e.matches(gtk::DialogError::Dismissed) || e.matches(gtk::DialogError::Cancelled) => return,
                    Err(e) => return ui.fail(fl!("could-not-open-file"), e),
                };
                let Some(path) = path else { return ui.fail(fl!("could-not-open-file"), "not on this computer") };
                // Another chat was opened meanwhile.
                if ui.chat.current().as_ref() == Some(&chat) {
                    ui.chat.send_files(&ui, vec![(path, kind)], view_once);
                }
            }
        ));
    }

    /// Whether one can write in the open chat.
    pub fn takes_files(&self) -> bool {
        self.current().is_some() && self.composer.is_visible()
    }

    /// Has files go with the next message.
    pub fn attach(&self, files: Vec<crate::tray::File>) {
        self.tray.add(files);
        self.entry.grab_focus();
    }

    /// Sends files to the open chat, all at the same time: the backend shows them in
    /// this order, and uploads as many at once as is good. What is in the text box goes
    /// with the first that can have a text.
    pub fn send_files(&self, ui: &Rc<Ui>, files: Vec<(std::path::PathBuf, AttachKind)>, view_once: bool) {
        let Some(chat) = self.current() else { return };
        let mut reply = self.reply_to.borrow().as_ref().map(|k| k.id.clone());
        let text = self.entry.text();
        let with_text = |kind: &AttachKind| matches!(kind, AttachKind::Media | AttachKind::Document);
        let written = !text.trim().is_empty();
        let first = files.iter().position(|(_, kind)| with_text(kind)).filter(|_| written);
        if written {
            self.entry.set_text("");
        }
        self.banner.set_reveal_child(false);
        self.save_draft(ui, &chat);
        self.go_to_newest(ui);
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            async move {
                // Music has no text of its own: a message before it.
                if written && first.is_none()
                    && let Err(e) = ui.backend.send_text(&chat, &text, reply.take().as_deref()).await
                {
                    ui.error(&e);
                }
                let all = files.into_iter().enumerate().map(|(i, (path, kind))| {
                    let caption = (first == Some(i)).then(|| text.clone());
                    let attachment = serpents_core::media::Attachment { path: path.clone(), kind, caption, view_once, seconds: 0 };
                    let (ui, chat, reply) = (&ui, &chat, reply.take());
                    async move {
                        match ui.backend.send_attachment(chat, attachment, reply.as_deref()).await {
                            Ok(_) => crate::drop::discard(&path),
                            Err(e) => ui.error(&e),
                        }
                    }
                });
                // Begun in this order.
                futures::future::join_all(all).await;
            }
        ));
    }

    fn start_recording(&self, ui: &Rc<Ui>) {
        let Some(chat) = self.current().filter(|_| self.recorder.borrow().is_none()) else { return };
        match Recorder::start(&ui.backend.config().media_dir()) {
            Ok(r) => {
                self.recorder.replace(Some((r, chat.clone())));
                self.show_recording(true);
                let ui = Rc::downgrade(ui);
                self.meter.follow(move |hear| {
                    if let Some(ui) = ui.upgrade()
                        && let Some((r, _)) = &*ui.chat.recorder.borrow()
                    {
                        hear(r);
                    }
                });
            }
            Err(e) => return ui.fail(fl!("cannot-record"), e),
        }
        self.tell_recording(ui, &chat, ChatActivity::Recording);
    }

    fn tell_recording(&self, ui: &Rc<Ui>, chat: &str, activity: ChatActivity) {
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[to_owned] chat,
            async move {
                let _ = backend.send_activity(&chat, activity).await;
            }
        ));
    }

    /// Takes what is recorded; the text box is there again.
    fn end_recording(&self, ui: &Rc<Ui>) -> Option<(Recorder, String)> {
        let (recorder, chat) = self.recorder.take()?;
        self.show_recording(false);
        self.tell_recording(ui, &chat, ChatActivity::Paused);
        Some((recorder, chat))
    }

    fn discard_recording(&self, ui: &Rc<Ui>) {
        if let Some((recorder, _)) = self.end_recording(ui) {
            recorder.discard();
        }
    }

    fn send_recording(&self, ui: &Rc<Ui>) {
        let Some((recorder, chat)) = self.end_recording(ui) else { return };
        match recorder.stop() {
            Ok((path, seconds)) => {
                self.go_to_newest(ui);
                ui.spawn(
                    glib::clone!(
                        #[strong(rename_to = backend)] ui.backend,
                        async move {
                            let note = serpents_core::media::Attachment { path, kind: AttachKind::VoiceNote, caption: None, view_once: false, seconds };
                            backend.send_attachment(&chat, note, None).await
                        }
                    ),
                    |_, _| {},
                );
            }
            Err(crate::recorder::Error::TooShort) => ui.toast(fl!("recording-too-short")),
            Err(crate::recorder::Error::Failed(e)) => ui.fail(fl!("recording-failed"), e),
        }
    }

    /// The microphone slides to where the text box begins, which turns into the picture of
    /// the sound; and back.
    fn show_recording(&self, on: bool) {
        let (place, composer) = (&self.record_place, &self.composer);
        let left = |w: &gtk::Widget| w.compute_bounds(composer).map_or(0.0, |b| b.x());
        let before = left(place.upcast_ref());
        let after = if on {
            // At the beginning, where the buttons are now.
            left(self.tools.upcast_ref())
        } else {
            // Beside the button to send, where the one to discard is now.
            left(self.discard.upcast_ref())
        };
        if on {
            self.meter.root.set_height_request(self.record_place.height());
        }
        self.tools.set_visible(!on);
        self.entry.root.set_visible(!on);
        self.meter.root.set_visible(on);
        self.discard.set_visible(on);
        composer.reorder_child_after(place, if on { None } else { Some(&self.meter.root) });
        // It only shows that it records.
        self.record.set_can_target(!on);
        self.record.set_focusable(!on);
        if on {
            self.record.add_css_class("recording");
            self.send.grab_focus();
        } else {
            self.record.remove_css_class("recording");
            self.entry.grab_focus();
        }
        let comes: gtk::Widget = if on { self.meter.root.clone().upcast() } else { self.entry.root.clone().upcast() };
        comes.set_opacity(0.0);
        place.from(before - after, move |t| comes.set_opacity(t));
    }

    // ------------------------------------------------------------ channels

    pub fn open_channel(&self, ui: &Rc<Ui>, jid: &str, name: &str) {
        self.current.replace(Some(jid.to_string()));
        self.stack.set_visible_child_name("channel");
        self.title.set_title(name);
        self.title.set_subtitle(&fl!("channel"));
        self.call_button.set_visible(false);
        self.video_button.set_visible(false);
        self.info_button.set_visible(false);
        let group = gio::SimpleActionGroup::new();
        let unfollow = gio::SimpleAction::new("unfollow", None);
        unfollow.connect_activate(glib::clone!(
            #[strong] ui,
            #[to_owned] jid,
            move |_, _| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] jid,
                    async move { backend.channels().supported()?.unfollow_channel(&jid).await }
                ), |ui, _| {
                    ui.toast(fl!("unfollowed"));
                    ui.sidebar.reload_channels(ui);
                });
            }
        ));
        group.add_action(&unfollow);
        self.menu_button.insert_action_group("chan", Some(&group));
        self.set_menu(vec![MenuEntry::new(fl!("unfollow-channel"), "list-remove-symbolic", "red", "chan.unfollow")]);
        ui.panes.set_show_content(true);

        let list = self.channel_list.clone();
        while let Some(c) = list.first_child() {
            list.remove(&c);
        }
        let jid = jid.to_string();
        ui.spawn(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[strong] jid,
            async move { backend.channels().supported()?.channel_posts(&jid, 50).await }
        ), move |ui, posts| {
            for p in posts.into_iter().rev() {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&p.content.preview()).as_str())
                    .subtitle(format!(
                        "{} · {}",
                        util::format_time(p.timestamp),
                        p.reactions.iter().map(|(e, n)| format!("{e} {n}")).collect::<Vec<_>>().join("  ")
                    ))
                    .title_lines(6)
                    .build();
                let react = gtk::MenuButton::builder().icon_name("face-smile-symbolic").valign(gtk::Align::Center).build();
                react.add_css_class("flat");
                let pop_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                for e in QUICK_REACTIONS {
                    let b = gtk::Button::with_label(e);
                    b.add_css_class("flat");
                    let sid = p.server_id;
                    b.connect_clicked(glib::clone!(
                        #[strong] ui,
                        #[strong] jid,
                        move |_| {
                            ui.spawn(glib::clone!(
                                #[strong(rename_to = backend)] ui.backend,
                                #[strong] jid,
                                async move { backend.channels().supported()?.react_channel_post(&jid, sid, e).await }
                            ), |ui, _| ui.toast(fl!("reaction-sent")));
                        }
                    ));
                    pop_box.append(&b);
                }
                react.set_popover(Some(&gtk::Popover::builder().child(&pop_box).build()));
                row.add_suffix(&react);
                list.append(&row);
            }
        });
    }
}

// ------------------------------------------------------------------ rows

fn message_row(ui: &Rc<Ui>, m: &ChatMessage) -> gtk::Widget {
    if let Content::Info(info) = &m.content {
        return info_row(ui, m, info);
    }
    let outer = MessageLine::new(m.key.from_me);
    let row: gtk::Widget = outer.clone().upcast();
    outer.add_css_class("message-row");

    let bubble = gtk::Box::new(gtk::Orientation::Vertical, 4);
    bubble.add_css_class("card");
    bubble.add_css_class("bubble");
    // Stickers stand on their own, without a bubble behind them.
    if matches!(m.content, Content::Sticker { .. }) {
        bubble.add_css_class("sticker");
    }
    if m.key.from_me {
        bubble.add_css_class("outgoing");
    } else {
        // In a chat of two, it is always the other one.
        bubble.add_css_class(&util::sender_class(ui, m.key.sender.as_deref().unwrap_or(&m.key.chat)));
    }
    if ui.chat.marked().is_some_and(|k| k.id == m.key.id) {
        bubble.add_css_class("replying");
    }
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 4);
    inner.add_css_class("bubble-content");
    bubble.append(&inner);

    // In a group, who wrote it: picture beside the bubble, name in it; both
    // open their contact info. A direct chat has only one other person.
    let sender = m.key.sender.as_deref().filter(|_| !m.key.from_me && ui.backend.store().kind_of(&m.key.chat) == ChatKind::Group);
    let mut picture = None;
    if let Some(sender) = sender {
        // Someone not in the address book: their number, and the name they
        // chose for themselves beside it, dimmed (`+49 … ~Name`), as WhatsApp does.
        let (display, push) = ui.chat.sender_label(ui, sender);
        let a = crate::avatars::avatar_opening_info(ui, sender, &display, 32);
        a.set_valign(gtk::Align::Start);
        a.set_margin_end(8);
        picture = Some(a);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        // Only the names open the info: the rest of the line is the bubble's.
        row.set_halign(gtk::Align::Start);
        crate::avatars::opens_info(ui, &row, sender);
        let name = util::words(Some(&display));
        name.add_css_class("heading");
        name.add_css_class("accent");
        name.add_css_class(&util::sender_class(ui, sender));
        name.set_xalign(0.0);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        row.append(&name);
        if let Some(push) = push {
            let p = util::words(Some(&format!("~{push}")));
            p.add_css_class("caption");
            p.add_css_class("dim-label");
            p.set_ellipsize(gtk::pango::EllipsizeMode::End);
            row.append(&p);
        }
        inner.append(&row);
    }
    if m.forwarded {
        let f = util::words(Some(&fl!("forwarded-label")));
        f.add_css_class("caption");
        f.add_css_class("dim-label");
        f.set_xalign(0.0);
        inner.append(&f);
    }
    if let Some(q) = &m.quoted {
        inner.append(&quote_block(ui, q));
    }
    let mut meta = util::format_time(m.timestamp);
    if m.edited && !m.revoked {
        meta = fl!("message-edited", time = meta.as_str());
    }
    if m.starred {
        meta = format!("★ {meta}");
    }
    if m.pinned {
        meta = format!("📌 {meta}");
    }
    let time = util::words(Some(&meta));
    time.add_css_class("caption");
    time.add_css_class("dim-label");
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    footer.set_halign(gtk::Align::End);
    footer.append(&time);
    // A call has no delivery to show.
    if m.key.from_me && !matches!(m.content, Content::Call { .. }) {
        footer.append(&util::ticks(m.status));
    }
    // The time goes beside the text's last line when it fits there.
    let (content, footer_placed) = content_widget(ui, m, &footer);
    inner.append(&content);
    if !footer_placed {
        inner.append(&footer);
    }

    // A call's line has no menu: nothing to reply to, react to or forward.
    let menu = (!m.revoked && !matches!(m.content, Content::Call { .. })).then(|| attach_message_menu(ui, &row, &bubble, m));
    let mut wrap: gtk::Widget = bubble.clone().upcast();
    // Reactions float over the bubble's lower edge.
    if !m.reactions.is_empty() {
        let over = gtk::Overlay::new();
        over.set_child(Some(&bubble));
        bubble.set_margin_bottom(14);
        let chip = reaction_chip(ui, m);
        chip.set_halign(if m.key.from_me { gtk::Align::End } else { gtk::Align::Start });
        chip.set_valign(gtk::Align::End);
        chip.set_margin_start(10);
        chip.set_margin_end(10);
        over.add_overlay(&chip);
        wrap = over.upcast();
    }
    let reacts = !m.revoked
        && !matches!(m.content, Content::System { .. } | Content::Notice { .. } | Content::Unsupported { .. } | Content::Call { .. });
    // In a narrow window the message has all the room; its menu opens with a right
    // click, too.
    if let Some(p) = &picture {
        outer.set_picture(p);
    }
    outer.set_bubble(&wrap);
    if let Some(menu) = menu {
        let count = 2 + i32::from(reacts) + i32::from(has_file(m)) + i32::from(ui.backend.can_edit(m));
        outer.set_buttons(count, glib::clone!(
            #[weak] ui,
            #[strong] m,
            #[upgrade_or_else] || gtk::Box::default().upcast(),
            move || message_actions(&ui, &m, reacts, menu).upcast()
        ));
    }
    row
}

/// One scrolling by code; a newer one ends it.
struct Scroll {
    number: u64,
    newest: Rc<Cell<u64>>,
}

impl Scroll {
    fn is_current(&self) -> bool {
        self.newest.get() == self.number
    }
}

fn message_of(row: &glib::BoxedAnyObject) -> Option<ChatMessage> {
    match &*row.borrow::<Entry>() {
        Entry::Message(m) => Some((**m).clone()),
        _ => None,
    }
}

/// The widget of the message `id`, if the list has one for it.
fn row_of(view: &gtk::ListView, id: &str) -> Option<gtk::Widget> {
    let mut row = view.first_child();
    while let Some(r) = row {
        if let Some(bin) = r.first_child().and_downcast::<Row>().filter(|b| b.message() == id) {
            return Some(bin.upcast());
        }
        row = r.next_sibling();
    }
    None
}

/// The bubble in a message's row.
fn bubble_of(row: &gtk::Widget) -> Option<gtk::Widget> {
    if row.has_css_class("bubble") {
        return Some(row.clone());
    }
    let mut child = row.first_child();
    while let Some(c) = child {
        if let Some(bubble) = bubble_of(&c) {
            return Some(bubble);
        }
        child = c.next_sibling();
    }
    None
}

/// As close to the end as counts as being there, in pixels.
const AT_BOTTOM: f64 = 40.0;

/// So near an end of the list, in pixels, more is read there. If that takes as much away
/// at the other end (`full`), it must not reach what is on screen: in a high window,
/// the whole list is only a few screens.
fn ahead(adj: &gtk::Adjustment, full: bool) -> f64 {
    let wanted = AHEAD * adj.page_size();
    if full { wanted.min((adj.upper() - adj.page_size()) / 3.0) } else { wanted }
}

/// How much of the list lies below what is in view.
fn below(adj: &gtk::Adjustment) -> f64 {
    adj.upper() - (adj.value() + adj.page_size())
}

/// Shows the button to the bottom more than about half a screen above the end,
/// if the newest messages are not in the list at all, or if unread ones wait.
fn show_jump(jump: &gtk::Revealer, adj: &gtk::Adjustment, at_end: bool, following: bool, unread: u32) {
    let show = !at_end || below(adj) > adj.page_size() / 2.0 || (unread > 0 && !following);
    jump.set_reveal_child(show);
    // A hidden button must not catch clicks meant for the messages below it.
    jump.set_can_target(show);
}

/// Pairs each message with its day label (computed off the UI thread).
fn with_days(messages: Vec<ChatMessage>) -> Vec<(ChatMessage, String)> {
    messages.into_iter().map(|m| {
        let day = util::format_day(m.timestamp);
        (m, day)
    }).collect()
}

/// The list's top row: loading older messages, and what the phone answered.
fn older_row(ui: &Rc<Ui>, state: PhoneHistory) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.set_halign(gtk::Align::Center);
    row.set_margin_top(10);
    row.set_margin_bottom(6);
    let note = |text: &str| {
        let l = gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).build();
        l.add_css_class("dim-label");
        l
    };
    let button = |text: &str| {
        let b = gtk::Button::with_label(text);
        b.add_css_class("flat");
        b.connect_clicked(glib::clone!(
            #[strong] ui,
            move |_| ui.chat.load_older(&ui)
        ));
        b
    };
    match state {
        PhoneHistory::Idle | PhoneHistory::NotAsked => row.append(&button(&fl!("load-older-messages"))),
        PhoneHistory::Loading { .. } => {
            let spinner = adw::Spinner::new();
            spinner.set_size_request(20, 20);
            row.append(&spinner);
            row.append(&note(&fl!("loading-older-from-phone")));
        }
        PhoneHistory::NoAnswer => {
            row.append(&note(&fl!("phone-did-not-answer")));
            row.append(&button(&fl!("try-again")));
        }
        PhoneHistory::NothingSent => {
            row.append(&note(&fl!("phone-sent-nothing")));
            row.append(&button(&fl!("try-again")));
        }
        PhoneHistory::PhoneOnly => row.append(&note(&fl!("older-only-on-phone"))),
        // The chat's beginning: nothing to show.
        PhoneHistory::Exhausted => {
            row.set_margin_top(0);
            row.set_margin_bottom(0);
        }
    }
    row.upcast()
}

/// The spinner above the newest message while the chat loads.
fn loading_row() -> gtk::Widget {
    let spinner = adw::Spinner::new();
    spinner.set_size_request(24, 24);
    spinner.set_halign(gtk::Align::Center);
    spinner.set_margin_top(12);
    spinner.set_margin_bottom(12);
    spinner.set_tooltip_text(Some(&fl!("loading-messages")));
    spinner.upcast()
}

fn day_separator(day: &str) -> gtk::Widget {
    let sep = util::words(Some(day));
    sep.add_css_class("caption");
    sep.add_css_class("dim-label");
    sep.add_css_class("day-label");
    sep.upcast()
}

/// Reply preview: accent bar, sender in accent, up to three lines of text.
/// "You" or the sender's name, for the reply frame above the composer.
pub fn sender_label(ui: &Rc<Ui>, key: &MsgKey) -> String {
    if key.from_me {
        return fl!("you");
    }
    let who = key.sender.clone().unwrap_or_else(|| key.chat.clone());
    ui.backend.store().display_name(&who)
}

fn quote_block(ui: &Rc<Ui>, q: &serpents_core::Quoted) -> gtk::Box {
    let who = match q.sender.as_deref() {
        Some(s) if util::is_me(ui, s) => fl!("you"),
        Some(s) => ui.backend.store().display_name(s),
        None => fl!("reply"),
    };
    let block = gtk::Box::new(gtk::Orientation::Vertical, 1);
    block.add_css_class("quote");
    let name = util::words(Some(&who));
    name.add_css_class("quote-sender");
    if let Some(sender) = q.sender.as_deref().filter(|s| !util::is_me(ui, s)) {
        name.add_css_class(&util::sender_class(ui, sender));
    }
    name.add_css_class("caption-heading");
    name.set_xalign(0.0);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    block.append(&name);
    // Three lines of it are seen.
    let text = util::words(Some(&util::shortened(&q.text(), 500)));
    text.set_xalign(0.0);
    text.set_wrap(true);
    text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    text.set_lines(3);
    text.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.set_max_width_chars(60);
    text.add_css_class("dim-label");
    text.add_css_class("caption");
    block.append(&text);
    block
}

/// Hover-only buttons (in `bar`) stay visible while their popover is open.
fn keep_shown_while_open(button: &gtk::MenuButton, bar: &gtk::Box) {
    button.connect_active_notify(glib::clone!(
        #[weak] bar,
        move |b| {
            if b.is_active() {
                bar.add_css_class("shown");
            } else {
                bar.remove_css_class("shown");
            }
        }
    ));
}

fn send_reaction(ui: &Rc<Ui>, key: &MsgKey, emoji: &str) {
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[strong] key,
        #[to_owned] emoji,
        async move { backend.react(&key, &emoji).await }
    ), |_, _| {});
}

/// Smiley next to the bubble (on hover): quick reactions plus the full
/// emoji chooser. Choosing your current reaction again removes it.
/// Beside the bubble, while the pointer is over the message: react, reply, download (a
/// file), edit (our own), and the message's menu.
fn message_actions(ui: &Rc<Ui>, m: &ChatMessage, reacts: bool, menu: Rc<Vec<MenuEntry>>) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.set_valign(gtk::Align::Center);
    bar.add_css_class("msg-hover");
    bar.add_css_class("msg-actions");
    if reacts {
        bar.append(&react_button(ui, m, &bar));
    }
    let reply = gtk::Button::from_icon_name("mail-reply-sender-symbolic");
    reply.set_tooltip_text(Some(&fl!("reply")));
    util::tint(&reply, "blue");
    let (weak, preview) = (Rc::downgrade(ui), m.preview());
    reply.connect_clicked(glib::clone!(
        #[strong(rename_to = key)] m.key,
        move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.chat.start_reply(&ui, &key, &preview);
            }
        }
    ));
    bar.append(&reply);
    if has_file(m) {
        bar.append(&save_button(ui, m, &bar));
    }
    if ui.backend.can_edit(m) {
        let edit = gtk::Button::from_icon_name("document-edit-symbolic");
        edit.set_tooltip_text(Some(&fl!("edit")));
        util::tint(&edit, "orange");
        edit.connect_clicked(glib::clone!(
            #[weak] ui,
            #[strong] m,
            move |_| {
                ui.chat.start_edit(&ui, &m);
            }
        ));
        // It may get too old while its row is there.
        let pointer = gtk::EventControllerMotion::new();
        pointer.connect_enter(glib::clone!(
            #[weak] ui,
            #[weak] edit,
            #[strong] m,
            move |_, _, _| edit.set_visible(ui.backend.can_edit(&m))
        ));
        bar.add_controller(pointer);
        bar.append(&edit);
    }
    let more = gtk::MenuButton::builder().icon_name("view-more-horizontal-symbolic").tooltip_text(fl!("menu")).build();
    // The menu's widgets are built when it is first opened: a row is built
    // whenever it scrolls into view, a menu rarely.
    more.set_create_popup_func(move |b| {
        if b.popover().is_none() {
            b.set_popover(Some(&crate::icon_menu::popover(&menu)));
        }
    });
    keep_shown_while_open(&more, &bar);
    bar.append(&more);
    let mut button = bar.first_child();
    while let Some(b) = button {
        b.add_css_class("flat");
        b.add_css_class("circular");
        button = b.next_sibling();
    }
    bar
}

/// Whether a message has a file that one may keep: not one to be seen once.
fn has_file(m: &ChatMessage) -> bool {
    m.content.is_media() && !m.content.is_view_once()
}

/// A message's file, downloaded if it is not here yet.
fn fetch_file(ui: &Ui, m: &ChatMessage) -> impl Future<Output = serpents_core::Result<std::path::PathBuf>> + 'static {
    let (backend, key) = (ui.backend.clone(), m.key.clone());
    async move { backend.download_media(&key).await }
}

/// Asks where a message's file is to be kept.
fn save_file(ui: &Rc<Ui>, m: &ChatMessage, path: &std::path::Path) {
    let name = match &m.content {
        Content::Document { file_name, .. } if !file_name.is_empty() => Some(file_name.as_str()),
        _ => None,
    };
    util::save_as(ui, path, name);
}

/// Downloads a message's file, and asks where to keep it.
fn save_button(ui: &Rc<Ui>, m: &ChatMessage, bar: &gtk::Box) -> gtk::Button {
    let button = gtk::Button::from_icon_name("folder-download-symbolic");
    button.set_tooltip_text(Some(&fl!("download")));
    util::tint(&button, "teal");
    button.connect_clicked(glib::clone!(
        #[weak] ui,
        #[strong] m,
        #[weak] bar,
        move |b| {
            // Large files, or those only the phone has, take a while.
            b.set_sensitive(false);
            b.set_child(Some(&adw::Spinner::new()));
            bar.add_css_class("shown");
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] m,
                #[weak] b,
                #[weak] bar,
                async move {
                    let file = fetch_file(&ui, &m).await;
                    b.set_icon_name("folder-download-symbolic");
                    b.set_sensitive(true);
                    bar.remove_css_class("shown");
                    match file {
                        Ok(path) => save_file(&ui, &m, &path),
                        Err(e) => {
                            log::warn!("no file to save: {}", e.detail());
                            ui.toast(e.message());
                        }
                    }
                }
            ));
        }
    ));
    button
}

fn react_button(ui: &Rc<Ui>, m: &ChatMessage, bar: &gtk::Box) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .icon_name(crate::icon("reaction-add"))
        .tooltip_text(fl!("react"))
        .build();
    keep_shown_while_open(&button, bar);
    util::tint(&button, "yellow");
    // The picker is built when first opened (most rows never open it).
    button.set_create_popup_func(glib::clone!(
        #[strong] ui,
        #[strong] m,
        move |button| {
            if button.popover().is_none() {
                button.set_popover(Some(&reaction_picker(&ui, &m, button)));
            }
        }
    ));
    button
}

fn reaction_picker(ui: &Rc<Ui>, m: &ChatMessage, button: &gtk::MenuButton) -> gtk::Popover {
    let mine = m.reactions.iter().find(|r| r.sender == ME).map(|r| r.emoji.clone());
    let popover = gtk::Popover::new();
    popover.add_css_class("reaction-picker");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    for e in QUICK_REACTIONS {
        let b = gtk::Button::with_label(e);
        b.add_css_class("flat");
        b.add_css_class("circular");
        if mine.as_deref() == Some(e) {
            b.add_css_class("mine");
        }
        let (pop, chosen) = (popover.downgrade(), mine.as_deref() == Some(e));
        b.connect_clicked(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = key)] m.key,
            move |_| {
                if let Some(p) = pop.upgrade() {
                    p.popdown();
                }
                send_reaction(&ui, &key, if chosen { "" } else { e });
            }
        ));
        row.append(&b);
    }
    let more = gtk::Button::from_icon_name("list-add-symbolic");
    more.add_css_class("flat");
    more.add_css_class("circular");
    more.set_tooltip_text(Some(&fl!("more-emoji")));
    let (pop, anchor) = (popover.downgrade(), button.downgrade());
    more.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = key)] m.key,
        move |_| {
            if let Some(p) = pop.upgrade() {
                p.popdown();
            }
            let Some(anchor) = anchor.upgrade() else { return };
            let chooser = gtk::EmojiChooser::new();
            chooser.set_parent(&anchor);
            chooser.connect_emoji_picked(glib::clone!(
                #[strong] ui,
                #[strong] key,
                move |_, e| send_reaction(&ui, &key, e)
            ));
            chooser.connect_closed(|c| {
                glib::idle_add_local_once(glib::clone!(
                    #[strong] c,
                    move || c.unparent()
                ));
            });
            chooser.popup();
        }
    ));
    row.append(&more);
    popover.set_child(Some(&row));
    popover
}

/// Floating pill with the reactions; your own one outlined in accent.
/// Click: who reacted, and removing your reaction.
fn reaction_chip(ui: &Rc<Ui>, m: &ChatMessage) -> gtk::MenuButton {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for r in &m.reactions {
        match counts.iter_mut().find(|(e, _)| *e == r.emoji) {
            Some(c) => c.1 += 1,
            None => counts.push((r.emoji.clone(), 1)),
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    let mut text: String = counts.iter().take(3).map(|(e, _)| e.as_str()).collect();
    if m.reactions.len() > 1 {
        text.push_str(&format!(" {}", m.reactions.len()));
    }
    let label = util::words(Some(&text));
    let chip = gtk::MenuButton::builder().child(&label).tooltip_text(fl!("reactions")).build();
    chip.add_css_class("reaction-chip");
    if m.reactions.iter().any(|r| r.sender == ME) {
        chip.add_css_class("mine");
    }

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("boxed-list");
    let popover = gtk::Popover::new();
    for r in &m.reactions {
        let me = r.sender == ME;
        let row = adw::ActionRow::builder()
            .title(if me { fl!("you") } else { ui.backend.store().display_name(&r.sender) })
            .subtitle(if me { fl!("click-to-remove") } else { String::new() })
            .activatable(true)
            .build();
        let emoji = util::words(Some(&r.emoji));
        emoji.add_css_class("title-2");
        row.add_suffix(&emoji);
        if me {
            let pop = popover.downgrade();
            row.connect_activated(glib::clone!(
                #[strong] ui,
                #[strong(rename_to = key)] m.key,
                move |_| {
                    if let Some(p) = pop.upgrade() {
                        p.popdown();
                    }
                    send_reaction(&ui, &key, "");
                }
            ));
        } else {
            row.add_prefix(&crate::avatars::avatar(ui, &r.sender, &row.title(), 32));
            row.set_tooltip_text(Some(&fl!("contact-info")));
            let pop = popover.downgrade();
            row.connect_activated(glib::clone!(
                #[strong] ui,
                #[strong(rename_to = who)] r.sender,
                move |_| {
                    if let Some(p) = pop.upgrade() {
                        p.popdown();
                    }
                    crate::chat_info::show_of(&ui, &who);
                }
            ));
        }
        list.append(&row);
    }
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .propagate_natural_width(true)
        .max_content_height(320)
        .build();
    list.set_size_request(260, -1);
    popover.set_child(Some(&scroll));
    chip.set_popover(Some(&popover));
    chip
}

/// Calls `show` when hidden text in the label is clicked.
fn on_reveal(label: &gtk::Label, show: impl Fn(&gtk::Label) + 'static) {
    let show = Rc::new(show);
    label.connect_activate_link(move |label, uri| {
        if uri != util::SPOILER {
            return if crate::stickers::open_link(uri) { glib::Propagation::Stop } else { glib::Propagation::Proceed };
        }
        // Later: the label is still busy with the link that goes away.
        glib::idle_add_local_once(glib::clone!(
            #[strong] show,
            #[weak] label,
            move || show(&label)
        ));
        glib::Propagation::Stop
    });
}

/// A message's text, with clickable links and without blank space at its end.
fn message_text(t: &str, styles: &[StyledRange]) -> gtk::Label {
    let text = t.trim_end().to_string();
    let styles: Vec<StyledRange> = styles.iter().map(|s| StyledRange { end: s.end.min(text.len()), ..*s }).collect();
    let l = util::words(None);
    l.set_markup(&util::message_markup(&text, &styles, false));
    on_reveal(&l, move |l| l.set_markup(&util::message_markup(&text, &styles, true)));
    util::wrap_words(&l, t);
    l.set_xalign(0.0);
    l.set_selectable(true);
    l.set_max_width_chars(60);
    l
}

/// A call in the chat, as WhatsApp shows it: its kind, what became of it
/// (missed ones in red) and, on a click, the same kind of call again.
fn call_line(ui: &Rc<Ui>, m: &ChatMessage, video: bool, result: serpents_core::CallResult, duration: i64) -> gtk::Widget {
    let (title, detail) = result.line(video, m.key.from_me, duration);
    let missed = !m.key.from_me && matches!(result, serpents_core::CallResult::Missed | serpents_core::CallResult::Cancelled | serpents_core::CallResult::Rejected);
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let icon = gtk::Image::from_icon_name(match (video, missed) {
        (true, _) => "camera-video-symbolic",
        (false, true) => "call-missed-symbolic",
        (false, false) if m.key.from_me => "call-outgoing-symbolic",
        (false, false) => "call-incoming-symbolic",
    });
    icon.set_pixel_size(20);
    icon.add_css_class("call-line-icon");
    if missed {
        icon.add_css_class("error");
    }
    line.append(&icon);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let heading = util::words(Some(&title));
    heading.set_xalign(0.0);
    heading.add_css_class("heading");
    if missed {
        heading.add_css_class("error");
    }
    let sub = util::words(Some(&detail));
    sub.set_xalign(0.0);
    sub.add_css_class("caption");
    sub.add_css_class("dim-label");
    if result == serpents_core::CallResult::Connected && duration == 0 {
        count_call(&sub, &m.key.id);
    }
    text.append(&heading);
    text.append(&sub);
    line.append(&text);
    let button = gtk::Button::builder().child(&line).halign(gtk::Align::Start).build();
    button.add_css_class("flat");
    button.add_css_class("call-line");
    button.set_tooltip_text(Some(&if video { fl!("call-again-video") } else { fl!("call-again-voice") }));
    button.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = chat)] m.key.chat,
        move |_| {
            if video {
                dialogs::start_video_call(&ui, &chat);
            } else {
                dialogs::start_call(&ui, &chat);
            }
        }
    ));
    button.upcast()
}

/// Shows in `label` for how long the call of the message `id` has gone on by now, if it
/// still does. Once it is over, the message changes and is shown anew.
fn count_call(label: &gtk::Label, id: &str) {
    let Some(call) = id.strip_prefix(&serpents_core::store::call_line_id("")).map(str::to_string) else { return };
    label.add_css_class("numeric");
    let show = move |label: &gtk::Label| {
        let talked = dialogs::talked(&call);
        if let Some(t) = talked {
            label.set_label(&crate::player::clock(t));
        }
        talked.is_some()
    };
    show(label);
    // It may hear of the call before the call's window does.
    let patience = Cell::new(3);
    let label = label.downgrade();
    glib::timeout_add_seconds_local(1, move || {
        let Some(label) = label.upgrade() else { return glib::ControlFlow::Break };
        if !show(&label) {
            patience.set(patience.get() - 1);
        }
        if patience.get() > 0 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
    });
}

/// A system message ("Anna added Ben"): centred, without a bubble.
fn info_row(ui: &Rc<Ui>, m: &ChatMessage, info: &serpents_core::info::Info) -> gtk::Widget {
    let label = util::words(Some(&info_text(ui, &m.key.chat, info)));
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_justify(gtk::Justification::Center);
    label.set_max_width_chars(60);
    label.set_selectable(false);
    label.add_css_class("system-message");
    label.set_tooltip_text(Some(&util::format_time(m.timestamp)));
    label.set_halign(gtk::Align::Center);
    label.set_margin_start(24);
    label.set_margin_end(24);
    label.upcast()
}

/// A system message worded for the chat `chat`, with the names saved now.
pub fn info_text(ui: &Ui, chat: &str, info: &serpents_core::info::Info) -> String {
    let store = ui.backend.store();
    let name = |j: &str| store.display_name(j);
    let is_me = |j: &str| util::is_me(ui, j);
    let community = store.kind_of(chat) == ChatKind::Group
        && store.chat(chat).ok().flatten().is_some_and(|c| c.kind == ChatKind::Community);
    info.text(&serpents_core::info::InfoContext { name: &name, is_me: &is_me, community })
}

/// The message body, and whether `footer` (the time) was placed inside it.
fn content_widget(ui: &Rc<Ui>, m: &ChatMessage, footer: &gtk::Box) -> (gtk::Widget, bool) {
    let text_label = |t: &str| message_text(t, &m.styles).upcast::<gtk::Widget>();
    // For text the message ends with: the time joins it.
    let placed = Cell::new(false);
    let last_text = |t: &str| {
        let t = t.trim_end();
        // Of a very long one the beginning, and more of it on request.
        let shown = ui.chat.read_on.borrow().get(&m.key.id).copied();
        let end = if shown.is_none() && t.chars().nth(LONG).is_none() { t.len() } else { util::cut(t, shown.unwrap_or(BEGINNING)) };
        if end < t.len() {
            let part = gtk::Box::new(gtk::Orientation::Vertical, 4);
            part.append(&message_text(&t[..end], &m.styles));
            let more = gtk::Button::with_label(&fl!("read-more"));
            more.add_css_class("flat");
            more.set_halign(gtk::Align::Start);
            let (id, next) = (m.key.id.clone(), t[..end].chars().count() + MORE);
            more.connect_clicked(glib::clone!(
                #[weak] ui,
                move |_| {
                    ui.chat.read_on.borrow_mut().insert(id.clone(), next);
                    ui.chat.redraw(&id);
                }
            ));
            part.append(&more);
            return part.upcast::<gtk::Widget>();
        }
        // Looking for the time's place takes several layouts.
        if shown.is_some() {
            return text_label(t);
        }
        placed.set(true);
        crate::timed_text::TimedText::new(&message_text(t, &m.styles), footer).upcast::<gtk::Widget>()
    };
    let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
    match &m.content {
        Content::Text { text } => column.append(&last_text(text)),
        c if c.is_view_once() && view_once_note(ui, m, &column) => {}
        Content::Video { caption, view_once: false, .. } => {
            column.append(&crate::media_view::video(ui, m));
            if let Some(c) = caption {
                column.append(&last_text(c));
            }
        }
        Content::Image { caption, view_once: false, .. } => {
            column.append(&crate::image_view::inline(ui, m));
            if let Some(c) = caption {
                column.append(&last_text(c));
            }
        }
        Content::Image { caption, thumbnail, view_once, .. }
        | Content::Video { caption, thumbnail, view_once, .. } => {
            let is_video = matches!(m.content, Content::Video { .. });
            if let Some(tex) = util::texture_from_bytes(thumbnail) {
                let pic = gtk::Picture::for_paintable(&tex);
                pic.set_content_fit(gtk::ContentFit::Cover);
                let pic = util::fixed_size(&pic, 240, 180);
                pic.set_halign(gtk::Align::Start);
                column.append(&pic);
            }
            let label = match (is_video, view_once) {
                (_, true) => fl!("open-view-once"),
                (true, _) => fl!("play-video-button"),
                _ => fl!("open-photo"),
            };
            column.append(&download_button(ui, m, &label));
            if let Some(c) = caption {
                column.append(&last_text(c));
            }
        }
        Content::Audio { .. } => column.append(&crate::media_view::audio(ui, m)),
        // Always described by `view_once_note`.
        Content::ViewOnce => {}
        Content::Call { video, result, duration } => column.append(&call_line(ui, m, *video, *result, *duration)),
        // Rows of their own (`info_row`).
        Content::Info(info) => column.append(&text_label(&info_text(ui, &m.key.chat, info))),
        Content::Document { file_name, size, caption, .. } => {
            column.append(&download_button(ui, m, &format!("📄 {file_name} ({})", glib::format_size(*size))));
            if let Some(c) = caption {
                column.append(&last_text(c));
            }
        }
        Content::Sticker { .. } => column.append(&crate::stickers::message_sticker(ui, m)),
        Content::Contact { display_name, vcard } => {
            column.append(&text_label(&format!("👤 {display_name}")));
            let phone = vcard.lines().find(|l| l.starts_with("TEL")).and_then(|l| l.rsplit(':').next()).unwrap_or("");
            if !phone.is_empty() {
                let b = gtk::Button::with_label(&fl!("message-contact"));
                b.connect_clicked(glib::clone!(
                    #[strong] ui,
                    #[to_owned] phone,
                    move |_| {
                        if let Ok(jid) = ui.backend.address_of_number(&phone) {
                            ui.chat.open(&ui, &jid);
                        }
                    }
                ));
                column.append(&b);
            }
        }
        Content::Location { latitude, longitude, name, address, live } => {
            let place = name.clone().unwrap_or_else(|| fl!("location"));
            let place = if *live { fl!("live-location", place = place) } else { place };
            let title = format!("📍 {place}{}", address.as_ref().map(|a| format!("\n{a}")).unwrap_or_default());
            column.append(&text_label(&title));
            let b = gtk::Button::with_label(&fl!("open-map"));
            let uri = format!("geo:{latitude},{longitude}");
            b.connect_clicked(glib::clone!(
                #[strong] ui,
                move |_| util::open_uri(&ui, &uri)
            ));
            column.append(&b);
        }
        Content::Poll { question, selectable, .. } => {
            column.append(&text_label(&format!("📊 {question}")));
            let hint = util::words(Some(&if *selectable == 1 { fl!("poll-select-one") } else { fl!("poll-select-many") }));
            hint.add_css_class("caption");
            hint.add_css_class("dim-label");
            hint.set_xalign(0.0);
            column.append(&hint);
            let mine: Vec<String> = m
                .poll_tally
                .iter()
                .filter(|t| t.voters.iter().any(|v| v == ME))
                .map(|t| t.option.clone())
                .collect();
            // Bars show each option's share of the people who voted.
            let voters: std::collections::HashSet<&String> = m.poll_tally.iter().flat_map(|t| &t.voters).collect();
            let total = voters.len();
            let mut group_leader: Option<gtk::CheckButton> = None;
            for t in &m.poll_tally {
                let check = gtk::CheckButton::new();
                let option = util::words(Some(&t.option));
                option.set_wrap(true);
                option.set_wrap_mode(gtk::pango::WrapMode::WordChar);
                option.set_xalign(0.0);
                option.set_hexpand(true);
                check.set_child(Some(&option));
                if *selectable == 1 {
                    match &group_leader {
                        Some(l) => check.set_group(Some(l)),
                        None => group_leader = Some(check.clone()),
                    }
                }
                check.set_active(mine.contains(&t.option));
                let single = *selectable == 1;
                check.connect_toggled(glib::clone!(
                    #[strong] ui,
                    #[strong(rename_to = key)] m.key,
                    #[strong(rename_to = option)] t.option,
                    #[strong] mine,
                    move |c| {
                        let mut chosen: Vec<String> = if single { vec![] } else { mine.clone() };
                        chosen.retain(|o| o != &option);
                        if c.is_active() {
                            chosen.push(option.clone());
                        } else if single {
                            return;
                        }
                        ui.spawn(glib::clone!(
                            #[strong(rename_to = backend)] ui.backend,
                            #[strong] key,
                            async move { backend.polls().supported()?.vote_poll(&key, chosen).await }
                        ), |_, _| {});
                    }
                ));
                let count = util::words(Some(&t.voters.len().to_string()));
                count.add_css_class("dim-label");
                count.set_valign(gtk::Align::Start);
                count.set_margin_top(2);
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                line.append(&check);
                line.append(&count);
                check.set_hexpand(true);
                let bar = gtk::ProgressBar::new();
                bar.add_css_class("poll-bar");
                bar.set_fraction(if total == 0 { 0.0 } else { t.voters.len() as f64 / total as f64 });
                // Under the option's text, not under its check box.
                bar.set_margin_start(28);
                let option_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
                option_box.append(&line);
                option_box.append(&bar);
                column.append(&option_box);
            }
            let view = gtk::Button::with_label(&match total {
                0 => fl!("view-votes"),
                n => fl!("view-votes-count", count = n),
            });
            view.add_css_class("flat");
            view.add_css_class("poll-votes");
            view.connect_clicked(glib::clone!(
                #[strong] ui,
                #[strong(rename_to = key)] m.key,
                move |_| dialogs::poll_votes(&ui, &key)
            ));
            column.append(&view);
            // A poll from history may have come without its votes: ask the
            // phone for it once more (once per session, see `refresh_from_phone`).
            if total == 0 {
                glib::spawn_future_local(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong(rename_to = key)] m.key,
                    async move {
                        let _ = backend.refresh_from_phone(&key.chat, &key.id).await;
                    }
                ));
            }
        }
        Content::Event { name, description, start_ts, end_ts, location, call_link, cancelled } => {
            let mut text = format!("📅 {name}\n{}", util::format_time(*start_ts));
            if let Some(e) = end_ts {
                text.push_str(&format!(" – {}", util::format_time(*e)));
            }
            if let Some(d) = description {
                text.push_str(&format!("\n{d}"));
            }
            if let Some(l) = location {
                text.push_str(&format!("\n📍 {l}"));
            }
            if *cancelled {
                text.push('\n');
                text.push_str(&fl!("event-cancelled"));
            }
            column.append(&text_label(&text));
            if let Some(link) = call_link.clone().filter(|_| !cancelled) {
                let b = gtk::Button::with_label(&fl!("join-call"));
                b.connect_clicked(glib::clone!(
                    #[strong] ui,
                    move |_| dialogs::join_call(&ui, &link)
                ));
                column.append(&b);
            }
        }
        Content::System { text } => {
            let l = text_label(text);
            l.add_css_class("dim-label");
            column.append(&l);
        }
        Content::Notice { notice } => {
            let l = text_label(&notice.text());
            l.add_css_class("dim-label");
            column.append(&l);
        }
        Content::GroupInvite { name, caption } => {
            let invite = fl!("group-invite-message", name = name.as_str());
            match caption.as_ref().filter(|c| !c.is_empty()) {
                Some(c) => {
                    column.append(&text_label(&invite));
                    column.append(&last_text(c));
                }
                None => column.append(&last_text(&invite)),
            }
        }
        Content::Unsupported { kind } => {
            log::debug!("message {}: cannot show {kind:?}", m.key.id);
            let l = text_label(&fl!("unsupported-message", app = crate::app_name()));
            l.add_css_class("dim-label");
            column.append(&l);
        }
    }
    (column.upcast(), placed.get())
}

/// View-once media that cannot be opened here: what became of it. Received ones
/// only ever open on the phone, which WhatsApp sends them to alone. Returns
/// `false`, adding nothing, if the file is available.
fn view_once_note(ui: &Rc<Ui>, m: &ChatMessage, column: &gtk::Box) -> bool {
    use serpents_core::ViewOnceState::*;
    let now = glib::DateTime::now_utc().map(|t| t.to_unix()).unwrap_or_default();
    let Some(state) = m.view_once_state(now) else { return false };
    // Opened while the app was not told (or before it kept track): ask the phone,
    // once per session. The row is rebuilt if it was.
    if state != Opened {
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[strong(rename_to = key)] m.key,
            async move {
                let _ = backend.refresh_from_phone(&key.chat, &key.id).await;
            }
        ));
    }
    let kind = m.content.view_once_kind();
    let text = match state {
        Opened => fl!("view-once-opened"),
        _ if ui.backend.has_media_file(&m.key) => return false,
        Expired => fl!("view-once-expired", kind = kind),
        // Sent from the phone: the other side may still open it.
        Unopened if m.key.from_me => fl!("view-once-sent-elsewhere", kind = kind),
        Unopened => fl!("view-once-on-phone", kind = kind),
    };
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let icon = view_once_icon(state == Opened);
    icon.set_valign(gtk::Align::Start);
    line.append(&icon);
    let label = message_text(&text, &[]);
    label.add_css_class("dim-label");
    if state == Opened {
        label.add_css_class("view-once-opened");
    }
    line.append(&label);
    column.append(&line);
    true
}

/// WhatsApp's view-once symbol: a circle with a 1; once opened, a dashed circle.
fn view_once_icon(opened: bool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(18);
    area.set_content_height(18);
    area.add_css_class("view-once-icon");
    if !opened {
        area.add_css_class("unopened");
    }
    area.set_draw_func(move |area, cr, w, h| {
        let c = area.color();
        cr.set_source_rgba(f64::from(c.red()), f64::from(c.green()), f64::from(c.blue()), f64::from(c.alpha()));
        let (x, y) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        let r = x.min(y) - 1.5;
        cr.set_line_width(1.6);
        if opened {
            // Eight dashes around.
            let dash = std::f64::consts::TAU * r / 16.0;
            cr.set_dash(&[dash, dash], dash / 2.0);
            cr.arc(x, y, r, 0.0, std::f64::consts::TAU);
            let _ = cr.stroke();
            return;
        }
        cr.arc(x, y, r, 0.0, std::f64::consts::TAU);
        let _ = cr.stroke();
        // The 1: a stem with a flag.
        let s = r * 0.5;
        cr.move_to(x - s * 0.45, y - s * 0.55);
        cr.line_to(x + s * 0.1, y - s);
        cr.line_to(x + s * 0.1, y + s);
        let _ = cr.stroke();
    });
    area
}

fn download_button(ui: &Rc<Ui>, m: &ChatMessage, label: &str) -> gtk::Button {
    // With a file's name, which can be long and without spaces.
    let text = gtk::Label::builder().label(label).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).max_width_chars(50).xalign(0.0).build();
    let b = gtk::Button::builder().child(&text).halign(gtk::Align::Start).build();
    let view_once = m.content.is_view_once() && !m.key.from_me;
    b.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = key)] m.key,
        move |b| {
            b.set_sensitive(false);
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong] key,
                async move { backend.download_media(&key).await }
            ), glib::clone!(
                #[strong] key,
                #[strong] b,
                move |ui, path| {
                    b.set_sensitive(true);
                    // Opened here: opened everywhere.
                    if view_once {
                        ui.spawn(glib::clone!(
                            #[strong(rename_to = backend)] ui.backend,
                            #[strong] key,
                            async move { backend.mark_view_once_opened(&key).await }
                        ), |_, _| {});
                    }
                    util::open_file(ui, &path);
                }
            ));
        }
    ));
    b
}

/// The menus of a message, with their actions in `row`: returns the one for the button
/// beside it. That has no entries for what has a button there, too (react, reply,
/// download); the one for a right click on `anchor` does, as in a narrow window there is
/// no room for buttons.
fn attach_message_menu(ui: &Rc<Ui>, row: &gtk::Widget, anchor: &gtk::Box, m: &ChatMessage) -> Rc<Vec<MenuEntry>> {
    let mut buttons = vec![
        MenuEntry::new(fl!("reply"), "mail-reply-sender-symbolic", "blue", "msg.reply"),
        {
            let icon = crate::icon("reaction-add");
            let mut react: Vec<MenuEntry> =
                QUICK_REACTIONS.iter().enumerate().map(|(i, e)| MenuEntry::new(e.to_string(), &icon, "yellow", &format!("msg.react-{i}"))).collect();
            react.push(MenuEntry::new(fl!("remove-reaction"), "edit-clear-symbolic", "red", "msg.unreact"));
            MenuEntry::submenu(fl!("react"), &icon, "yellow", react)
        },
    ];
    if has_file(m) {
        buttons.push(MenuEntry::new(fl!("save-attachment"), "folder-download-symbolic", "teal", "msg.save"));
    }
    let group = gio::SimpleActionGroup::new();
    let mut menu = Vec::new();
    if matches!(m.content, Content::Sticker { .. }) {
        menu.extend(crate::stickers::message_menu(ui, m, &group));
    }
    if m.content.text().is_some() {
        menu.push(MenuEntry::new(fl!("copy"), "edit-copy-symbolic", "teal", "msg.copy"));
    }
    // View-once media is not passed on (WhatsApp does not allow it).
    if !m.content.is_view_once() {
        menu.push(MenuEntry::new(fl!("forward"), "mail-forward-symbolic", "green", "msg.forward"));
    }
    if let Some(pins) = ui.backend.pins().filter(|_| !m.revoked && !matches!(m.content, Content::Call { .. } | Content::Notice { .. })) {
        const ICON: &str = "view-pin-symbolic";
        menu.push(if m.pinned {
            MenuEntry::new(fl!("unpin"), ICON, "orange", "msg.unpin")
        } else {
            let durations = pins.durations().iter().map(|d| {
                let (label, action) = pin_action(*d);
                MenuEntry::new(label, if *d == PinDuration::Forever { ICON } else { "alarm-symbolic" }, "orange", &format!("msg.{action}"))
            });
            MenuEntry::submenu(fl!("pin"), ICON, "orange", durations.collect())
        });
    }
    if ui.backend.stars().is_some() {
        let (label, icon) = if m.starred { (fl!("unstar"), "starred-symbolic") } else { (fl!("star"), "non-starred-symbolic") };
        menu.push(MenuEntry::new(label, icon, "yellow", "msg.star"));
    }
    if ui.backend.can_edit(m) {
        menu.push(MenuEntry::if_enabled(fl!("edit"), "document-edit-symbolic", "orange", "msg.edit"));
    }
    if m.key.from_me && matches!(m.content, Content::Event { cancelled: false, .. }) {
        menu.push(MenuEntry::new(fl!("cancel-event"), "window-close-symbolic", "red", "msg.cancel-event"));
    }
    menu.push(MenuEntry::new(fl!("info"), "help-about-symbolic", "blue", "msg.info"));
    menu.push(MenuEntry::new(fl!("delete"), "user-trash-symbolic", "red", "msg.delete"));

    let add = |name: &str, f: MessageHandler| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(glib::clone!(
            #[strong] ui,
            #[strong] m,
            move |_, _| f(&ui, &m)
        ));
        group.add_action(&a);
    };
    add("reply", Box::new(|ui, m| ui.chat.start_reply(ui, &m.key, &m.preview())));
    for (i, e) in QUICK_REACTIONS.iter().enumerate() {
        add(&format!("react-{i}"), Box::new(glib::clone!(
            #[to_owned] e,
            move |ui, m| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong(rename_to = key)] m.key,
                    #[strong] e,
                    async move { backend.react(&key, e).await }
                ), |_, _| {});
            }
        )));
    }
    add("unreact", Box::new(|ui, m| {
        ui.spawn(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[strong(rename_to = key)] m.key,
            async move { backend.react(&key, "").await }
        ), |_, _| {});
    }));
    add("copy", Box::new(|ui, m| {
        if let Some(t) = m.content.text() {
            ui.window.clipboard().set_text(t);
            ui.toast(fl!("copied-plain"));
        }
    }));
    add("forward", Box::new(|ui, m| dialogs::forward(ui, &m.key)));
    for d in ui.backend.pins().map(|p| p.durations().to_vec()).unwrap_or_default() {
        add(pin_action(d).1, Box::new(move |ui, m| {
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong(rename_to = key)] m.key,
                async move { backend.pins().supported()?.pin_message(&key, Some(d)).await }
            ), |_, _| {});
        }));
    }
    add("unpin", Box::new(|ui, m| crate::pin_bar::unpin(ui, &m.key)));
    add("star", Box::new(|ui, m| {
        let star = !m.starred;
        ui.spawn(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[strong(rename_to = key)] m.key,
            async move { backend.stars().supported()?.star(&key, star).await }
        ), |_, _| {});
    }));
    add("save", Box::new(|ui, m| {
        ui.spawn(fetch_file(ui, m), glib::clone!(
            #[strong] m,
            move |ui, path| save_file(ui, &m, &path)
        ));
    }));
    add("edit", Box::new(|ui, m| ui.chat.start_edit(ui, m)));
    add("cancel-event", Box::new(|ui, m| {
        ui.spawn(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[strong(rename_to = key)] m.key,
            async move { backend.events().supported()?.cancel_event(&key).await }
        ), |ui, _| ui.toast(fl!("event-cancelled-toast")));
    }));
    add("info", Box::new(dialogs::message_info));
    add("delete", Box::new(dialogs::delete_message));
    // A message gets too old to be edited while its row is there.
    if let Some(edit) = group.lookup_action("edit").and_downcast::<gio::SimpleAction>() {
        let pointer = gtk::EventControllerMotion::new();
        pointer.connect_enter(glib::clone!(
            #[weak] ui,
            #[strong] m,
            move |_, _, _| edit.set_enabled(ui.backend.can_edit(&m))
        ));
        row.add_controller(pointer);
    }
    row.insert_action_group("msg", Some(&group));

    let all = buttons.into_iter().chain(menu.iter().cloned()).collect();
    crate::icon_menu::on_right_click(anchor, Rc::new(all));
    Rc::new(menu)
}

/// How pinning for so long is called, and its action.
fn pin_action(d: PinDuration) -> (String, &'static str) {
    match d {
        PinDuration::Day => (fl!("pin-24-hours"), "pin-day"),
        PinDuration::Week => (fl!("pin-7-days"), "pin-week"),
        PinDuration::Month => (fl!("pin-30-days"), "pin-month"),
        PinDuration::Forever => (fl!("pin-forever"), "pin-forever"),
    }
}

// ------------------------------------------------------- conversation menu

/// `blocked`: whether the person is; `None`: not known yet.
fn conversation_menu(ui: &Ui, chat: &serpents_core::ChatSummary, blocked: Option<bool>) -> Vec<MenuEntry> {
    let now = util::now();
    let mut menu = Vec::new();
    if crate::chat_info::has(ui, &chat.jid) {
        menu.push(MenuEntry::new(fl!("chat-info"), "help-about-symbolic", "blue", "conv.info"));
    }
    menu.push(MenuEntry::new(fl!("search-in-chat"), "system-search-symbolic", "blue", "app.search"));
    let changeable = chat.kind != ChatKind::Group || ui.backend.groups().is_some_and(|g| g.can_change_groups());
    if changeable {
        let timers = ui.backend.timers().iter().map(|secs| {
            let icon = if *secs == chat.ephemeral { "object-select-symbolic" } else { "" };
            MenuEntry::new(dialogs::timer_label(*secs), icon, "teal", &format!("conv.timer-{secs}"))
        });
        menu.push(MenuEntry::submenu(fl!("disappearing-messages"), "document-open-recent-symbolic", "teal", timers.collect()));
    }
    menu.push(MenuEntry::line());
    menu.push(MenuEntry::new(if chat.pinned > 0 { fl!("unpin-chat") } else { fl!("pin-chat") }, "view-pin-symbolic", "orange", "conv.pin"));
    menu.push(MenuEntry::new(if chat.archived { fl!("unarchive") } else { fl!("archive") }, "package-x-generic-symbolic", "teal", "conv.archive"));
    menu.push(util::mute_entry("conv", chat.is_muted(now)));
    menu.push(MenuEntry::new(fl!("mark-as-unread"), "mail-unread-symbolic", "blue", "conv.unread"));
    if ui.backend.has_favourites() {
        menu.push(crate::sidebar::favourite_entry(chat.favourite, "conv.favourite"));
    }
    let (label, icon) = if chat.locked { (fl!("unlock-chat"), "changes-allow-symbolic") } else { (fl!("lock-chat"), "changes-prevent-symbolic") };
    menu.push(MenuEntry::new(label, icon, "green", "conv.lock"));
    menu.push(MenuEntry::line());
    menu.push(MenuEntry::new(fl!("delete-chat"), "user-trash-symbolic", "red", "conv.delete"));
    if chat.kind == ChatKind::Direct && !ui.backend.store().is_me(&chat.jid) {
        menu.push(if blocked == Some(true) {
            MenuEntry::new(fl!("unblock"), "action-unavailable-symbolic", "green", "conv.unblock")
        } else {
            MenuEntry::new(fl!("block"), "action-unavailable-symbolic", "red", "conv.block")
        });
    } else if chat.kind == ChatKind::Group && changeable {
        menu.push(MenuEntry::new(fl!("exit-group"), "system-log-out-symbolic", "red", "conv.leave"));
    }
    menu
}

fn conversation_actions(ui: &Rc<Ui>, chat: &serpents_core::ChatSummary) -> gio::SimpleActionGroup {
    use serpents_core::ChatAction as A;
    let group = gio::SimpleActionGroup::new();
    let now = util::now();
    let mut chat_actions: Vec<(&str, A)> = vec![
        ("pin", A::Pin(chat.pinned == 0)),
        ("archive", A::Archive(!chat.archived)),
        ("unmute", A::Mute(None)),
        ("unread", A::MarkUnread),
        ("favourite", A::Favourite(!chat.favourite)),
        ("lock", A::Lock(!chat.locked)),
        ("block", A::Block(true)),
        ("unblock", A::Block(false)),
    ];
    chat_actions.extend(util::mute_choices(now).map(|(name, _, until)| (name, A::Mute(Some(until)))));
    for (name, action) in chat_actions {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = jid)] chat.jid,
            move |_, _| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] jid,
                    #[strong] action,
                    async move { backend.chat_action(&jid, action).await }
                ), glib::clone!(
                    #[strong] jid,
                    #[strong] action,
                    move |ui, _| {
                        if let A::Block(on) = action {
                            ui.chat.set_blocked(ui, &jid, on);
                        }
                        ui.toast(fl!("done"));
                    }
                ));
            }
        ));
        group.add_action(&a);
    }
    for secs in ui.backend.timers().iter().copied() {
        let a = gio::SimpleAction::new(&format!("timer-{secs}"), None);
        a.connect_activate(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = jid)] chat.jid,
            move |_, _| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] jid,
                    async move { backend.set_disappearing(&jid, secs).await }
                ), |_, _| {});
            }
        ));
        group.add_action(&a);
    }
    let extra: [(&str, ChatHandler); 3] = [
        ("info", dialogs::chat_info),
        ("delete", dialogs::confirm_delete_chat),
        ("leave", dialogs::confirm_leave_group),
    ];
    for (name, f) in extra {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = jid)] chat.jid,
            move |_, _| f(&ui, &jid)
        ));
        group.add_action(&a);
    }
    group
}
