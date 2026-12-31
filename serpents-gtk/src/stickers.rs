//! Stickers, after WhatsApp Web: drawn without a bubble (animated WebP
//! animates), a sticker panel in the composer (recents, favourites, the packs
//! our stickers come from, the service's sticker store, creating one from an image), and the
//! menu entries to favourite a sticker or remove it from the recents.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serpents_core::backend::Supported;
use serpents_core::{ChatMessage, Content, Sticker, StickerPackInfo};

use crate::{Ui, util};
use crate::i18n::fl;
use crate::icon_menu::Entry;

/// The sticker menu's icon: a note whose corner peels off.
pub fn icon() -> String {
    crate::icon("sticker")
}

/// Side of a sticker in the chat, and in the panel.
pub const CHAT_SIZE: i32 = 160;
const PANEL_SIZE: i32 = 72;

/// Decoded frames of one sticker at one size, with their durations.
type Frames = Rc<Vec<(gdk::Texture, Duration)>>;

thread_local! {
    /// Recently drawn stickers, so recycled rows and the panel do not decode again.
    static DECODED: RefCell<lru::LruCache<(String, i32), Frames>> =
        RefCell::new(lru::LruCache::new(std::num::NonZeroUsize::new(96).unwrap()));
}

/// One frame as raw RGBA (sendable from the decoding thread).
struct RawFrame {
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    delay_ms: u32,
}

/// Decodes a sticker (WebP or PNG, animated or still, or any image) scaled to fit `size`.
fn decode_blocking(data: &[u8], size: u32) -> Option<Vec<RawFrame>> {
    use image::AnimationDecoder;
    let fit = |img: image::RgbaImage, delay_ms: u32| {
        let (w, h) = img.dimensions();
        let scale = (size as f32 / w.max(h) as f32).min(1.0);
        let img = if scale < 1.0 {
            image::imageops::resize(&img, ((w as f32 * scale) as u32).max(1), ((h as f32 * scale) as u32).max(1), image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let (width, height) = img.dimensions();
        RawFrame { rgba: img.into_raw(), width, height, delay_ms }
    };
    let webp = || image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(data)).ok().filter(|d| d.has_animation()).map(|d| d.into_frames());
    let png = || {
        let decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(data)).ok()?;
        decoder.is_apng().ok()?.then(|| decoder.apng().ok())?.map(|d| d.into_frames())
    };
    if let Some(moving) = webp().or_else(png) {
        let frames: Vec<RawFrame> = moving
            .take(300)
            .filter_map(|f| f.ok())
            .map(|f| {
                let (num, den) = f.delay().numer_denom_ms();
                let ms = num.checked_div(den).map_or(100, |ms| ms.max(20));
                fit(f.into_buffer(), ms)
            })
            .collect();
        if !frames.is_empty() {
            return Some(frames);
        }
    }
    let img = image::load_from_memory(data).ok()?.to_rgba8();
    Some(vec![fit(img, 0)])
}

/// The frames of `path` at `size`, decoded on a worker thread (cached).
async fn frames(path: PathBuf, size: i32) -> Option<Frames> {
    let name = path.to_string_lossy().into_owned();
    frames_of(name, move || std::fs::read(path).ok(), size).await
}

/// The same of a picture that `read` gets, on the worker thread; `name`: what it is
/// remembered by.
async fn frames_of(name: String, read: impl FnOnce() -> Option<Vec<u8>> + Send + 'static, size: i32) -> Option<Frames> {
    let key = (name, size);
    if let Some(f) = DECODED.with_borrow_mut(|c| c.get(&key).cloned()) {
        return Some(f);
    }
    let raw = gio::spawn_blocking(move || decode_blocking(&read()?, size as u32)).await.ok()??;
    let frames: Frames = Rc::new(
        raw.into_iter()
            .map(|f| {
                let tex = gdk::MemoryTexture::new(
                    f.width as i32,
                    f.height as i32,
                    gdk::MemoryFormat::R8g8b8a8,
                    &glib::Bytes::from_owned(f.rgba),
                    f.width as usize * 4,
                );
                (tex.upcast::<gdk::Texture>(), Duration::from_millis(f.delay_ms.into()))
            })
            .collect(),
    );
    DECODED.with_borrow_mut(|c| c.put(key, frames.clone()));
    Some(frames)
}

