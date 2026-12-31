//! The made-up people and what they wrote.

use serpents_core::info::{Info, InfoKind};
use serpents_core::store::{CUSTOM_LIST, ChatFlag, StickerRef, Store};
use serpents_core::*;

use crate::pictures;
use crate::service::{ME, STORIES};

pub const MINUTE: i64 = 60;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

/// (address, name, number); the numbers are made up.
pub const PEOPLE: [(&str, &str, &str); 8] = [
    ("person:anna", "Anna Berger", "4915550000001"),
    ("person:ben", "Ben Okafor", "4915550000002"),
    ("person:carla", "Carla Rossi", "4915550000003"),
    ("person:david", "David Lindqvist", "4915550000004"),
    ("person:emma", "Emma Novak", "4915550000005"),
    ("person:farid", "Farid Haddad", "4915550000006"),
    ("person:grace", "Grace Kim", "4915550000007"),
    ("person:hugo", "Hugo Martin", "4915550000008"),
];

/// Has just written for the first time.
pub const STRANGER: &str = "person:jo";
pub const HIKING: &str = "group:hiking";
pub const HIKERS: [&str; 5] = ["person:anna", "person:ben", "person:carla", "person:david", "person:emma"];
pub const GARDEN: &str = "community:garden";
pub const GARDEN_NEWS: &str = "group:garden-news";
pub const GARDEN_TOOLS: &str = "group:garden-tools";
/// In the community, but not joined.
pub const GARDEN_BEES: &str = "group:garden-bees";
pub const BIRDS: &str = "channel:birds";

/// What a message's file is, kept as its original (see [`Store::raw_message`]).
pub const EXPIRED: &str = "expired";
/// In front of a file that only the phone still has.
pub const ON_PHONE: &str = "phone:";

/// Fills the empty database; `now` is the present.
pub fn fill(store: &Store, now: i64, requests: bool) -> Result<()> {
    store.set_own(ME);
    store.set_alias(ME, "tel:4915550000000")?;
    store.set_contact_name(ME, None, Some("Robin"))?;
    for (who, name, number) in PEOPLE {
        store.set_alias(who, &format!("tel:{number}"))?;
        store.set_contact_name(who, Some(name), name.split(' ').next())?;
    }
    // Known by the name they chose only.
    store.set_alias("person:ivy", "tel:4915550000009")?;
    store.set_contact_name("person:ivy", None, Some("Ivy"))?;
    store.set_contact_name(STRANGER, None, Some("Jo"))?;
    // From a group, never written to.
    store.set_alias("person:kim", "tel:4915550000010")?;
    store.set_contact_name("person:kim", None, Some("Kim Sandoval"))?;

    let mut s = Seed { store, now, count: 0 };
    hiking(&mut s)?;
    anna(&mut s)?;
    others(&mut s)?;
    garden(&mut s)?;
    if requests {
        s.chat(STRANGER, None)?;
        s.say(STRANGER, STRANGER, 3 * HOUR, "Hi, is the bicycle still for sale?")?;
        store.set_chat_flag(STRANGER, ChatFlag::Request, 1)?;
    }
    stories(&mut s)?;
    calls(&s)?;
    stickers(&s)?;
    store.upsert_list("1", "Family", 0, 0, CUSTOM_LIST)?;
    store.upsert_list("2", "Outdoors", 1, 1, CUSTOM_LIST)?;
    store.set_list_member("2", HIKING, true)?;
    store.set_list_member("2", GARDEN_TOOLS, true)?;
    store.set_favourites(&["person:anna".into(), HIKING.into()])?;
    store.set_draft("person:david", "Shall I bring the ")?;
    Ok(())
}

struct Seed<'a> {
    store: &'a Store,
    now: i64,
    count: u32,
}

impl Seed<'_> {
    fn chat(&self, address: &str, name: Option<&str>) -> Result<()> {
        self.store.ensure_chat(address, name, serpents_core::service::get().kind(address))?;
        self.store.set_history_complete(address)
    }

    /// A message `ago` seconds old; `who` is [`ME`] or its sender. Its file is
    /// `file`, if it has one.
    fn add(&mut self, chat: &str, who: &str, ago: i64, content: Content, file: Option<&str>) -> Result<String> {
        self.count += 1;
        let id = format!("seed-{}", self.count);
        let m = message(self.store, chat, &id, who, self.now - ago, content);
        self.store.insert_message(&m, file.map(str::as_bytes))?;
        if chat != STORIES {
            self.store.bump_chat_with(&m, 0)?;
        }
        Ok(id)
    }

    fn say(&mut self, chat: &str, who: &str, ago: i64, words: &str) -> Result<String> {
        self.add(chat, who, ago, text(words), None)
    }

    fn info(&mut self, chat: &str, ago: i64, info: Info) -> Result<String> {
        self.add(chat, chat, ago, Content::Info(info), None)
    }
}

