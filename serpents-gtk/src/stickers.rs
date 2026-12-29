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

/// Decodes a sticker file (animated or still WebP, or any image) scaled to fit `size`.
fn decode_blocking(path: &std::path::Path, size: u32) -> Option<Vec<RawFrame>> {
    use image::AnimationDecoder;
    let data = std::fs::read(path).ok()?;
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
    if let Ok(dec) = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&data))
        && dec.has_animation()
    {
        let frames: Vec<RawFrame> = dec
            .into_frames()
            .take(300)
            .filter_map(|f| f.ok())
            .map(|f| {
                let (num, den) = f.delay().numer_denom_ms();
                let ms = num.checked_div(den).map_or(100, |ms| ms.max(20));
                fit(f.into_buffer(), ms)
            })
            .collect();
        return (!frames.is_empty()).then_some(frames);
    }
    let img = image::load_from_memory(&data).ok()?.to_rgba8();
    Some(vec![fit(img, 0)])
}

/// The frames of `path` at `size`, decoded on a worker thread (cached).
async fn frames(path: PathBuf, size: i32) -> Option<Frames> {
    let key = (path.to_string_lossy().into_owned(), size);
    if let Some(f) = DECODED.with_borrow_mut(|c| c.get(&key).cloned()) {
        return Some(f);
    }
    let raw = gio::spawn_blocking(move || decode_blocking(&path, size as u32)).await.ok()??;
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
    let started = std::cell::Cell::new(false);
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

/// Menu entries for a sticker message (favourite), added to `menu`; their
/// actions go into `group`.
pub fn message_menu(ui: &Rc<Ui>, m: &ChatMessage, menu: &gio::Menu, group: &gio::SimpleActionGroup) {
    let Some(sticker) = ui.backend.stickers().and_then(|s| s.sticker_of_message(&m.key)) else { return };
    let label = if sticker.favourite { fl!("remove-from-favourites") } else { fl!("add-to-favourites") };
    // After "Reply" and "React", as WhatsApp puts it near the top.
    menu.insert(2, Some(&label), Some("msg.sticker-favourite"));
    let action = gio::SimpleAction::new("sticker-favourite", None);
    let fav = sticker.favourite;
    action.connect_activate(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = hash)] sticker.hash,
        move |_, _| set_favourite(&ui, &hash, !fav)
    ));
    group.add_action(&action);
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
                if let (Ok(bytes), Some(icon)) = (async { backend.stickers().supported()?.sticker_image(&tray).await }.await, icon.upgrade()) {
                    icon.set_paintable(util::texture_from_bytes(&bytes).as_ref());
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
    row
}