/// Shows `frames` in `pic`; more than one frame play in a loop while it is on screen.
fn play(pic: &gtk::Picture, frames: Frames) {
    pic.set_paintable(frames.first().map(|(t, _)| t));
    hide_placeholder(pic);
    set_loading(pic, false);
    if frames.len() < 2 {
        return;
    }
    fn next(pic: glib::WeakRef<gtk::Picture>, frames: Frames, i: usize) {
        let Some(p) = pic.upgrade() else { return };
        // Off screen (scrolled away, panel closed): check again later.
        let (delay, i) = if p.is_mapped() {
            let (tex, delay) = &frames[i];
            p.set_paintable(Some(tex));
            (*delay, (i + 1) % frames.len())
        } else {
            (Duration::from_millis(400), i)
        };
        glib::timeout_add_local_once(delay, move || next(pic, frames, i));
    }
    next(pic.downgrade(), frames, 0);
}

/// A sticker-sized picture inside an overlay that shows a faint placeholder
/// until the sticker is there (not downloaded yet, or offline), and a spinner
/// while it is being fetched.
fn sticker_slot(size: i32) -> (gtk::Overlay, gtk::Picture) {
    let pic = gtk::Picture::new();
    pic.set_content_fit(gtk::ContentFit::Contain);
    pic.set_can_shrink(true);
    pic.set_size_request(size, size);
    let placeholder = gtk::Image::from_icon_name("image-x-generic-symbolic");
    placeholder.set_pixel_size(size / 3);
    placeholder.add_css_class("dim-label");
    placeholder.set_widget_name("sticker-placeholder");
    placeholder.set_can_target(false);
    let spinner = adw::Spinner::new();
    let side = (size / 4).clamp(16, 40);
    spinner.set_size_request(side, side);
    spinner.set_halign(gtk::Align::Center);
    spinner.set_valign(gtk::Align::Center);
    spinner.set_widget_name("sticker-spinner");
    spinner.set_can_target(false);
    spinner.set_visible(false);
    let slot = gtk::Overlay::new();
    slot.set_child(Some(&pic));
    slot.add_overlay(&placeholder);
    slot.add_overlay(&spinner);
    (slot, pic)
}

/// How long a sticker may take before the spinner shows (stickers already on
/// disk are there sooner, and a flash of spinner would only flicker).
const SPINNER_DELAY: Duration = Duration::from_millis(250);

/// Marks the sticker in `pic`'s slot as loading (spinner after a moment, in
/// place of the placeholder) or done.
fn set_loading(pic: &gtk::Picture, loading: bool) {
    let Some(slot) = pic.parent() else { return };
    if loading {
        slot.add_css_class("loading");
        let slot = slot.downgrade();
        glib::timeout_add_local_once(SPINNER_DELAY, move || {
            let Some(slot) = slot.upgrade().filter(|s| s.has_css_class("loading")) else { return };
            show_named(&slot, "sticker-spinner", true);
            show_named(&slot, "sticker-placeholder", false);
        });
    } else {
        slot.remove_css_class("loading");
        show_named(&slot, "sticker-spinner", false);
    }
}

fn show_named(slot: &gtk::Widget, name: &str, visible: bool) {
    let mut child = slot.first_child();
    while let Some(c) = child {
        if c.widget_name() == name {
            c.set_visible(visible);
        }
        child = c.next_sibling();
    }
}

fn hide_placeholder(pic: &gtk::Picture) {
    if let Some(slot) = pic.parent() {
        show_named(&slot, "sticker-placeholder", false);
    }
}

/// After a failed load: the spinner goes, the placeholder returns (unless a
/// picture, such as the thumbnail, is shown).
fn loading_failed(pic: &gtk::Picture) {
    set_loading(pic, false);
    if pic.paintable().is_none()
        && let Some(slot) = pic.parent()
    {
        show_named(&slot, "sticker-placeholder", true);
    }
}