pub fn text(words: &str) -> Content {
    Content::Text { text: words.into() }
}

/// A new message, not stored yet.
pub fn message(store: &Store, chat: &str, id: &str, who: &str, timestamp: i64, content: Content) -> ChatMessage {
    let from_me = who == ME;
    let direct = serpents_core::service::get().kind(chat) == ChatKind::Direct;
    ChatMessage {
        key: MsgKey { chat: chat.into(), id: id.into(), from_me, sender: (!from_me && !direct && who != chat).then(|| who.into()) },
        sender_name: if from_me { "You".into() } else { store.sender_name_for_cache(who) },
        timestamp,
        content,
        styles: vec![],
        quoted: None,
        forwarded: false,
        status: if from_me { MessageStatus::Read } else { MessageStatus::Delivered },
        starred: false,
        edited: false,
        revoked: false,
        pinned: false,
        reactions: vec![],
        poll_tally: vec![],
        media_path: None,
    }
}

pub fn photo(width: u32, height: u32, seed: u32, caption: Option<&str>) -> Content {
    Content::Image {
        caption: caption.map(Into::into),
        mime: "image/jpeg".into(),
        width,
        height,
        thumbnail: pictures::thumbnail(width, height, seed),
        view_once: false,
        size: 240_000,
    }
}

fn hiking(s: &mut Seed) -> Result<()> {
    let g = HIKING;
    s.chat(g, Some("Hiking club"))?;
    let mut members: Vec<String> = HIKERS.iter().map(|p| p.to_string()).collect();
    members.push(ME.into());
    s.store.set_group_members(g, &members)?;
    s.info(g, 9 * DAY, Info::new(InfoKind::Created).actor(Some("person:anna".into())).value("Hiking club"))?;
    s.info(g, 9 * DAY - 60, Info::new(InfoKind::Added).actor(Some("person:anna".into())).targets(vec![ME.into(), "person:ben".into(), "person:carla".into()]))?;
    s.say(g, "person:anna", 8 * DAY, "Welcome, everyone! First tour next weekend?")?;
    s.say(g, "person:ben", 8 * DAY - 5 * MINUTE, "Count me in 🥾")?;
    s.say(g, ME, 8 * DAY - 9 * MINUTE, "Me too. I know a nice route along the river, about 14 km with a hut halfway.")?;
    s.info(g, 7 * DAY, Info::new(InfoKind::JoinedByLink).actor(Some("person:david".into())).targets(vec!["person:david".into()]))?;
    let photo_id = s.add(g, "person:carla", 2 * DAY, photo(1200, 800, 1, Some("The view from last time")), Some("photo:1200x800:1"))?;
    s.add(g, "person:carla", 2 * DAY - 20, photo(800, 1100, 2, None), Some("photo:800x1100:2"))?;
    s.store.set_reaction(g, &photo_id, "person:anna", "❤️")?;
    s.store.set_reaction(g, &photo_id, "person:ben", "❤️")?;
    s.store.set_reaction(g, &photo_id, info::ME, "😮")?;
    let poll = s.add(
        g,
        "person:anna",
        26 * HOUR,
        Content::Poll { question: "Which day suits you?".into(), options: vec!["Saturday".into(), "Sunday".into(), "Either".into()], selectable: 1 },
        None,
    )?;
    s.store.set_poll_vote(g, &poll, "person:ben", &["Saturday".into()])?;
    s.store.set_poll_vote(g, &poll, "person:carla", &["Saturday".into()])?;
    s.store.set_poll_vote(g, &poll, "person:david", &["Either".into()])?;
    let event = s.add(
        g,
        "person:anna",
        20 * HOUR,
        Content::Event {
            name: "River tour".into(),
            description: Some("Bring water, and something for the picnic.".into()),
            start_ts: s.now + 3 * DAY,
            end_ts: Some(s.now + 3 * DAY + 5 * HOUR),
            location: Some("Old mill car park".into()),
            call_link: None,
            cancelled: false,
        },
        None,
    )?;
    s.store.pin_message(g, &event, s.now, 0)?;
    s.add(
        g,
        "person:david",
        3 * HOUR,
        Content::Location { latitude: 50.7753, longitude: 6.0839, name: Some("Old mill car park".into()), address: Some("Mill Lane 1".into()), live: false },
        None,
    )?;
    s.say(g, "person:emma", 40 * MINUTE, "Could someone pick me up at the station? 🙂")?;
    s.say(g, "person:ben", 35 * MINUTE, "Sure, at nine. See https://example.org/timetable for the trains.")?;
    s.store.set_chat_flag(g, ChatFlag::Unread, 2)?;
    s.store.set_chat_flag(g, ChatFlag::Pinned, s.now * 1000)
}