/// Fills `pic` with the sticker `hash` (downloaded once, then kept).
fn load_sticker(ui: &Rc<Ui>, hash: &str, pic: &gtk::Picture, size: i32) {
    set_loading(pic, true);
    let pic = pic.downgrade();
    glib::spawn_future_local(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned] hash,
        async move {
            let f = match async { backend.stickers().supported()?.sticker_file(&hash).await }.await {
                Ok(path) => frames(path, size).await,
                Err(_) => None,
            };
            let Some(pic) = pic.upgrade() else { return };
            match f {
                Some(f) => play(&pic, f),
                // In the panel: not to be had, so not shown.
                None => match pic.ancestor(gtk::FlowBoxChild::static_type()) {
                    Some(item) => item.set_visible(false),
                    None => loading_failed(&pic),
                },
            }
        }
    ));
}

// ------------------------------------------------------------- in a chat

/// A sticker message: its own picture, no bubble. Fetched from the CDN when
/// shown; one the CDN no longer has offers to ask the phone, as photos do.
pub fn message_sticker(ui: &Rc<Ui>, m: &ChatMessage) -> gtk::Widget {
    use crate::image_view::{phone_badge, show_expired, show_loading};
    let Content::Sticker { thumbnail, .. } = &m.content else { unreachable!() };
    let (overlay, pic) = sticker_slot(CHAT_SIZE);
    overlay.add_css_class("sticker-message");
    overlay.set_halign(gtk::Align::Start);
    if let Some(t) = util::texture_from_bytes(thumbnail) {
        pic.set_paintable(Some(&t));
        hide_placeholder(&pic);
    }
    let badge = phone_badge(ui.backend.stickers().map_or(0, |s| s.sticker_size(&m.key)));
    overlay.add_overlay(&badge);

    let load = {
        let (ui, pic, badge) = (Rc::downgrade(ui), pic.downgrade(), badge.downgrade());
        glib::clone!(
            #[strong(rename_to = key)] m.key,
            move |ask_phone: bool| {
                let (Some(ui), key, weak_pic, weak_badge) = (ui.upgrade(), key.clone(), pic.clone(), badge.clone()) else { return };
                if let (Some(p), Some(b)) = (pic.upgrade(), badge.upgrade()) {
                    if ask_phone { show_loading(b.upcast_ref()) } else { set_loading(&p, true) }
                }
                glib::spawn_future_local(async move {
                    let result = if ask_phone { ui.backend.download_media(&key).await } else { ui.backend.download_media_from_cdn(&key).await };
                    let frames = match &result {
                        Ok(path) => frames(path.clone(), CHAT_SIZE).await,
                        Err(_) => None,
                    };
                    let (Some(pic), Some(badge)) = (weak_pic.upgrade(), weak_badge.upgrade()) else { return };
                    if let Some(f) = frames {
                        badge.set_visible(false);
                        pic.remove_css_class("blurred");
                        pic.set_tooltip_text(None);
                        pic.set_cursor(None);
                        play(&pic, f);
                        return;
                    }
                    loading_failed(&pic);
                    // Only the phone has it, or it did not answer: the button (again).
                    if ask_phone || matches!(&result, Err(e) if e.fault == serpents_core::Fault::MediaExpired) {
                        hide_placeholder(&pic);
                        pic.add_css_class("blurred");
                        pic.set_cursor_from_name(Some("pointer"));
                        show_expired(&pic, badge.upcast_ref());
                    }
                    match result {
                        Err(e) if ask_phone => ui.error(&e),
                        Err(e) => log::debug!("sticker {}: {}", key.id, e.detail()),
                        Ok(_) => {}
                    }
                });
            }
        )
    };
    let started = std::cell::Cell::new(!crate::image_view::comes_by_itself(m));
    if started.get() {
        hide_placeholder(&pic);
        pic.add_css_class("blurred");
        pic.set_cursor_from_name(Some("pointer"));
        show_expired(&pic, badge.upcast_ref());
    }
    pic.connect_map(glib::clone!(
        #[strong] load,
        move |_| {
            if !started.replace(true) {
                load(false);
            }
        }
    ));
    let click = gtk::GestureClick::new();
    let badge = badge.downgrade();
    click.connect_released(move |g, _, _, _| {
        let waiting = badge.upgrade().is_some_and(|b| b.is_visible() && b.visible_child_name().as_deref() == Some("button"));
        if waiting {
            g.set_state(gtk::EventSequenceState::Claimed);
            load(true);
        }
    });
    pic.add_controller(click);
    overlay.upcast()
}