/// Messages with words that do not fit on a line: each has to be broken.
fn wide(s: &mut Seed, chat: &str) -> Result<()> {
    let long = "Donaudampfschifffahrtsgesellschaftskapitänsmützenabzeichenverordnungsentwurfsfassung".repeat(2);
    let file = format!("{}.pdf", "2026-12-24_scan_of_the_contract_with_all_pages_and_signatures_".repeat(3));
    let poll = Content::Poll { question: long.clone(), options: vec![long.clone(), "Short".into()], selectable: 1 };
    let event = Content::Event { name: long.clone(), description: Some(long.clone()), start_ts: s.now, end_ts: Some(s.now + 3_600), location: Some(long.clone()), call_link: None, cancelled: false };
    let contents = [
        text(&long),
        Content::Text { text: format!("https://example.org/{long}") },
        Content::Document { file_name: file, mime: "application/pdf".into(), size: 1_234_567, caption: Some(long.clone()), pages: 12 },
        photo(1200, 800, 6, Some(&long)),
        Content::Contact { display_name: long.clone(), vcard: "TEL:4915550000008".into() },
        Content::Location { latitude: 51.0, longitude: 7.0, name: Some(long.clone()), address: Some(long.clone()), live: false },
        poll,
        event,
        Content::GroupInvite { name: long.clone(), caption: None },
        Content::System { text: long },
    ];
    for (n, content) in contents.into_iter().enumerate() {
        s.add(chat, chat, 70 * DAY - n as i64 * HOUR, content, Some("list"))?;
    }
    Ok(())
}

fn anna(s: &mut Seed) -> Result<()> {
    let a = "person:anna";
    s.chat(a, None)?;
    s.info(a, 30 * DAY, Info::new(InfoKind::Encrypted))?;
    s.say(a, a, 5 * DAY, "Did you see the photos from the lake?")?;
    s.say(a, ME, 5 * DAY - 3 * MINUTE, "Not yet, show me!")?;
    s.add(a, a, 5 * DAY - 6 * MINUTE, photo(1600, 900, 3, None), Some("photo:1600x900:3"))?;
    s.add(a, a, 90 * DAY, photo(900, 900, 4, Some("An old one")), Some(EXPIRED))?;
    s.add(a, a, 89 * DAY, photo(1000, 700, 5, Some("One the phone has")), Some(&format!("{ON_PHONE}photo:1000x700:5")))?;
    let question = s.say(a, a, DAY + 4 * HOUR, "Do you still have my *big* rucksack? I can _pick it up_ on the way.")?;
    let mut answer = message(s.store, a, "seed-answer", ME, s.now - DAY - 3 * HOUR, text("Yes, it is by the door."));
    answer.quoted = Some(Quoted { id: question, sender: Some(a.into()), preview: text("Do you still have my *big* rucksack? I can _pick it up_ on the way.").summary().to_stored() });
    answer.edited = true;
    s.store.insert_message(&answer, None)?;
    s.store.set_reaction(a, "seed-answer", a, "👍")?;
    s.add(a, a, 5 * HOUR, Content::Audio { seconds: 6, voice_note: true, mime: "audio/wav".into(), waveform: (0..60).map(|i| 25 + (i * 37 % 70) as u8).collect(), view_once: false }, Some("melody:6"))?;
    s.add(a, ME, 4 * HOUR, Content::Document { file_name: "Packing list.txt".into(), mime: "text/plain".into(), size: 214, caption: None, pages: 0 }, Some("list"))?;
    let star = s.say(a, a, 2 * HOUR, "Perfect, thank you! See you on Saturday 🎒")?;
    s.store.set_message_flag(a, &star, serpents_core::store::MessageFlag::Starred, 1)?;
    s.add(a, a, 2 * HOUR - 20, Content::Sticker { animated: false, thumbnail: vec![] }, Some("sticker:0"))?;
    Ok(())
}

fn others(s: &mut Seed) -> Result<()> {
    let b = "person:ben";
    s.chat(b, None)?;
    s.say(b, ME, 3 * DAY, "Lunch tomorrow?")?;
    s.say(b, b, 3 * DAY - 10 * MINUTE, "Tomorrow is difficult, Thursday?")?;
    s.say(b, ME, 3 * DAY - 12 * MINUTE, "Thursday it is.")?;
    s.add(b, b, DAY, Content::Contact { display_name: "Hugo Martin".into(), vcard: "BEGIN:VCARD\nVERSION:3.0\nFN:Hugo Martin\nTEL:+49 1555 0000008\nEND:VCARD".into() }, None)?;

    let c = "person:carla";
    s.chat(c, None)?;
    s.info(c, 12 * DAY, Info::new(InfoKind::Disappearing).actor(Some(c.into())).value("604800"))?;
    s.store.set_chat_flag(c, ChatFlag::Ephemeral, 604_800)?;
    let gone = s.say(c, c, 6 * HOUR, "")?;
    s.store.replace_content(c, &gone, &Content::Notice { notice: Notice::Deleted }, None)?;
    s.store.set_message_flag(c, &gone, serpents_core::store::MessageFlag::Revoked, 1)?;
    s.say(c, c, 6 * HOUR - MINUTE, "Wrong chat, sorry! 🙈")?;
    s.add(c, c, 6 * HOUR - 2 * MINUTE, Content::ViewOnce, None)?;
    s.store.set_chat_flag(c, ChatFlag::Unread, 1)?;

    let d = "person:david";
    s.chat(d, None)?;
    let words = "For Ben’s party, not a word: he gets a kayak. Look at `boats.example.org`, really cheap";
    let mut secret = message(s.store, d, "seed-secret", d, s.now - 4 * DAY - HOUR, text(words));
    let range = |part: &str, style| {
        let start = words.find(part).unwrap_or_default();
        StyledRange { start, end: start + part.len(), style }
    };
    secret.styles = vec![
        range("not a word", TextStyle::Bold),
        range("he gets a kayak", TextStyle::Spoiler),
        range("kayak", TextStyle::Italic),
        range("`boats.example.org`", TextStyle::Monospace),
        range("really", TextStyle::Strikethrough),
    ];
    s.store.insert_message(&secret, None)?;
    s.say(d, d, 4 * DAY, "The tent is dry again.  \n\n")?;
    s.store.set_chat_flag(d, ChatFlag::MutedUntil, -1)?;

    // From someone who is not in the contacts.
    let i = "person:ivy";
    s.chat(i, None)?;
    s.say(i, i, 10 * DAY, "Hello, is the bicycle still for sale?")?;
    s.say(i, ME, 10 * DAY - HOUR, "Sorry, it is sold.")?;

    let h = "person:hugo";
    s.chat(h, None)?;
    s.say(h, h, 60 * DAY, "Happy birthday! 🎂")?;
    s.store.set_chat_flag(h, ChatFlag::Archived, 1)?;
    wide(s, h)?;

    // Far up in it, two lines of thousands of signs that the font joins.
    for (n, signs) in [(120, 20_000), (121, 45_000)] {
        s.say(h, ME, 90 * DAY + n * MINUTE, &format!("8{}D", "=".repeat(signs)))?;
    }
    for n in (0..240).filter(|n| !(120..122).contains(n)) {
        s.say(h, if n % 3 == 0 { ME } else { h }, 90 * DAY + n * MINUTE, &format!("Before {n}"))?;
    }

    // Notes to oneself, and a long chat to scroll in.
    s.chat(ME, None)?;
    s.say(ME, ME, 7 * DAY, "Library card: ask for a new one")?;
    let g = "person:grace";
    s.chat(g, None)?;
    for n in 0..600 {
        let who = if n % 3 == 0 { ME } else { g };
        let words = if n % 7 == 0 { "And something longer now and then, so that the lines have to wrap and the bubbles are not all of one height. That matters for scrolling." } else { "Counting" };
        s.say(g, who, 20 * DAY - n * 40 * MINUTE, &format!("{words} {}", n + 1))?;
    }
    Ok(())
}