/// Menu entries for a sticker message (its pack, favourite); their actions go into `group`.
pub fn message_menu(ui: &Rc<Ui>, m: &ChatMessage, group: &gio::SimpleActionGroup) -> Vec<Entry> {
    let mut menu = Vec::new();
    let Some(stickers) = ui.backend.stickers() else { return menu };
    if let Some(sticker) = stickers.sticker_of_message(&m.key) {
        let (label, icon) =
            if sticker.favourite { (fl!("remove-from-favourites"), "starred-symbolic") } else { (fl!("add-to-favourites"), "non-starred-symbolic") };
        menu.push(Entry::new(label, icon, "yellow", "msg.sticker-favourite"));
        let action = gio::SimpleAction::new("sticker-favourite", None);
        let fav = sticker.favourite;
        action.connect_activate(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = hash)] sticker.hash,
            move |_, _| set_favourite(&ui, &hash, !fav)
        ));
        group.add_action(&action);
    }
    if let Some(pack) = stickers.pack_of_message(&m.key) {
        menu.push(Entry::new(fl!("sticker-pack-view"), &icon(), "pink", "msg.sticker-pack"));
        let action = gio::SimpleAction::new("sticker-pack", None);
        action.connect_activate(glib::clone!(
            #[strong] ui,
            move |_, _| show_pack(&ui, &pack)
        ));
        group.add_action(&action);
    }
    menu
}

fn set_favourite(ui: &Rc<Ui>, hash: &str, favourite: bool) {
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned] hash,
        async move { backend.stickers().supported()?.set_sticker_favourite(&hash, favourite).await }
    ), move |ui, _| {
        ui.toast(if favourite { fl!("added-to-favourites") } else { fl!("removed-from-favourites") })
    });
}

// ------------------------------------------------------------ the panel

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Recent,
    Favourites,
    Store,
}

/// Sets up the composer's sticker button: a panel with tabs for the recents,
/// the favourites, every pack (installed here, or of our stickers) and the
/// sticker store.
pub fn attach_panel(ui: &Rc<Ui>, button: &gtk::MenuButton) {
    LINKS.set(Rc::downgrade(ui));
    let popover = gtk::Popover::new();
    popover.add_css_class("sticker-panel");
    button.set_popover(Some(&popover));
    // Built on opening, so it always shows the current recents, favourites and packs.
    popover.connect_show(glib::clone!(
        #[weak] ui,
        move |p| {
            p.set_child(Some(&panel(&ui, p)));
        }
    ));
}

fn panel(ui: &Rc<Ui>, popover: &gtk::Popover) -> gtk::Widget {
    // A fixed size: switching tabs must not resize the panel.
    let content = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).build();
    content.set_size_request(PANEL_SIZE * 5 + 60, PANEL_SIZE * 4 + 20);
    let tabs = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let tab_scroller = gtk::ScrolledWindow::builder()
        .vscrollbar_policy(gtk::PolicyType::Never)
        .child(&tabs)
        .build();

    let mut first: Option<gtk::ToggleButton> = None;
    let mut add_tab = |icon: gtk::Widget, tooltip: &str, show: Rc<dyn Fn()>| {
        let b = gtk::ToggleButton::builder().child(&icon).tooltip_text(tooltip).build();
        b.add_css_class("flat");
        match &first {
            Some(f) => b.set_group(Some(f)),
            None => first = Some(b.clone()),
        }
        b.connect_toggled(move |b| {
            if b.is_active() {
                show();
            }
        });
        tabs.append(&b);
        b
    };
    let view = glib::clone!(
        #[strong] ui,
        #[strong] content,
        #[weak] popover,
        move |tab: Tab, pack: Option<String>| {
            let child = match (tab, pack) {
                (_, Some(pack)) => sticker_grid(&ui, &popover, ui.backend.store().pack_stickers(&pack).unwrap_or_default(), &fl!("sticker-pack-empty"), false),
                (Tab::Recent, None) => sticker_grid(&ui, &popover, ui.backend.store().recent_stickers(32).unwrap_or_default(), &fl!("no-recent-stickers"), true),
                (Tab::Favourites, None) => sticker_grid(&ui, &popover, ui.backend.store().favourite_stickers().unwrap_or_default(), &fl!("no-favourite-stickers"), false),
                (Tab::Store, None) => store_view(&ui, &popover),
            };
            content.set_child(Some(&child));
        }
    );
    let view = Rc::new(view);
    let recent = add_tab(tab_icon("document-open-recent-symbolic", "blue"), &fl!("stickers-recent"), Rc::new(glib::clone!(
        #[strong] view,
        move || view(Tab::Recent, None)
    )));
    add_tab(tab_icon("starred-symbolic", "yellow"), &fl!("favourites"), Rc::new(glib::clone!(
        #[strong] view,
        move || view(Tab::Favourites, None)
    )));
    for pack in ui.backend.store().sticker_groups().unwrap_or_default() {
        let icon = pack_icon(ui, &pack, 24);
        add_tab(icon, &pack.name, Rc::new(glib::clone!(
            #[strong] view,
            #[strong(rename_to = id)] pack.id,
            move || view(Tab::Recent, Some(id.clone()))
        )));
    }
    add_tab(tab_icon("list-add-symbolic", "green"), &fl!("get-stickers"), Rc::new(glib::clone!(
        #[strong] view,
        move || view(Tab::Store, None)
    )));

    let create = gtk::Button::from_icon_name("insert-image-symbolic");
    util::tint(&create, "pink");
    create.add_css_class("flat");
    create.set_tooltip_text(Some(&fl!("create-sticker")));
    let p = popover.downgrade();
    create.connect_clicked(move |b| {
        if let Some(p) = p.upgrade() {
            p.popdown();
        }
        let _ = b.activate_action("composer.sticker", None);
    });

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    tab_scroller.set_hexpand(true);
    header.append(&tab_scroller);
    header.append(&create);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 6);
    page.append(&header);
    page.append(&content);
    // Recents first, as WhatsApp opens it; favourites if there are no recents.
    if ui.backend.store().recent_stickers(1).unwrap_or_default().is_empty() && !ui.backend.store().favourite_stickers().unwrap_or_default().is_empty() {
        if let Some(fav) = recent.next_sibling().and_downcast::<gtk::ToggleButton>() {
            fav.set_active(true);
        }
    } else {
        recent.set_active(true);
    }
    page.upcast()
}

fn tab_icon(name: &str, color: &str) -> gtk::Widget {
    let icon = gtk::Image::from_icon_name(name);
    util::tint(&icon, color);
    icon.upcast()
}

/// A pack's own icon, or its first sticker.
fn pack_icon(ui: &Rc<Ui>, pack: &StickerPackInfo, size: i32) -> gtk::Widget {
    match util::texture_from_bytes(&pack.tray) {
        Some(t) => {
            let p = gtk::Picture::for_paintable(&t);
            p.set_size_request(size, size);
            p.set_can_shrink(true);
            p.set_content_fit(gtk::ContentFit::Contain);
            p.upcast()
        }
        None => {
            let (slot, pic) = sticker_slot(size);
            if let Some(first) = ui.backend.store().pack_stickers(&pack.id).unwrap_or_default().first() {
                load_sticker(ui, &first.hash, &pic, size);
            }
            slot.upcast()
        }
    }
}

/// A grid of stickers: a click sends one, a right click offers favouriting
/// (and, among the recents, removing it).
fn sticker_grid(ui: &Rc<Ui>, popover: &gtk::Popover, stickers: Vec<Sticker>, empty: &str, recents: bool) -> gtk::Widget {
    if stickers.is_empty() {
        let l = gtk::Label::new(Some(empty));
        l.add_css_class("dim-label");
        l.set_vexpand(true);
        return l.upcast();
    }
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(5)
        .max_children_per_line(5)
        .valign(gtk::Align::Start)
        .build();
    grid.set_margin_start(6);
    grid.set_margin_end(6);
    for s in stickers {
        let (slot, pic) = sticker_slot(PANEL_SIZE);
        load_sticker(ui, &s.hash, &pic, PANEL_SIZE);
        let b = gtk::Button::builder().child(&slot).tooltip_text(s.emojis.join(" ")).build();
        b.add_css_class("flat");
        b.add_css_class("sticker-item");
        let p = popover.downgrade();
        b.connect_clicked(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = hash)] s.hash,
            move |_| {
                if let Some(p) = p.upgrade() {
                    p.popdown();
                }
                ui.chat.send_sticker(&ui, &hash);
            }
        ));
        let menu = gio::Menu::new();
        menu.append(Some(&if s.favourite { fl!("remove-from-favourites") } else { fl!("add-to-favourites") }), Some("sticker.favourite"));
        if recents {
            menu.append(Some(&fl!("remove-from-recents")), Some("sticker.unrecent"));
        }
        let group = gio::SimpleActionGroup::new();
        let fav = gio::SimpleAction::new("favourite", None);
        let is_fav = s.favourite;
        fav.connect_activate(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = hash)] s.hash,
            move |_, _| set_favourite(&ui, &hash, !is_fav)
        ));
        group.add_action(&fav);
        let unrecent = gio::SimpleAction::new("unrecent", None);
        unrecent.connect_activate(glib::clone!(
            #[strong(rename_to = u)] ui,
            #[strong(rename_to = hash)] s.hash,
            move |_, _| {
                u.spawn(glib::clone!(
                    #[strong(rename_to = backend)] u.backend,
                    #[strong] hash,
                    async move { backend.stickers().supported()?.remove_recent_sticker(&hash).await }
                ), |ui, _| ui.toast(fl!("removed-from-recents")));
            }
        ));
        group.add_action(&unrecent);
        b.insert_action_group("sticker", Some(&group));
        util::context_menu(&b, menu.upcast_ref(), true);
        grid.append(&b);
    }
    grid.upcast()
}