fn garden(s: &mut Seed) -> Result<()> {
    s.chat(GARDEN, Some("Community garden"))?;
    let all: Vec<String> = PEOPLE.iter().map(|p| p.0.to_string()).chain([ME.to_string()]).collect();
    for (group, name) in [(GARDEN_NEWS, "Community garden"), (GARDEN_TOOLS, "Tool shed")] {
        s.chat(group, Some(name))?;
        s.store.set_chat_kind(group, ChatKind::Group, Some(GARDEN))?;
        s.store.set_group_members(group, &all)?;
    }
    s.store.set_announcements_group(GARDEN_NEWS)?;
    s.say(GARDEN_NEWS, "person:farid", 2 * DAY, "The water is back on from Monday.")?;
    s.say(GARDEN_TOOLS, "person:grace", 6 * DAY, "Who has the long rake?")?;
    s.say(GARDEN_TOOLS, "person:emma", 6 * DAY - HOUR, "I do, back on Friday")?;
    Ok(())
}

fn stories(s: &mut Seed) -> Result<()> {
    s.store.ensure_chat(STORIES, None, ChatKind::Status)?;
    s.add(STORIES, "person:emma", 5 * HOUR, photo(900, 1600, 0, Some("Good morning!")), Some("photo:900x1600:0"))?;
    s.add(STORIES, "person:emma", 3 * HOUR, text("Tea first."), None)?;
    s.add(STORIES, "person:farid", 8 * HOUR, text("First tomatoes of the year 🍅"), None)?;
    let mine = s.add(STORIES, ME, 2 * HOUR, text("On the train"), None)?;
    s.store.record_status(&mine, &["person:anna".into(), "person:ben".into()])?;
    s.store.note_receipt(STORIES, &mine, &Receipt { who: "person:anna".into(), delivered: 0, read: 0, played: s.now - HOUR })?;
    Ok(())
}

fn calls(s: &Seed) -> Result<()> {
    let call = |n: u32, peer: &str, from_me, video, result, ago: i64, duration| CallRecord {
        id: format!("seed-{n}"),
        peer: peer.into(),
        from_me,
        video,
        group: peer.starts_with("group:"),
        result,
        timestamp: s.now - ago,
        duration,
    };
    s.store.upsert_calls(&[
        call(1, "person:anna", false, false, CallResult::Missed, 7 * HOUR, 0),
        call(2, "person:anna", true, false, CallResult::Connected, 6 * HOUR, 312),
        call(3, "person:ben", false, true, CallResult::Connected, 2 * DAY, 1240),
        call(4, HIKING, true, false, CallResult::Connected, 5 * DAY, 2700),
        call(5, "person:carla", true, false, CallResult::Cancelled, 6 * DAY, 0),
    ])
}

pub fn sticker_ref(n: u32) -> StickerRef {
    StickerRef {
        hash: format!("sticker:{n}"),
        direct_path: None,
        media_key: None,
        enc_sha: None,
        mime: "image/png".into(),
        width: 256,
        height: 256,
        file_length: 4_000,
        lottie: false,
    }
}

/// A sticker pack, and its stickers with the emojis they stand for.
pub type Pack = (StickerPackInfo, Vec<(StickerRef, Vec<String>)>);

/// The store's packs: the first is installed.
pub fn packs() -> Vec<Pack> {
    [("faces", "Round faces", 0..6), ("more", "More faces", 6..10)]
        .into_iter()
        .map(|(id, name, stickers)| {
            let info = StickerPackInfo {
                id: id.into(),
                name: name.into(),
                publisher: "Demo".into(),
                description: None,
                animated: false,
                tray: pictures::sticker(stickers.start),
                tray_id: None,
                installed: id == "faces",
            };
            (info, stickers.map(|n| (sticker_ref(n), vec!["🙂".into()])).collect())
        })
        .collect()
}

fn stickers(s: &Seed) -> Result<()> {
    let (pack, stickers) = packs().remove(0);
    s.store.save_sticker_pack(&pack, &stickers)?;
    s.store.set_sticker_favourite("sticker:2", true, s.now)?;
    (0..6).try_for_each(|n| s.store.set_sticker_recent(&format!("sticker:{n}"), s.now - n))
}

pub fn channel() -> Channel {
    Channel {
        jid: BIRDS.into(),
        name: "Birds of the week".into(),
        description: Some("One bird, every week.".into()),
        subscribers: 12_480,
        verified: true,
        role: "subscriber".into(),
    }
}

pub fn posts(now: i64) -> Vec<ChannelPost> {
    vec![
        ChannelPost { server_id: 1, timestamp: now - 8 * DAY, content: text("The kingfisher dives with its eyes covered."), reactions: vec![("💙".into(), 214), ("😮".into(), 31)] },
        ChannelPost { server_id: 2, timestamp: now - DAY, content: text("Swifts sleep while they fly."), reactions: vec![("👍".into(), 97)] },
    ]
}