/// The service's sticker store: every pack with Add / Remove.
fn store_view(ui: &Rc<Ui>, popover: &gtk::Popover) -> gtk::Widget {
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("boxed-list");
    list.set_margin_start(6);
    list.set_margin_end(6);
    list.set_margin_bottom(6);
    let spinner = adw::Spinner::new();
    spinner.set_size_request(32, 32);
    spinner.set_margin_top(24);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 6);
    if ui.backend.stickers().is_some_and(|s| s.shares_packs()) {
        page.append(&link_entry(ui, popover));
    }
    page.append(&spinner);
    page.append(&list);
    let (list, spinner, popover) = (list.downgrade(), spinner.downgrade(), popover.downgrade());
    glib::spawn_future_local(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[strong] ui,
        async move {
            let packs = async { backend.stickers().supported()?.sticker_store().await }.await;
            if let Some(s) = spinner.upgrade() {
                s.set_visible(false);
            }
            let Some(list) = list.upgrade() else { return };
            match packs {
                Ok(packs) => {
                    for pack in packs {
                        list.append(&store_row(&ui, &pack, &popover));
                    }
                }
                Err(e) => {
                    log::warn!("the sticker store: {}", e.detail());
                    let row = adw::ActionRow::builder().title(fl!("sticker-store-failed")).subtitle(e.message()).build();
                    list.append(&row);
                }
            }
        }
    ));
    page.upcast()
}

fn store_row(ui: &Rc<Ui>, pack: &StickerPackInfo, popover: &glib::WeakRef<gtk::Popover>) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(&pack.name).as_str())
        .subtitle(glib::markup_escape_text(&pack.publisher).as_str())
        .build();
    let icon = gtk::Picture::new();
    icon.set_size_request(40, 40);
    icon.set_can_shrink(true);
    icon.set_content_fit(gtk::ContentFit::Contain);
    row.add_prefix(&icon);
    if let Some(tray) = pack.tray_id.clone() {
        let icon = icon.downgrade();
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            async move {
                let Ok(bytes) = async { backend.stickers().supported()?.sticker_image(&tray).await }.await else { return };
                let picture = frames_of(tray, move || Some(bytes), 40).await;
                if let (Some(icon), Some(frames)) = (icon.upgrade(), picture) {
                    icon.set_paintable(frames.first().map(|(t, _)| t));
                }
            }
        ));
    }
    let button = gtk::Button::with_label(&if pack.installed { fl!("remove") } else { fl!("add") });
    button.set_valign(gtk::Align::Center);
    if !pack.installed {
        button.add_css_class("suggested-action");
    }
    let installed = pack.installed;
    button.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = id)] pack.id,
        #[strong] popover,
        move |b| {
            b.set_sensitive(false);
            if installed {
                match ui.backend.stickers().supported().and_then(|s| s.uninstall_sticker_pack(&id)) {
                    Ok(()) => b.set_label(&fl!("removed")),
                    Err(e) => ui.error(&e),
                }
                return;
            }
            let b = b.downgrade();
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong] id,
                async move { backend.stickers().supported()?.install_sticker_pack(&id).await }
            ), glib::clone!(
                #[strong] popover,
                move |ui, _| {
                    if let Some(b) = b.upgrade() {
                        b.set_label(&fl!("added"));
                        b.remove_css_class("suggested-action");
                    }
                    ui.toast(fl!("sticker-pack-added"));
                    // Reopen so the new pack has its tab.
                    if let Some(p) = popover.upgrade() {
                        p.popdown();
                        p.popup();
                    }
                }
            ));
        }
    ));
    row.add_suffix(&button);
    // What is in it, before it is added.
    if ui.backend.stickers().is_some_and(|s| s.shares_packs()) {
        row.set_activatable(true);
        row.connect_activated(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = id)] pack.id,
            #[strong] popover,
            move |_| {
                if let Some(p) = popover.upgrade() {
                    p.popdown();
                }
                show_pack(&ui, &id);
            }
        ));
    }
    row
}

// --------------------------------------------------------- a pack to look at

thread_local! {
    /// For links in messages, which know nothing of the UI.
    static LINKS: RefCell<std::rc::Weak<Ui>> = const { RefCell::new(std::rc::Weak::new()) };
}

/// Shows the pack that a link is about; `false`: it is about something else.
pub fn open_link(link: &str) -> bool {
    let Some(ui) = LINKS.with_borrow(|ui| ui.upgrade()) else { return false };
    let Some(pack) = ui.backend.stickers().and_then(|s| s.pack_in_link(link)) else { return false };
    show_pack(&ui, &pack);
    true
}

/// Where the link of a pack is put in.
fn link_entry(ui: &Rc<Ui>, popover: &gtk::Popover) -> gtk::Widget {
    let entry = gtk::Entry::builder().placeholder_text(fl!("sticker-pack-link")).margin_start(6).margin_end(6).build();
    entry.set_icon_from_icon_name(gtk::EntryIconPosition::Primary, Some("insert-link-symbolic"));
    entry.update_property(&[gtk::accessible::Property::Label(&fl!("sticker-pack-link"))]);
    entry.connect_activate(glib::clone!(
        #[strong] ui,
        #[weak] popover,
        move |e| {
            let link = e.text();
            if link.trim().is_empty() {
                return;
            }
            match ui.backend.stickers().and_then(|s| s.pack_in_link(&link)) {
                Some(pack) => {
                    popover.popdown();
                    show_pack(&ui, &pack);
                }
                None => ui.toast(fl!("sticker-pack-link-wrong")),
            }
        }
    ));
    entry.upcast()
}

/// A pack in a dialog, with a button to add or remove it.
pub fn show_pack(ui: &Rc<Ui>, id: &str) {
    let spinner = adw::Spinner::builder().width_request(48).height_request(48).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    let view = adw::ToolbarView::new();
    let title = adw::WindowTitle::new(&fl!("sticker-pack"), "");
    view.add_top_bar(&adw::HeaderBar::builder().title_widget(&title).build());
    view.set_content(Some(&spinner));
    let dialog = adw::Dialog::builder().title(fl!("sticker-pack")).content_width(480).content_height(560).child(&view).build();
    dialog.present(Some(&ui.window));
    let (weak, view, title) = (dialog.downgrade(), view.downgrade(), title.downgrade());
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] id,
        async move {
            let pack = async { ui.backend.stickers().supported()?.look_at_pack(&id).await }.await;
            let (Some(dialog), Some(view), Some(title)) = (weak.upgrade(), view.upgrade(), title.upgrade()) else { return };
            let pack = match pack {
                Ok(pack) => pack,
                Err(e) => {
                    log::warn!("a sticker pack: {}", e.detail());
                    let page = adw::StatusPage::builder().icon_name("image-missing-symbolic").title(fl!("sticker-pack-gone")).description(e.message()).build();
                    return view.set_content(Some(&page));
                }
            };
            title.set_title(&pack.info.name);
            title.set_subtitle(&pack.info.publisher);
            view.set_content(Some(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&pack_grid(&ui, &pack.stickers)).build()));
            let button = gtk::Button::builder().halign(gtk::Align::Center).margin_top(12).margin_bottom(12).build();
            button.add_css_class("pill");
            let installed = pack.info.installed;
            button.set_label(&if installed { fl!("sticker-pack-remove") } else { fl!("sticker-pack-add") });
            button.add_css_class(if installed { "destructive-action" } else { "suggested-action" });
            button.connect_clicked(glib::clone!(
                #[strong] ui,
                #[weak] dialog,
                move |b| {
                    if installed {
                        match ui.backend.stickers().supported().and_then(|s| s.uninstall_sticker_pack(&id)) {
                            Ok(()) => ui.toast(fl!("sticker-pack-removed")),
                            Err(e) => ui.error(&e),
                        }
                        dialog.close();
                        return;
                    }
                    b.set_sensitive(false);
                    b.set_child(Some(&adw::Spinner::new()));
                    glib::spawn_future_local(glib::clone!(
                        #[strong] ui,
                        #[strong] id,
                        #[weak] dialog,
                        #[weak] b,
                        async move {
                            match async { ui.backend.stickers().supported()?.install_sticker_pack(&id).await }.await {
                                Ok(()) => {
                                    ui.toast(fl!("sticker-pack-added"));
                                    dialog.close();
                                }
                                Err(e) => {
                                    ui.error(&e);
                                    b.set_label(&fl!("sticker-pack-add"));
                                    b.set_sensitive(true);
                                }
                            }
                        }
                    ));
                }
            ));
            view.add_bottom_bar(&button);
        }
    ));
}

/// The pictures of a pack that need not be installed. Each is fetched when it comes into
/// view.
fn pack_grid(ui: &Rc<Ui>, stickers: &[String]) -> gtk::FlowBox {
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(3)
        .max_children_per_line(5)
        .valign(gtk::Align::Start)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(12)
        .build();
    for id in stickers {
        let (slot, pic) = sticker_slot(PANEL_SIZE);
        set_loading(&pic, true);
        let weak = pic.downgrade();
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[strong] id,
            async move {
                let picture = match async { backend.stickers().supported()?.sticker_image(&id).await }.await {
                    Ok(bytes) => frames_of(id, move || Some(bytes), PANEL_SIZE).await,
                    Err(e) => {
                        log::debug!("a sticker of a pack: {}", e.detail());
                        None
                    }
                };
                match (weak.upgrade(), picture) {
                    (Some(pic), Some(frames)) => play(&pic, frames),
                    (Some(pic), None) => loading_failed(&pic),
                    _ => {}
                }
            }
        ));
        grid.append(&slot);
    }
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two frames, red and blue, as animated PNG.
    fn apng() -> Vec<u8> {
        let chunk = |kind: &[u8; 4], data: &[u8]| {
            let mut crc = !0u32;
            for b in kind.iter().chain(data) {
                crc ^= u32::from(*b);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 };
                }
            }
            [&(data.len() as u32).to_be_bytes()[..], kind, data, &(!crc).to_be_bytes()].concat()
        };
        // One pixel, RGBA, stored without compression.
        let pixel = |rgba: [u8; 4]| {
            let raw = [&[0u8][..], &rgba].concat();
            let (mut a, mut b) = (1u32, 0u32);
            for v in &raw {
                a = (a + u32::from(*v)) % 65521;
                b = (b + a) % 65521;
            }
            [&[0x78, 0x01, 0x01, 5, 0, 0xFA, 0xFF][..], &raw, &(b << 16 | a).to_be_bytes()].concat()
        };
        let control = |n: u32| [&n.to_be_bytes()[..], &[0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 50, 0, 100, 0, 0]].concat();
        [
            b"\x89PNG\r\n\x1a\n".to_vec(),
            chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]),
            chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]),
            chunk(b"fcTL", &control(0)),
            chunk(b"IDAT", &pixel([255, 0, 0, 255])),
            chunk(b"fcTL", &control(1)),
            chunk(b"fdAT", &[&2u32.to_be_bytes()[..], &pixel([0, 0, 255, 255])].concat()),
            chunk(b"IEND", &[]),
        ]
        .concat()
    }

    #[test]
    fn animated_pngs_have_all_their_frames() {
        let frames = decode_blocking(&apng(), 72).unwrap();
        let seen: Vec<(Vec<u8>, u32)> = frames.into_iter().map(|f| (f.rgba, f.delay_ms)).collect();
        assert_eq!(seen, [(vec![255, 0, 0, 255], 500), (vec![0, 0, 255, 255], 500)]);
        assert!(decode_blocking(b"nothing", 72).is_none());
    }
}
