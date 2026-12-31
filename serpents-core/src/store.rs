//! Local message cache (`<app>.db`). The protocol's keys live in a
//! database of the backend; this one only holds what the UI shows:
//! chats, messages (with the raw protobuf so media can be fetched later),
//! contact names and poll votes.
//!
//! Queries are written with [Diesel](https://diesel.rs) against the tables in
//! [`schema`]. The database's version is the number of the last migration that
//! was applied to it (see [`MIGRATIONS`]).

mod schema;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sqlite::pragma::{ConnectionPragma, PerConnection, PerSchema, Pragma, PragmaKeyword, SchemaPragma, WritePragma};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};

use crate::error::{Error, Fault, Result};
use crate::fl;
use crate::model::*;
use crate::service::get as service;
use crate::sticker_file::StickerPackOf;
use schema::*;

/// What creates the database, from `serpents-core/migrations`. While the app is in
/// development there is only the one step: a database from before a change is
/// not brought up to date, linking the app again makes a new one.
const MIGRATIONS: EmbeddedMigrations = embed_migrations!();

pub struct Store {
    /// The one connection that writes (SQLite allows one writer at a time).
    conn: Mutex<SqliteConnection>,
    /// Read-only connections. With WAL, reads on these never wait for a write in
    /// progress, so the UI thread does not stall while history sync writes.
    readers: Vec<Mutex<SqliteConnection>>,
    next_reader: std::sync::atomic::AtomicUsize,
    /// The user parts of our own addresses (see [`Store::set_own`]).
    own: std::sync::RwLock<Vec<String>>,
}

/// Read-only connections, for reads from several threads at once.
const READERS: usize = 4;

struct JournalMode;

impl Pragma for JournalMode {
    const NAME: &'static str = "journal_mode";
    type Scope = PerSchema;
}

impl WritePragma for JournalMode {
    type Argument<'a> = PragmaKeyword;
}

/// Makes a connection read-only.
struct QueryOnly;

impl Pragma for QueryOnly {
    const NAME: &'static str = "query_only";
    type Scope = PerConnection;
}

impl WritePragma for QueryOnly {
    type Argument<'a> = bool;
}

/// The key of an encrypted database: 32 random bytes.
#[derive(Clone)]
pub struct Key([u8; 32]);

impl Key {
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// As SQLCipher takes it to mean the key itself, not a password that a key
    /// has to be made of first, which takes a while for each connection.
    pub fn raw(&self) -> String {
        let hex: String = self.0.iter().map(|b| format!("{b:02x}")).collect();
        format!("x'{hex}'")
    }
}

/// Unlocks an encrypted database, or makes a new one encrypted. The app has to
/// bring SQLCipher for that; plain SQLite would take the command, do nothing,
/// and write everything in the clear.
fn unlock(conn: &mut SqliteConnection, key: &Key) -> Result<()> {
    #[derive(QueryableByName)]
    struct Cipher {
        #[diesel(sql_type = diesel::sql_types::Text)]
        #[allow(dead_code)]
        cipher_version: String,
    }
    conn.batch_execute(&format!("PRAGMA key = \"{}\"", key.raw()))?;
    let cipher: Vec<Cipher> = diesel::sql_query("PRAGMA cipher_version").load(conn)?;
    if cipher.is_empty() {
        return Err(Fault::App.with("SQLite cannot encrypt: SQLCipher is not in this program"));
    }
    Ok(())
}

pub fn connect(path: &Path) -> Result<SqliteConnection> {
    let path = path.to_str().ok_or_else(|| Fault::SavedData.with(format!("{} is not valid UTF-8", path.display())))?;
    let mut conn = SqliteConnection::establish(path)?;
    conn.set_busy_timeout(std::time::Duration::from_secs(5));
    Ok(conn)
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, None)
    }

    /// A database that nobody without `key` can read.
    pub fn open_encrypted(path: &Path, key: &Key) -> Result<Self> {
        Self::open_with(path, Some(key))
    }

    fn open_with(path: &Path, key: Option<&Key>) -> Result<Self> {
        let connect = |path| {
            let mut conn = connect(path)?;
            if let Some(key) = key {
                unlock(&mut conn, key)?;
            }
            Ok::<_, Error>(conn)
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut conn = connect(path)?;
        JournalMode::set(PragmaKeyword::new("wal"), None, &mut conn)?;
        for version in conn.run_pending_migrations(MIGRATIONS).map_err(|e| Fault::SavedData.with(e.to_string()))? {
            log::info!("message cache is now at version {version}");
        }
        // Readers see every committed write; a busy writer never blocks them.
        let readers = (0..READERS)
            .map(|_| {
                let mut r = connect(path)?;
                QueryOnly::set(true, &mut r)?;
                Ok(Mutex::new(r))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { conn: Mutex::new(conn), readers, next_reader: Default::default(), own: Default::default() })
    }

    /// An empty database, as after the first start: the app was linked (again), and
    /// the phone sends everything. Only what the phone does not know stays:
    /// unsent texts and the chats' background pictures.
    pub fn start_over(&self) -> Result<()> {
        #[derive(QueryableByName)]
        struct Table {
            #[diesel(sql_type = diesel::sql_types::Text)]
            name: String,
        }
        let drafts = self.drafts().unwrap_or_default();
        let backgrounds: Vec<(String, String)> = chats::table
            .filter(chats::background.is_not_null())
            .select((chats::jid, chats::background.assume_not_null()))
            .load(&mut *self.rdb())
            .unwrap_or_default();
        {
            let db = &mut *self.db();
            db.immediate_transaction(|db| {
                let tables: Vec<Table> =
                    diesel::sql_query("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'").load(db)?;
                for t in tables {
                    diesel::sql_query(format!("DROP TABLE \"{}\"", t.name)).execute(db)?;
                }
                Ok::<_, Error>(())
            })?;
            db.run_pending_migrations(MIGRATIONS).map_err(|e| Fault::SavedData.with(e.to_string()))?;
        }
        for (chat, text) in drafts {
            self.set_draft(&chat, &text)?;
        }
        for (chat, picture) in backgrounds {
            self.ensure_chat(&chat, None, service().kind(&chat))?;
            self.set_chat_background(&chat, Some(&picture))?;
        }
        Ok(())
    }

    fn db(&self) -> MutexGuard<'_, SqliteConnection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A free read-only connection (or the next one in turn, if all are busy).
    fn rdb(&self) -> MutexGuard<'_, SqliteConnection> {
        for r in &self.readers {
            if let Ok(guard) = r.try_lock() {
                return guard;
            }
        }
        let i = self.next_reader.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % self.readers.len();
        self.readers[i].lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs several statements as one: all of them take effect, or none.
    fn write<T>(&self, f: impl FnOnce(&mut SqliteConnection) -> Result<T>) -> Result<T> {
        self.db().immediate_transaction(f)
    }

    // ---------------------------------------------------------------- contacts

    pub fn set_contact_name(&self, jid: &str, name: Option<&str>, push_name: Option<&str>) -> Result<()> {
        #[derive(Insertable, AsChangeset)]
        #[diesel(table_name = contacts)]
        struct Names<'a> {
            jid: &'a str,
            name: Option<&'a str>,
            push_name: Option<&'a str>,
        }
        // A hidden number is not a name; keep whatever is known
        // (a changeset leaves the fields that are `None` as they are).
        let names = Names {
            jid,
            name: name.filter(|n| !service().is_placeholder(n)),
            push_name: push_name.filter(|n| !service().is_placeholder(n)),
        };
        diesel::insert_into(contacts::table)
            .values(&names)
            .on_conflict(contacts::jid)
            .do_update()
            .set(&names)
            .execute(&mut *self.db())?;
        Ok(())
    }

    /// Keeps the partly hidden number the service gave for someone (nothing else
    /// is kept here: not a name).
    pub fn set_masked_number(&self, jid: &str, number: &str) -> Result<()> {
        if !service().is_placeholder(number) {
            return Ok(());
        }
        let jid = bare(jid);
        diesel::insert_into(contacts::table)
            .values((contacts::jid.eq(&jid), contacts::masked_number.eq(number)))
            .on_conflict(contacts::jid)
            .do_update()
            .set(contacts::masked_number.eq(number))
            .execute(&mut *self.db())?;
        Ok(())
    }

    fn masked_number(&self, jid: &str) -> Option<String> {
        contacts::table.find(bare(jid)).select(contacts::masked_number).first::<Option<String>>(&mut *self.rdb()).ok().flatten()
    }

    fn names_of(&self, jid: &str) -> (Option<String>, Option<String>) {
        contacts::table
            .find(jid)
            .select((contacts::name, contacts::push_name))
            .first(&mut *self.rdb())
            .unwrap_or((None, None))
    }

    /// The name saved in the address book, under either the LID or the
    /// phone-number address.
    pub fn saved_name(&self, jid: &str) -> Option<String> {
        let jid = bare(jid);
        let alias = self.alias_of(&jid);
        [Some(jid.as_str()), alias.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|j| self.names_of(j).0.filter(|n| !n.trim().is_empty() && !service().is_placeholder(n)))
    }

    /// The name the person set for themselves (their "push name").
    pub fn push_name(&self, jid: &str) -> Option<String> {
        let jid = bare(jid);
        let alias = self.alias_of(&jid);
        [Some(jid.as_str()), alias.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|j| self.names_of(j).1.filter(|n| !n.trim().is_empty()))
    }

    /// The phone number of an account, formatted (`+49 15712345678`), when
    /// known: directly for a phone-number address, through the alias for a LID.
    pub fn phone_number(&self, jid: &str) -> Option<String> {
        let jid = bare(jid);
        let other = || self.alias_of(&jid).and_then(|a| service().phone_number(&a).map(format_phone));
        service().phone_number(&jid).map(format_phone).or_else(other)
    }

    /// How a person is shown: the saved name; for anyone not in the address
    /// book their phone number; then their push name
    /// (`~Name`), or the partly hidden number the service gives. A group or channel
    /// by its name. Never an internal id (a LID or a group's number).
    pub fn display_name(&self, jid: &str) -> String {
        if let Some(n) = self.saved_name(jid) {
            return n;
        }
        let bare = bare(jid);
        let kind = service().kind(&bare);
        if matches!(kind, ChatKind::Group | ChatKind::Newsletter) {
            let named = self.chat(&bare).ok().flatten().map(|c| c.name).filter(|n| !n.trim().is_empty() && !service().is_placeholder(n));
            return named.unwrap_or_else(|| if kind == ChatKind::Group { fl!("unknown-group") } else { fl!("unknown-channel") });
        }
        if service().trusts_own_names()
            && let Some(p) = self.push_name(jid)
        {
            return p;
        }
        if let Some(pn) = self.phone_number(jid) {
            return pn;
        }
        if let Some(p) = self.push_name(jid) {
            return format!("~{p}");
        }
        if let Some(n) = self.masked_number(jid) {
            return n;
        }
        if service().is_main(&bare) { fl!("unknown-contact") } else { service().user(&bare).to_string() }
    }

    /// Everyone's names at once, for naming many: [`Self::display_name`] asks
    /// the database several times for each.
    pub fn names(&self) -> Result<Names> {
        let rows: Vec<(String, PersonNames)> = contacts::table
            .select((contacts::jid, (contacts::name, contacts::push_name, contacts::masked_number)))
            .load(&mut *self.rdb())?;
        let aliases: Vec<(String, String)> = jid_alias::table.select((jid_alias::lid, jid_alias::pn)).load(&mut *self.rdb())?;
        let mut other = HashMap::with_capacity(2 * aliases.len());
        for (lid, pn) in aliases {
            other.entry(pn.clone()).or_insert_with(|| lid.clone());
            other.insert(lid, pn);
        }
        Ok(Names { people: rows.into_iter().collect(), other })
    }

    /// A message sender in a group: like [`Self::display_name`], with the
    /// push name added for someone not in the address book (`+49 … ~Name`).
    pub fn sender_label(&self, jid: &str) -> String {
        let name = self.display_name(jid);
        if !service().trusts_own_names()
            && self.saved_name(jid).is_none()
            && !name.starts_with('~')
            && let Some(p) = self.push_name(jid)
        {
            return format!("{name} ~{p}");
        }
        name
    }

    // ----------------------------------------------------------- LID ↔ phone

    /// Records that `lid` and `pn` are the same account. Returns `true` if new.
    pub fn set_alias(&self, lid: &str, pn: &str) -> Result<bool> {
        let (lid, pn) = (bare(lid), bare(pn));
        if !service().is_main(&lid) || service().phone_number(&pn).is_none() {
            return Ok(false);
        }
        self.write(|db| {
            let upsert = diesel::insert_into(jid_alias::table)
                .values((jid_alias::lid.eq(&lid), jid_alias::pn.eq(&pn)))
                .on_conflict(jid_alias::lid)
                .do_update()
                .set(jid_alias::pn.eq(&pn));
            let new = diesel::query_dsl::methods::FilterDsl::filter(upsert, jid_alias::pn.ne(&pn)).execute(db)? > 0;
            if new {
                // Calls are filed under the LID when it is known, like chats.
                diesel::update(calls::table.filter(calls::peer.eq(&pn))).set(calls::peer.eq(&lid)).execute(db)?;
            }
            Ok(new)
        })
        .inspect(|_| {
            // One of ours: now both are known.
            let mut own = self.own.write().unwrap_or_else(|e| e.into_inner());
            let (lid, pn) = (service().user(&lid), service().user(&pn));
            if own.iter().any(|o| o == lid || o == pn) {
                *own = vec![lid.to_string(), pn.to_string()];
            }
        })
    }

    /// The address is no longer one of a person's.
    pub fn forget_alias(&self, lid: &str) -> Result<()> {
        diesel::delete(jid_alias::table.find(lid)).execute(&mut *self.db())?;
        Ok(())
    }

    // What an address means is asked for here, not read from it.

    /// The kind of chat an address belongs to.
    pub fn kind_of(&self, address: &str) -> ChatKind {
        service().kind(address)
    }

    /// The one address that stands for a person, whichever of theirs this is:
    /// the one their chat has (the LID if it is known). A group's is its own.
    pub fn person(&self, address: &str) -> String {
        let address = bare(address);
        self.alias_of(&address).filter(|a| service().is_main(a)).unwrap_or(address)
    }

    /// Whether two addresses are the same person's.
    pub fn same_person(&self, a: &str, b: &str) -> bool {
        a == b || self.person(a) == self.person(b)
    }

    /// Tells the store which account this is.
    pub fn set_own(&self, address: &str) {
        let address = bare(address);
        let own = [Some(address.clone()), self.alias_of(&address)];
        *self.own.write().unwrap_or_else(|e| e.into_inner()) = own.iter().flatten().map(|a| service().user(a).to_string()).filter(|u| !u.is_empty()).collect();
    }

    /// Whether this is our own account, under any of its addresses.
    pub fn is_me(&self, address: &str) -> bool {
        let user = service().user(address);
        self.own.read().unwrap_or_else(|e| e.into_inner()).iter().any(|o| o == user)
    }

    /// The other address of the same account (LID → phone number or back).
    pub fn alias_of(&self, jid: &str) -> Option<String> {
        let jid = bare(jid);
        let db = &mut *self.rdb();
        if service().is_main(&jid) {
            jid_alias::table.find(&jid).select(jid_alias::pn).first(db).ok()
        } else {
            jid_alias::table.filter(jid_alias::pn.eq(&jid)).select(jid_alias::lid).first(db).ok()
        }
    }

    /// Merges the chat `from` into `into` (same account under two addresses):
    /// messages, reactions, votes and list memberships move over, flags merge.
    pub fn merge_chat(&self, from: &str, into: &str) -> Result<bool> {
        if from == into {
            return Ok(false);
        }
        self.write(|db| {
            let chat = |jid: &str, db: &mut SqliteConnection| {
                chats::table.find(jid).select(ChatRow::as_select()).first(db).optional()
            };
            let Some(old) = chat(from, db)? else { return Ok(false) };
            let background = |jid: &str, db: &mut SqliteConnection| {
                chats::table.find(jid).select(chats::background).first::<Option<String>>(db).optional().map(Option::flatten)
            };
            if let Some(new) = chat(into, db)? {
                let kept_background = background(into, db)?.or(background(from, db)?);
                diesel::update(chats::table.find(into))
                    .set((
                        chats::name.eq(if new.name.is_empty() { &old.name } else { &new.name }),
                        chats::preview.eq(if old.last_ts > new.last_ts { &old.preview } else { &new.preview }),
                        chats::last_ts.eq(new.last_ts.max(old.last_ts)),
                        chats::unread.eq(new.unread + old.unread),
                        chats::pinned.eq(new.pinned.max(old.pinned)),
                        chats::favourite.eq(new.favourite || old.favourite),
                        chats::background.eq(kept_background),
                    ))
                    .execute(db)?;
                diesel::delete(chats::table.find(from)).execute(db)?;
            } else {
                diesel::update(chats::table.find(from)).set(chats::jid.eq(into)).execute(db)?;
            }
            // What both chats have stays as it is in `into`; the rest moves.
            {
                let kept = diesel::alias!(messages as kept);
                let both = kept.filter(kept.field(messages::chat).eq(into)).select(kept.field(messages::id));
                diesel::delete(messages::table.filter(messages::chat.eq(from)).filter(messages::id.eq_any(both)))
                    .execute(db)?;
                diesel::update(messages::table.filter(messages::chat.eq(from))).set(messages::chat.eq(into)).execute(db)?;
            }
            {
                let kept = diesel::alias!(reactions as kept);
                let both = kept
                    .filter(kept.field(reactions::chat).eq(into))
                    .filter(kept.field(reactions::id).eq(reactions::id))
                    .filter(kept.field(reactions::sender).eq(reactions::sender));
                diesel::delete(reactions::table.filter(reactions::chat.eq(from)).filter(diesel::dsl::exists(both)))
                    .execute(db)?;
                diesel::update(reactions::table.filter(reactions::chat.eq(from)))
                    .set(reactions::chat.eq(into))
                    .execute(db)?;
            }
            {
                let kept = diesel::alias!(receipts as kept);
                let both = kept
                    .filter(kept.field(receipts::chat).eq(into))
                    .filter(kept.field(receipts::id).eq(receipts::id))
                    .filter(kept.field(receipts::who).eq(receipts::who));
                diesel::delete(receipts::table.filter(receipts::chat.eq(from)).filter(diesel::dsl::exists(both)))
                    .execute(db)?;
                diesel::update(receipts::table.filter(receipts::chat.eq(from)))
                    .set(receipts::chat.eq(into))
                    .execute(db)?;
            }
            {
                let kept = diesel::alias!(poll_votes as kept);
                let both = kept
                    .filter(kept.field(poll_votes::chat).eq(into))
                    .filter(kept.field(poll_votes::id).eq(poll_votes::id))
                    .filter(kept.field(poll_votes::voter).eq(poll_votes::voter));
                diesel::delete(poll_votes::table.filter(poll_votes::chat.eq(from)).filter(diesel::dsl::exists(both)))
                    .execute(db)?;
                diesel::update(poll_votes::table.filter(poll_votes::chat.eq(from)))
                    .set(poll_votes::chat.eq(into))
                    .execute(db)?;
            }
            {
                let kept = diesel::alias!(list_members as kept);
                let both = kept.filter(kept.field(list_members::chat).eq(into)).select(kept.field(list_members::list_id));
                diesel::delete(
                    list_members::table.filter(list_members::chat.eq(from)).filter(list_members::list_id.eq_any(both)),
                )
                .execute(db)?;
                diesel::update(list_members::table.filter(list_members::chat.eq(from)))
                    .set(list_members::chat.eq(into))
                    .execute(db)?;
            }
            Ok(true)
        })
    }

    /// Every LID that appears anywhere (chats, senders, reactions, votes,
    /// contacts, people in system messages) without a known phone number.
    pub fn lids_without_alias(&self) -> Result<Vec<String>> {
        let (main, _) = service().people();
        let db = &mut *self.rdb();
        let mut lids = BTreeSet::new();
        lids.extend(chats::table.filter(chats::jid.like(main)).select(chats::jid).load::<String>(db)?);
        lids.extend(
            messages::table
                .filter(messages::sender.like(main))
                .select(messages::sender.assume_not_null())
                .distinct()
                .load::<String>(db)?,
        );
        lids.extend(
            reactions::table.filter(reactions::sender.like(main)).select(reactions::sender).distinct().load::<String>(db)?,
        );
        lids.extend(
            poll_votes::table.filter(poll_votes::voter.like(main)).select(poll_votes::voter).distinct().load::<String>(db)?,
        );
        lids.extend(contacts::table.filter(contacts::jid.like(main)).select(contacts::jid).load::<String>(db)?);
        // Who joined, left or was added may never have written anything.
        let notices = messages::table
            .filter(messages::body.like(format!("%{{\"Info\":{main}%")))
            .select(messages::body)
            .load::<String>(db)?;
        for body in notices {
            if let Ok(Body { content: Content::Info(info), .. }) = serde_json::from_str(&body) {
                lids.extend(info.people().map(|j| bare(j)).filter(|j| service().is_main(j)));
            }
        }
        let known: HashSet<String> = jid_alias::table.select(jid_alias::lid).load(db)?.into_iter().collect();
        // One entry per person: some addresses name a device, too.
        let people: BTreeSet<String> = lids.iter().map(|l| bare(l)).filter(|l| !known.contains(l)).collect();
        Ok(people.into_iter().collect())
    }

    /// Words the chat list's system messages ("… left") with the names known
    /// now: they keep the ones from when the message came. Returns `true` if
    /// one changed.
    pub fn refresh_info_previews(&self) -> Result<bool> {
        let previews = chats::table
            .filter(chats::preview.like("{\"Info\":%"))
            .select((chats::jid, chats::preview))
            .load::<(String, String)>(&mut *self.rdb())?;
        let mut changed = false;
        for (jid, stored) in previews {
            let Summary::Info { info, mut names } = Summary::from_stored(&stored) else { continue };
            if info.kind.is_quiet() {
                self.refresh_preview(&jid)?;
                changed = true;
                continue;
            }
            for who in info.people().filter(|j| service().is_address(j)) {
                let us = names.get(who).is_some_and(|(_, us)| *us);
                names.insert(who.clone(), (self.display_name(who), us));
            }
            let new = Summary::Info { info, names }.to_stored();
            if new != stored {
                // Not over a message that came meanwhile.
                changed |= diesel::update(chats::table.find(&jid).filter(chats::preview.eq(&stored)))
                    .set(chats::preview.eq(&new))
                    .execute(&mut *self.db())?
                    > 0;
            }
        }
        Ok(changed)
    }

    /// Direct chats whose other address is not known yet.
    pub fn direct_chats_without_alias(&self) -> Result<Vec<String>> {
        let (main, number) = service().people();
        let lid_unknown = chats::jid.like(main).and(chats::jid.ne_all(jid_alias::table.select(jid_alias::lid)));
        let pn_unknown =
            chats::jid.like(number).and(chats::jid.ne_all(jid_alias::table.select(jid_alias::pn)));
        Ok(chats::table
            .filter(chats::kind.eq(ChatKind::Direct.as_str()))
            .filter(lid_unknown.or(pn_unknown))
            .select(chats::jid)
            .load(&mut *self.rdb())?)
    }

    // ----------------------------------------------------------------- avatars

    /// (picture id, cached file, last check) for a JID.
    pub fn avatar(&self, jid: &str) -> Option<(Option<String>, Option<String>, i64)> {
        avatars::table
            .find(jid)
            .select((avatars::picture_id, avatars::path, avatars::checked_at))
            .first(&mut *self.rdb())
            .ok()
    }

    pub fn set_avatar(&self, jid: &str, picture_id: Option<&str>, path: Option<&str>, checked_at: i64) -> Result<()> {
        diesel::replace_into(avatars::table)
            .values((
                avatars::jid.eq(jid),
                avatars::picture_id.eq(picture_id),
                avatars::path.eq(path),
                avatars::checked_at.eq(checked_at),
            ))
            .execute(&mut *self.db())?;
        Ok(())
    }

    pub fn forget_avatar(&self, jid: &str) -> Result<()> {
        diesel::delete(avatars::table.find(jid)).execute(&mut *self.db())?;
        Ok(())
    }

    /// Everyone known, as (JID, name), sorted by name.
    pub fn contacts(&self) -> Result<Vec<(String, String)>> {
        let rows: Vec<(String, Option<String>, Option<String>)> = contacts::table
            .filter(contacts::jid.like(service().people().1).or(contacts::jid.like(service().people().0)))
            // Not who is only known by a partly hidden number.
            .filter(contacts::masked_number.is_null().or(contacts::name.is_not_null()).or(contacts::push_name.is_not_null()))
            .select((contacts::jid, contacts::name, contacts::push_name))
            .load(&mut *self.rdb())?;
        let mut people: Vec<(String, String)> = rows
            .into_iter()
            .map(|(jid, name, push_name)| {
                let shown = [name, push_name].into_iter().flatten().find(|n| !n.is_empty());
                let shown = shown.unwrap_or_else(|| jid.clone());
                (jid, shown)
            })
            .collect();
        people.sort_by_cached_key(|(_, name)| name.to_ascii_lowercase());
        Ok(people)
    }

    /// Everyone in the phone's address book, once each, by name.
    pub fn saved_contacts(&self) -> Result<Vec<SavedContact>> {
        let rows: Vec<(String, String)> = contacts::table
            .filter(contacts::jid.like(service().people().1).or(contacts::jid.like(service().people().0)))
            .filter(contacts::name.is_not_null())
            .select((contacts::jid, contacts::name.assume_not_null()))
            .load(&mut *self.rdb())?;
        let aliases: Vec<(String, String)> = jid_alias::table.select((jid_alias::lid, jid_alias::pn)).load(&mut *self.rdb())?;
        let numbers: std::collections::HashMap<&str, &str> = aliases.iter().map(|(l, p)| (l.as_str(), p.as_str())).collect();
        let lids: std::collections::HashMap<&str, &str> = aliases.iter().map(|(l, p)| (p.as_str(), l.as_str())).collect();
        let mut people = std::collections::BTreeMap::new();
        for (jid, name) in rows {
            if name.trim().is_empty() || service().is_placeholder(&name) {
                continue;
            }
            let bare = bare(&jid);
            // Saved under the phone number, the LID or both: one person.
            let jid = lids.get(bare.as_str()).map_or(bare.clone(), |l| l.to_string());
            let pn = if service().is_main(&jid) { numbers.get(jid.as_str()).copied() } else { Some(jid.as_str()) };
            let number = pn.and_then(|p| service().phone_number(p)).map(format_phone).unwrap_or_default();
            people.entry(jid.clone()).or_insert(SavedContact { jid, name, number, ..Default::default() });
        }
        let mut people: Vec<_> = people.into_values().collect();
        people.sort_by_cached_key(|c| c.name.to_lowercase());
        Ok(people)
    }

    /// Someone was removed from the phone's address book: shown by their
    /// number again.
    pub fn forget_contact_name(&self, jid: &str) -> Result<()> {
        let jid = bare(jid);
        let alias = self.alias_of(&jid);
        for j in [Some(jid), alias].into_iter().flatten() {
            diesel::update(contacts::table.find(j)).set(contacts::name.eq(None::<String>)).execute(&mut *self.db())?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------- chats

    /// Creates the chat if needed; only non-empty `name` overwrites.
    pub fn ensure_chat(&self, jid: &str, name: Option<&str>, kind: ChatKind) -> Result<()> {
        self.write(|db| {
            let known: Option<String> = chats::table.find(jid).select(chats::kind).first(db).optional()?;
            match known {
                None => {
                    diesel::insert_into(chats::table)
                        .values((chats::jid.eq(jid), chats::name.eq(name.unwrap_or_default()), chats::kind.eq(kind.as_str())))
                        .execute(db)?;
                }
                Some(known) => {
                    // A community stays one.
                    // What the server said about a group is more than its address tells.
                    let kind = if [ChatKind::Community.as_str(), ANNOUNCEMENTS].contains(&known.as_str()) { known.as_str() } else { kind.as_str() };
                    let name = name.filter(|n| !n.is_empty());
                    diesel::update(chats::table.find(jid))
                        .set((name.map(|n| chats::name.eq(n)), chats::kind.eq(kind)))
                        .execute(db)?;
                }
            }
            Ok(())
        })
    }

    pub fn set_chat_kind(&self, jid: &str, kind: ChatKind, parent: Option<&str>) -> Result<()> {
        diesel::update(chats::table.find(jid))
            .set((chats::kind.eq(kind.as_str()), parent.map(|p| chats::parent.eq(p))))
            .execute(&mut *self.db())?;
        Ok(())
    }

    /// The group is its community's announcements group.
    pub fn set_announcements_group(&self, jid: &str) -> Result<()> {
        diesel::update(chats::table.find(jid)).set(chats::kind.eq(ANNOUNCEMENTS)).execute(&mut *self.db())?;
        Ok(())
    }

    pub fn is_announcements_group(&self, jid: &str) -> bool {
        service().kind(jid) == ChatKind::Group
            && chats::table.find(jid).select(chats::kind.eq(ANNOUNCEMENTS)).first::<bool>(&mut *self.rdb()).unwrap_or(false)
    }

    /// A chat's own background picture (a file), if it has one.
    pub fn chat_background(&self, jid: &str) -> Option<String> {
        chats::table.find(jid).select(chats::background).first::<Option<String>>(&mut *self.rdb()).ok().flatten()
    }

    /// Gives a chat a background picture of its own, or (`None`) the app's.
    pub fn set_chat_background(&self, jid: &str, file: Option<&str>) -> Result<()> {
        diesel::update(chats::table.find(jid)).set(chats::background.eq(file)).execute(&mut *self.db())?;
        Ok(())
    }

    pub fn set_chat_flag(&self, jid: &str, flag: ChatFlag, value: i64) -> Result<()> {
        let db = &mut *self.db();
        let chat = diesel::update(chats::table.find(jid));
        let on = value != 0;
        match flag {
            ChatFlag::Unread => chat.set(chats::unread.eq(value)).execute(db),
            // A pinned chat is not archived.
            ChatFlag::Pinned if on => chat.set((chats::pinned.eq(value), chats::archived.eq(false))).execute(db),
            ChatFlag::Pinned => chat.set(chats::pinned.eq(0)).execute(db),
            ChatFlag::Archived => chat.set(chats::archived.eq(on)).execute(db),
            ChatFlag::MutedUntil => chat.set(chats::muted_until.eq(value)).execute(db),
            ChatFlag::Favourite => chat.set(chats::favourite.eq(on)).execute(db),
            ChatFlag::Locked => chat.set(chats::locked.eq(on)).execute(db),
            ChatFlag::Ephemeral => chat.set(chats::ephemeral.eq(value)).execute(db),
            ChatFlag::Request => chat.set(chats::request.eq(on)).execute(db),
        }?;
        Ok(())
    }

    /// A sender's name as kept with their messages: empty when only "Unknown
    /// contact" can be said, which is worded when the message is read.
    pub fn sender_name_for_cache(&self, jid: &str) -> String {
        let name = self.display_name(jid);
        if name == fl!("unknown-contact") { String::new() } else { name }
    }

    /// Makes `m` the chat's latest message, if it is.
    pub fn bump_chat_with(&self, m: &ChatMessage, unread_delta: i64) -> Result<()> {
        if matches!(&m.content, Content::Info(i) if i.kind.is_quiet()) {
            return Ok(());
        }
        // Who wrote it matters in groups only; nobody wrote a system message.
        let sender = match &m.content {
            _ if service().kind(&m.key.chat) != ChatKind::Group => None,
            Content::Info(_) | Content::Call { .. } => None,
            _ if m.key.from_me => Some(crate::info::ME),
            _ => m.key.sender.as_deref(),
        };
        self.bump_chat(&m.key.chat, sender, &m.summary().to_stored(), m.timestamp, unread_delta)
    }

    /// Sets the chat's last message time, its summary ([`Summary::to_stored`])
    /// and, in a group, who sent it.
    pub fn bump_chat(&self, jid: &str, sender: Option<&str>, preview: &str, ts: i64, unread_delta: i64) -> Result<()> {
        self.write(|db| {
            let known: Option<(i64, i64, i64)> = chats::table
                .find(jid)
                .select((chats::last_ts, chats::unread, chats::read_ts))
                .first(db)
                .optional()?;
            let Some((last_ts, unread, read_ts)) = known else { return Ok(()) };
            // Read on another device before it arrived here.
            let delta = if unread_delta > 0 && ts <= read_ts { 0 } else { unread_delta };
            diesel::update(chats::table.find(jid))
                .set((
                    (ts >= last_ts).then(|| (chats::preview.eq(preview), chats::preview_sender.eq(sender))),
                    chats::last_ts.eq(last_ts.max(ts)),
                    chats::unread.eq((unread + delta).max(0)),
                ))
                .execute(db)?;
            Ok(())
        })
    }

    /// The chat was read up to `ts` (here or on another device): only incoming
    /// messages newer than that stay unread, and later arrivals that are older
    /// do not count.
    pub fn mark_read_until(&self, jid: &str, ts: i64) -> Result<()> {
        self.write(|db| {
            let known: Option<i64> = chats::table.find(jid).select(chats::read_ts).first(db).optional()?;
            let Some(known) = known else { return Ok(()) };
            let read_ts = known.max(ts);
            let unread: i64 = incoming_after(jid, read_ts).count().get_result(db)?;
            diesel::update(chats::table.find(jid))
                .set((chats::read_ts.eq(read_ts), chats::unread.eq(unread)))
                .execute(db)?;
            Ok(())
        })
    }

    /// The incoming messages that make up a chat's unread count, newest first:
    /// (id, sender). At most `unread` of them, and none older than the last read.
    pub fn unread_incoming(&self, jid: &str) -> Result<Vec<(String, Option<String>)>> {
        let db = &mut *self.rdb();
        let known: Option<(i64, i64)> =
            chats::table.find(jid).select((chats::unread, chats::read_ts)).first(db).optional()?;
        let Some((unread, read_ts)) = known else { return Ok(vec![]) };
        Ok(incoming_after(jid, read_ts)
            .select((messages::id, messages::sender))
            .order(messages::ts.desc())
            .limit(unread.clamp(0, 1000))
            .load(db)?)
    }

    pub fn delete_chat(&self, jid: &str) -> Result<()> {
        self.write(|db| {
            diesel::delete(messages::table.filter(messages::chat.eq(jid))).execute(db)?;
            diesel::delete(reactions::table.filter(reactions::chat.eq(jid))).execute(db)?;
            diesel::delete(receipts::table.filter(receipts::chat.eq(jid))).execute(db)?;
            diesel::delete(chats::table.find(jid)).execute(db)?;
            Ok(())
        })
    }

    pub fn clear_chat(&self, jid: &str, keep_starred: bool) -> Result<()> {
        self.write(|db| {
            let all = messages::table.filter(messages::chat.eq(jid));
            if keep_starred {
                diesel::delete(all.filter(messages::starred.eq(false))).execute(db)?;
            } else {
                diesel::delete(all).execute(db)?;
            }
            diesel::update(chats::table.find(jid)).set((chats::preview.eq(""), chats::preview_sender.eq(None::<String>), chats::unread.eq(0))).execute(db)?;
            Ok(())
        })
    }

    pub fn chat(&self, jid: &str) -> Result<Option<ChatSummary>> {
        let row: Option<(ChatRow, bool)> =
            chats::table.find(jid).select((ChatRow::as_select(), written())).first(&mut *self.rdb()).optional()?;
        Ok(row.map(Into::into))
    }

    pub fn chats(&self) -> Result<Vec<ChatSummary>> {
        let rows: Vec<(ChatRow, bool)> = chats::table
            .filter(chats::kind.ne(ChatKind::Status.as_str()))
            .select((ChatRow::as_select(), written()))
            .load(&mut *self.rdb())?;
        let mut list: Vec<ChatSummary> = rows.into_iter().map(Into::into).collect();
        list.sort_by(ChatSummary::list_order);
        Ok(list)
    }

    // ------------------------------------------------------------------- lists

    pub fn upsert_list(&self, id: &str, name: &str, color: i32, order: i32, list_type: i32) -> Result<()> {
        diesel::replace_into(lists::table)
            .values((
                lists::id.eq(id),
                lists::name.eq(name),
                lists::color.eq(color),
                lists::order_index.eq(order),
                lists::list_type.eq(list_type),
            ))
            .execute(&mut *self.db())?;
        Ok(())
    }

    pub fn delete_list(&self, id: &str) -> Result<()> {
        self.write(|db| {
            diesel::delete(list_members::table.filter(list_members::list_id.eq(id))).execute(db)?;
            diesel::delete(lists::table.find(id)).execute(db)?;
            Ok(())
        })
    }

    pub fn set_list_member(&self, id: &str, chat: &str, member: bool) -> Result<()> {
        let db = &mut *self.db();
        if member {
            diesel::insert_or_ignore_into(list_members::table)
                .values((list_members::list_id.eq(id), list_members::chat.eq(chat)))
                .execute(db)?;
        } else {
            diesel::delete(list_members::table.find((id, chat))).execute(db)?;
        }
        Ok(())
    }

    pub fn clear_list_members(&self) -> Result<()> {
        diesel::delete(list_members::table).execute(&mut *self.db())?;
        Ok(())
    }

    /// User-visible lists (custom lists) with their chats, in display order.
    pub fn lists(&self) -> Result<Vec<ChatList>> {
        let db = &mut *self.rdb();
        let found: Vec<(String, String, i32)> = lists::table
            .filter(lists::list_type.eq(CUSTOM_LIST))
            .order((lists::order_index, lists::name))
            .select((lists::id, lists::name, lists::color))
            .load(db)?;
        found
            .into_iter()
            .map(|(id, name, color)| {
                let chats =
                    list_members::table.filter(list_members::list_id.eq(&id)).select(list_members::chat).load(db)?;
                Ok(ChatList { id, name, color, chats })
            })
            .collect()
    }

    /// The highest list number in use (list ids are numbers kept as text).
    pub fn max_list_id(&self) -> Result<i64> {
        let ids: Vec<String> = lists::table.select(lists::id).load(&mut *self.rdb())?;
        Ok(ids.iter().filter_map(|id| id.parse().ok()).max().unwrap_or(0))
    }

    /// Replaces the favourites set (app-state `favorites` is a full list).
    pub fn set_favourites(&self, jids: &[String]) -> Result<()> {
        self.write(|db| {
            diesel::update(chats::table).set(chats::favourite.eq(false)).execute(db)?;
            diesel::update(chats::table.filter(chats::jid.eq_any(jids))).set(chats::favourite.eq(true)).execute(db)?;
            Ok(())
        })
    }

    pub fn favourites(&self) -> Result<Vec<String>> {
        Ok(chats::table
            .filter(chats::favourite.eq(true))
            .order(chats::last_ts.desc())
            .select(chats::jid)
            .load(&mut *self.rdb())?)
    }

    // ------------------------------------------------------------------ drafts

    /// Saves the unsent text of a chat's composer; empty text removes it.
    pub fn set_draft(&self, chat: &str, text: &str) -> Result<()> {
        let db = &mut *self.db();
        if text.trim().is_empty() {
            diesel::delete(drafts::table.find(chat)).execute(db)?;
        } else {
            diesel::replace_into(drafts::table).values((drafts::chat.eq(chat), drafts::text.eq(text))).execute(db)?;
        }
        Ok(())
    }

    pub fn drafts(&self) -> Result<HashMap<String, String>> {
        Ok(drafts::table.load::<(String, String)>(&mut *self.rdb())?.into_iter().collect())
    }

    // ------------------------------------------------------------------- calls

    /// Records a call, or completes what is known about it: a later report
    /// fills in the result and the duration, never erases them.
    pub fn upsert_call(&self, c: &CallRecord) -> Result<()> {
        self.upsert_calls(std::slice::from_ref(c))
    }

    /// [`Self::upsert_call`] for many calls at once.
    pub fn upsert_calls(&self, calls: &[CallRecord]) -> Result<()> {
        self.write(|db| calls.iter().try_for_each(|c| upsert_call(db, c)))
    }

    /// Sets the outcome of a call already recorded (no-op for unknown ids).
    /// With `only_ringing`, an outcome already known is kept. Returns whether
    /// anything changed.
    pub fn finish_call(&self, id: &str, result: CallResult, duration: i64, only_ringing: bool) -> Result<bool> {
        self.write(|db| {
            let known: Option<(String, i64)> =
                calls::table.find(id).select((calls::result, calls::duration)).first(db).optional()?;
            let Some((outcome, talked)) = known else { return Ok(false) };
            if only_ringing && outcome != CallResult::Ringing.as_str() {
                return Ok(false);
            }
            diesel::update(calls::table.find(id))
                .set((calls::result.eq(result.as_str()), calls::duration.eq(talked.max(duration))))
                .execute(db)?;
            let row = calls::table.find(id).select(CallRow::as_select()).first(db)?;
            write_call_line(db, &row)?;
            Ok(true)
        })
    }

    pub fn call(&self, id: &str) -> Result<Option<CallRecord>> {
        let row = calls::table.find(id).select(CallRow::as_select()).first(&mut *self.rdb()).optional()?;
        Ok(row.map(Into::into))
    }

    /// The newest calls first.
    pub fn recent_calls(&self, limit: usize) -> Result<Vec<CallRecord>> {
        let rows = calls::table
            .order(calls::ts.desc())
            .limit(limit as i64)
            .select(CallRow::as_select())
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    pub fn clear_calls(&self) -> Result<()> {
        diesel::delete(calls::table).execute(&mut *self.db())?;
        Ok(())
    }

    // ------------------------------------------------------------- status posts

    pub fn record_status(&self, id: &str, audience: &[String]) -> Result<()> {
        let json = serde_json::to_string(audience).unwrap_or_else(|_| "[]".into());
        diesel::replace_into(status_posts::table)
            .values((status_posts::id.eq(id), status_posts::audience.eq(json)))
            .execute(&mut *self.db())?;
        Ok(())
    }

    pub fn status_audience(&self, id: &str) -> Result<Vec<String>> {
        let json: Option<String> =
            status_posts::table.find(id).select(status_posts::audience).first(&mut *self.rdb()).optional()?;
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default())
    }

    // ---------------------------------------------------------------- messages

    /// The oldest cached message of a chat: anchor for on-demand history.
    pub fn oldest_message(&self, chat: &str) -> Result<Option<(String, bool, i64)>> {
        Ok(messages::table
            .filter(messages::chat.eq(chat))
            .order(messages::ts)
            .select((messages::id, messages::from_me, messages::ts))
            .first(&mut *self.rdb())
            .optional()?)
    }

    /// Whether the phone said that it has nothing older for `chat`.
    pub fn history_complete(&self, chat: &str) -> bool {
        diesel::select(diesel::dsl::exists(history_complete::table.find(chat)))
            .get_result(&mut *self.rdb())
            .unwrap_or(false)
    }

    pub fn set_history_complete(&self, chat: &str) -> Result<()> {
        diesel::insert_or_ignore_into(history_complete::table)
            .values(history_complete::chat.eq(chat))
            .execute(&mut *self.db())?;
        Ok(())
    }

    /// Inserts a message; returns `false` if it already existed (duplicates
    /// arrive during history sync and offline drains).
    pub fn insert_message(&self, msg: &ChatMessage, raw: Option<&[u8]>) -> Result<bool> {
        let body = Body { content: msg.content.clone(), quoted: msg.quoted.clone(), forwarded: msg.forwarded, styles: msg.styles.clone() };
        let n = diesel::insert_or_ignore_into(messages::table)
            .values((
                messages::chat.eq(&msg.key.chat),
                messages::id.eq(&msg.key.id),
                messages::from_me.eq(msg.key.from_me),
                messages::sender.eq(&msg.key.sender),
                messages::sender_name.eq(&msg.sender_name),
                messages::ts.eq(msg.timestamp),
                messages::body.eq(body.to_stored()?),
                messages::raw.eq(raw),
                messages::status.eq(msg.status as i32),
                messages::starred.eq(msg.starred),
                messages::pinned.eq(msg.pinned),
                messages::edited.eq(msg.edited),
                messages::revoked.eq(msg.revoked),
            ))
            .execute(&mut *self.db())?;
        // Known already, but this copy says more: take what it adds and the
        // fuller original.
        let jpeg = match &msg.content {
            Content::Image { thumbnail, .. } | Content::Video { thumbnail, .. } => thumbnail.as_slice(),
            _ => &[],
        };
        let real_view_once = msg.content.is_view_once() && msg.content != Content::ViewOnce;
        let info = matches!(msg.content, Content::Info(_));
        if n == 0 && (!jpeg.is_empty() || real_view_once || info) {
            self.change_body(&msg.key.chat, &msg.key.id, raw, false, |body| match &mut body.content {
                // A system message read again (history sent anew): as now read.
                c @ Content::Info(_) if info && *c != msg.content => {
                    *c = msg.content.clone();
                    true
                }
                // Known only as word that view-once media came: now what it is.
                c @ Content::ViewOnce if real_view_once => {
                    *c = msg.content.clone();
                    true
                }
                // History sent again after linking anew: the thumbnail.
                Content::Image { thumbnail, .. } | Content::Video { thumbnail, .. } if thumbnail.is_empty() && !jpeg.is_empty() => {
                    *thumbnail = jpeg.to_vec();
                    true
                }
                _ => false,
            })?;
        }
        Ok(n > 0)
    }

    /// Files many messages of a history at once, with their reactions and all.
    /// Those that are here already stay as they are. Returns how many were new.
    /// The chats have to be there; [`Self::settle_chat`] brings them up to date
    /// afterwards.
    pub fn import(&self, items: &[Imported]) -> Result<u64> {
        self.write(|db| {
            let mut new = 0;
            for Imported { message: m, raw, expires_after, expires_at, receipts, votes } in items {
                let body = Body { content: m.content.clone(), quoted: m.quoted.clone(), forwarded: m.forwarded, styles: m.styles.clone() };
                let (chat, id) = (&m.key.chat, &m.key.id);
                let added = diesel::insert_or_ignore_into(messages::table)
                    .values((
                        messages::chat.eq(chat),
                        messages::id.eq(id),
                        messages::from_me.eq(m.key.from_me),
                        messages::sender.eq(&m.key.sender),
                        messages::sender_name.eq(&m.sender_name),
                        messages::ts.eq(m.timestamp),
                        messages::body.eq(body.to_stored()?),
                        messages::raw.eq(raw),
                        messages::status.eq(m.status as i32),
                        messages::starred.eq(m.starred),
                        messages::pinned.eq(m.pinned),
                        messages::edited.eq(m.edited),
                        messages::revoked.eq(m.revoked),
                        messages::expires_after.eq(i64::from(*expires_after)),
                        messages::expires_at.eq(expires_at),
                    ))
                    .execute(db)?;
                if added == 0 {
                    continue;
                }
                new += 1;
                for r in &m.reactions {
                    diesel::insert_or_ignore_into(reactions::table)
                        .values((reactions::chat.eq(chat), reactions::id.eq(id), reactions::sender.eq(&r.sender), reactions::emoji.eq(&r.emoji)))
                        .execute(db)?;
                }
                for r in receipts {
                    diesel::insert_or_ignore_into(receipts::table)
                        .values((
                            receipts::chat.eq(chat),
                            receipts::id.eq(id),
                            receipts::who.eq(&r.who),
                            receipts::delivered.eq(r.delivered),
                            receipts::read.eq(r.read),
                            receipts::played.eq(r.played),
                        ))
                        .execute(db)?;
                }
                for (voter, options) in votes {
                    let options = serde_json::to_string(options).unwrap_or_else(|_| "[]".into());
                    diesel::insert_or_ignore_into(poll_votes::table)
                        .values((poll_votes::chat.eq(chat), poll_votes::id.eq(id), poll_votes::voter.eq(voter), poll_votes::options.eq(options)))
                        .execute(db)?;
                }
            }
            Ok(new)
        })
    }

    /// After an import: the chat's newest message, and what is unread after
    /// `read_until` (Unix seconds).
    pub fn settle_chat(&self, chat: &str, read_until: i64) -> Result<()> {
        self.refresh_preview(chat)?;
        self.mark_read_until(chat, read_until)
    }

    /// Changes the body of a stored message with `change`, unless that returns
    /// `false` or the message is unknown. `raw` replaces the original if given;
    /// `edited` marks the message as edited by its sender.
    fn change_body(
        &self,
        chat: &str,
        id: &str,
        raw: Option<&[u8]>,
        edited: bool,
        change: impl FnOnce(&mut Body) -> bool,
    ) -> Result<()> {
        self.write(|db| {
            let message = messages::table.find((chat, id));
            let stored: Option<String> = message.select(messages::body).first(db).optional()?;
            let Some(stored) = stored else { return Ok(()) };
            let mut body: Body = serde_json::from_str(&stored).map_err(|e| Fault::SavedData.with(e.to_string()))?;
            if change(&mut body) {
                diesel::update(message)
                    .set((
                        messages::body.eq(body.to_stored()?),
                        raw.map(|r| messages::raw.eq(r)),
                        edited.then(|| messages::edited.eq(true)),
                    ))
                    .execute(db)?;
            }
            Ok(())
        })
    }

    pub fn replace_content(&self, chat: &str, id: &str, content: &Content, raw: Option<&[u8]>) -> Result<()> {
        self.replace_styled(chat, id, content, &[], raw)
    }

    /// The same, for text that is not plain.
    pub fn replace_styled(&self, chat: &str, id: &str, content: &Content, styles: &[StyledRange], raw: Option<&[u8]>) -> Result<()> {
        self.change_body(chat, id, raw, true, |body| {
            body.styles = styles.to_vec();
            body.content = content.clone();
            true
        })
    }

    /// Stores a preview picture for a photo or video sent without one (not an edit).
    pub fn set_thumbnail(&self, chat: &str, id: &str, jpeg: &[u8]) -> Result<()> {
        self.change_body(chat, id, None, false, |body| match &mut body.content {
            Content::Image { thumbnail, .. } | Content::Video { thumbnail, .. } => {
                *thumbnail = jpeg.to_vec();
                true
            }
            _ => false,
        })
    }

    /// Photos sent since `since` without a preview, not downloaded either, newest first:
    /// those a first-scan preview could still be fetched for.
    pub fn photos_without_preview(&self, since: i64, limit: u32) -> Result<Vec<(MsgKey, Vec<u8>)>> {
        type Row = (String, String, bool, Option<String>, Vec<u8>);
        let rows: Vec<Row> = messages::table
            .filter(messages::raw.is_not_null())
            .filter(messages::revoked.eq(false))
            .filter(messages::media_path.is_null())
            .filter(messages::body.like(IMAGE))
            .filter(messages::body.like("%\"thumbnail\":[]%"))
            .filter(messages::ts.ge(since))
            .filter(messages::body.not_like(VIEW_ONCE))
            .order(messages::ts.desc())
            .limit(limit.into())
            .select((messages::chat, messages::id, messages::from_me, messages::sender, messages::raw.assume_not_null()))
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(|(chat, id, from_me, sender, raw)| (MsgKey { chat, id, from_me, sender }, raw)).collect())
    }

    /// Messages since `since` with a file that is not here, newest first; not those to be
    /// seen once.
    pub fn files_missing(&self, since: i64) -> Result<Vec<MsgKey>> {
        type Row = (String, String, bool, Option<String>);
        let kinds = [IMAGE, VIDEO, AUDIO, DOCUMENT, STICKER].map(|kind| messages::body.like(kind));
        let [image, video, audio, document, sticker] = kinds;
        let rows: Vec<Row> = messages::table
            .filter(messages::raw.is_not_null())
            .filter(messages::revoked.eq(false))
            .filter(messages::media_path.is_null())
            .filter(image.or(video).or(audio).or(document).or(sticker))
            .filter(messages::ts.ge(since))
            .filter(messages::body.not_like(VIEW_ONCE))
            .order(messages::ts.desc())
            .select((messages::chat, messages::id, messages::from_me, messages::sender))
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(|(chat, id, from_me, sender)| MsgKey { chat, id, from_me, sender }).collect())
    }

    pub fn set_message_flag(&self, chat: &str, id: &str, flag: MessageFlag, value: i64) -> Result<()> {
        let db = &mut *self.db();
        let message = diesel::update(messages::table.find((chat, id)));
        let on = value != 0;
        match flag {
            MessageFlag::Starred => message.set(messages::starred.eq(on)).execute(db),
            MessageFlag::Pinned => message.set(messages::pinned.eq(on)).execute(db),
            MessageFlag::Revoked => message.set(messages::revoked.eq(on)).execute(db),
            MessageFlag::Status => message.set(messages::status.eq(value as i32)).execute(db),
        }?;
        Ok(())
    }

    /// Raises the receipt status monotonically (sent → delivered → read →
    /// played). Returns `true` if it changed.
    pub fn raise_status(&self, chat: &str, id: &str, status: MessageStatus) -> Result<bool> {
        let n = diesel::update(messages::table.find((chat, id)))
            .filter(messages::status.lt(status as i32))
            .filter(messages::status.ne(MessageStatus::Failed as i32))
            .set(messages::status.eq(status as i32))
            .execute(&mut *self.db())?;
        Ok(n > 0)
    }

    /// What was still being sent when the app ended has failed. (Without its original:
    /// that is kept once it is sent.)
    pub fn fail_unsent(&self) -> Result<()> {
        diesel::update(messages::table)
            .filter(messages::from_me.eq(true))
            .filter(messages::status.eq(MessageStatus::Pending as i32))
            .filter(messages::raw.is_null())
            .filter(messages::body.not_like("{\"content\":{\"Info\":%"))
            .filter(messages::body.not_like("{\"content\":{\"Call\":%"))
            .set(messages::status.eq(MessageStatus::Failed as i32))
            .execute(&mut *self.db())?;
        Ok(())
    }

    /// The same for the messages of ours before `id`, except calls and those
    /// not sent (yet). Returns which changed.
    pub fn raise_status_before(&self, chat: &str, id: &str, status: MessageStatus) -> Result<Vec<String>> {
        self.write(|db| {
            let ts: Option<i64> = messages::table.find((chat, id)).select(messages::ts).first(db).optional()?;
            let Some(ts) = ts else { return Ok(Vec::new()) };
            let earlier: Vec<String> = messages::table
                .filter(messages::chat.eq(chat))
                .filter(messages::from_me.eq(true))
                .filter(messages::ts.lt(ts))
                .filter(messages::status.ge(MessageStatus::Sent as i32))
                .filter(messages::status.lt(status as i32))
                .filter(messages::body.not_like("{\"content\":{\"Info\":%"))
                .filter(messages::body.not_like("{\"content\":{\"Call\":%"))
                .select(messages::id)
                .load(db)?;
            for id in &earlier {
                diesel::update(messages::table.find((chat, id))).set(messages::status.eq(status as i32)).execute(db)?;
            }
            Ok(earlier)
        })
    }

    /// How far a message of ours got, by the receipts for it.
    pub fn status_by_receipts(&self, chat: &str, id: &str) -> Result<Option<MessageStatus>> {
        Ok(self
            .receipts(chat, id)?
            .iter()
            .map(|r| match r {
                r if r.played > 0 => MessageStatus::Played,
                r if r.read > 0 => MessageStatus::Read,
                _ => MessageStatus::Delivered,
            })
            .max())
    }

    pub fn set_media_path(&self, chat: &str, id: &str, path: &str) -> Result<()> {
        diesel::update(messages::table.find((chat, id)))
            .set(messages::media_path.eq(path))
            .execute(&mut *self.db())?;
        Ok(())
    }

    pub fn delete_message(&self, chat: &str, id: &str) -> Result<()> {
        self.write(|db| {
            diesel::delete(messages::table.find((chat, id))).execute(db)?;
            diesel::delete(reactions::table.filter(reactions::chat.eq(chat)).filter(reactions::id.eq(id))).execute(db)?;
            diesel::delete(receipts::table.filter(receipts::chat.eq(chat)).filter(receipts::id.eq(id))).execute(db)?;
            diesel::delete(notes::table.find(pin_note(chat, id, 0, 0).0)).execute(db)?;
            Ok(())
        })
    }

    /// The message with this id, in whichever chat it is, and those whose id is
    /// this one, a colon and something more.
    pub fn messages_with_id(&self, id: &str) -> Result<Vec<MsgKey>> {
        let rows: Vec<(String, String, bool, Option<String>)> = messages::table
            .filter(messages::id.eq(id).or(messages::id.gt(format!("{id}:")).and(messages::id.lt(format!("{id};")))))
            .order(messages::id)
            .select((messages::chat, messages::id, messages::from_me, messages::sender))
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(|(chat, id, from_me, sender)| MsgKey { chat, id, from_me, sender }).collect())
    }

    /// The message is to disappear `after` seconds from when its time starts
    /// ([`Store::start_expiry`]).
    pub fn set_expiry(&self, chat: &str, id: &str, after: u32) -> Result<()> {
        diesel::update(messages::table.find((chat, id)))
            .set(messages::expires_after.eq(i64::from(after)))
            .execute(&mut *self.db())?;
        Ok(())
    }

    /// From `now` on (Unix seconds), the time of these messages of a chat runs,
    /// if they are to disappear and it does not run yet.
    pub fn start_expiry(&self, chat: &str, ids: &[String], now: i64) -> Result<()> {
        self.write(|db| {
            for some in ids.chunks(500) {
                diesel::update(messages::table.filter(messages::chat.eq(chat)).filter(messages::id.eq_any(some)))
                    .filter(messages::expires_after.gt(0))
                    .filter(messages::expires_at.eq(0))
                    .set(messages::expires_at.eq(messages::expires_after + now))
                    .execute(db)?;
            }
            Ok(())
        })
    }

    /// The messages whose time is over at `now`, with their files.
    pub fn expired(&self, now: i64) -> Result<Vec<(MsgKey, Option<String>)>> {
        messages::table
            .filter(messages::expires_at.gt(0))
            .filter(messages::expires_at.le(now))
            .select((messages::chat, messages::id, messages::from_me, messages::sender, messages::media_path))
            .load_iter::<(String, String, bool, Option<String>, Option<String>), _>(&mut *self.rdb())?
            .map(|row| row.map(|(chat, id, from_me, sender, path)| (MsgKey { chat, id, from_me, sender }, path)).map_err(Error::from))
            .collect()
    }

    /// When the next message disappears (Unix seconds).
    pub fn next_expiry(&self) -> Result<Option<i64>> {
        Ok(messages::table
            .filter(messages::expires_at.gt(0))
            .select(diesel::dsl::min(messages::expires_at))
            .first(&mut *self.rdb())?)
    }

    /// The chat's preview becomes that of its newest message, after others were
    /// deleted.
    pub fn refresh_preview(&self, chat: &str) -> Result<()> {
        let Some(m) = self.newest_that_counts(chat)? else {
            self.clear_preview(chat)?;
            // Only quiet lines in it.
            if !self.messages(chat, 1, None)?.is_empty() {
                diesel::update(chats::table.find(chat)).set(chats::last_ts.eq(0)).execute(&mut *self.db())?;
            }
            return Ok(());
        };
        let last = m.timestamp;
        self.bump_chat_with(&ChatMessage { timestamp: i64::MAX, ..m }, 0)?;
        diesel::update(chats::table.find(chat)).set(chats::last_ts.eq(last)).execute(&mut *self.db())?;
        Ok(())
    }

    /// The chat's newest message for the chat list: not one of [`InfoKind::QUIET`].
    fn newest_that_counts(&self, chat: &str) -> Result<Option<ChatMessage>> {
        let mut query = messages::table.filter(messages::chat.eq(chat)).select(MessageRow::as_select()).into_boxed();
        for kind in crate::info::InfoKind::QUIET {
            let kind = serde_json::to_string(&kind).unwrap_or_default();
            query = query.filter(messages::body.not_like(format!("{{\"content\":{{\"Info\":{{\"kind\":{kind}%")));
        }
        let row = query.order((messages::ts.desc(), rowid().desc())).first(&mut *self.rdb()).optional()?;
        Ok(row.map(|m: MessageRow| self.decorate(m.into())))
    }

    fn clear_preview(&self, chat: &str) -> Result<()> {
        diesel::update(chats::table.find(chat))
            .set((chats::preview.eq(""), chats::preview_sender.eq(None::<String>)))
            .execute(&mut *self.db())?;
        Ok(())
    }

    // ------------------------------------------------------------------- notes

    /// What the backend keeps for itself under `key`.
    pub fn note(&self, key: &str) -> Option<String> {
        notes::table.find(key).select(notes::value).first(&mut *self.rdb()).ok()
    }

    pub fn set_note(&self, key: &str, value: &str) -> Result<()> {
        diesel::replace_into(notes::table).values((notes::key.eq(key), notes::value.eq(value))).execute(&mut *self.db())?;
        Ok(())
    }

    /// Many notes at once.
    pub fn set_notes(&self, all: &[(String, String)]) -> Result<()> {
        self.write(|db| {
            for (key, value) in all {
                diesel::replace_into(notes::table).values((notes::key.eq(key), notes::value.eq(value))).execute(db)?;
            }
            Ok(())
        })
    }

    pub fn forget_note(&self, key: &str) -> Result<()> {
        diesel::delete(notes::table.find(key)).execute(&mut *self.db())?;
        Ok(())
    }

    /// Someone got, read or played a message of ours: when, or 0 where that
    /// is not said. What was known stays.
    pub fn note_receipt(&self, chat: &str, id: &str, r: &Receipt) -> Result<()> {
        self.write(|db| {
            let known: Option<(i64, i64, i64)> = receipts::table
                .find((chat, id, &r.who))
                .select((receipts::delivered, receipts::read, receipts::played))
                .first(db)
                .optional()?;
            let known = known.unwrap_or_default();
            let first = |known: i64, new: i64| if known > 0 { known } else { new };
            diesel::replace_into(receipts::table)
                .values((
                    receipts::chat.eq(chat),
                    receipts::id.eq(id),
                    receipts::who.eq(&r.who),
                    receipts::delivered.eq(first(known.0, r.delivered)),
                    receipts::read.eq(first(known.1, r.read)),
                    receipts::played.eq(first(known.2, r.played)),
                ))
                .execute(db)?;
            Ok(())
        })
    }

    /// Who got and read a message of ours, whoever did last first.
    pub fn receipts(&self, chat: &str, id: &str) -> Result<Vec<Receipt>> {
        let rows: Vec<(String, i64, i64, i64)> = receipts::table
            .filter(receipts::chat.eq(chat))
            .filter(receipts::id.eq(id))
            .select((receipts::who, receipts::delivered, receipts::read, receipts::played))
            .load(&mut *self.rdb())?;
        let mut list: Vec<Receipt> =
            rows.into_iter().map(|(who, delivered, read, played)| Receipt { who, delivered, read, played }).collect();
        list.sort_by_key(|r| std::cmp::Reverse(r.played.max(r.read).max(r.delivered)));
        Ok(list)
    }

    /// The members of `group`, as last fetched.
    pub fn members_of(&self, group: &str) -> Result<Vec<String>> {
        Ok(group_members::table.filter(group_members::grp.eq(group)).select(group_members::member).load(&mut *self.rdb())?)
    }

    /// A message was edited or deleted: the chat's preview follows if it is
    /// the one shown there. Returns whether it was.
    pub fn preview_edited(&self, chat: &str, id: &str) -> Result<bool> {
        if self.newest_that_counts(chat)?.is_none_or(|m| m.key.id != id) {
            return Ok(false);
        }
        let Some(m) = self.message(chat, id)? else { return Ok(false) };
        self.bump_chat_with(&m, 0)?;
        Ok(true)
    }

    pub fn set_reaction(&self, chat: &str, id: &str, sender: &str, emoji: &str) -> Result<()> {
        let db = &mut *self.db();
        if emoji.is_empty() {
            diesel::delete(reactions::table.find((chat, id, sender))).execute(db)?;
        } else {
            // An update, not a replacement: a changed reaction keeps its place.
            diesel::insert_into(reactions::table)
                .values((
                    reactions::chat.eq(chat),
                    reactions::id.eq(id),
                    reactions::sender.eq(sender),
                    reactions::emoji.eq(emoji),
                ))
                .on_conflict((reactions::chat, reactions::id, reactions::sender))
                .do_update()
                .set(reactions::emoji.eq(emoji))
                .execute(db)?;
        }
        Ok(())
    }

    pub fn set_poll_vote(&self, chat: &str, id: &str, voter: &str, options: &[String]) -> Result<()> {
        let json = serde_json::to_string(options).unwrap_or_else(|_| "[]".into());
        diesel::insert_into(poll_votes::table)
            .values((
                poll_votes::chat.eq(chat),
                poll_votes::id.eq(id),
                poll_votes::voter.eq(voter),
                poll_votes::options.eq(&json),
            ))
            .on_conflict((poll_votes::chat, poll_votes::id, poll_votes::voter))
            .do_update()
            .set(poll_votes::options.eq(&json))
            .execute(&mut *self.db())?;
        Ok(())
    }

    /// A message as it was before it was changed, with its original.
    pub fn restore_message(&self, m: &ChatMessage, raw: Option<&[u8]>) -> Result<()> {
        let body = Body { content: m.content.clone(), quoted: m.quoted.clone(), forwarded: m.forwarded, styles: m.styles.clone() };
        diesel::update(messages::table.find((&m.key.chat, &m.key.id)))
            .set((messages::body.eq(body.to_stored()?), messages::raw.eq(raw), messages::edited.eq(m.edited), messages::revoked.eq(m.revoked)))
            .execute(&mut *self.db())?;
        Ok(())
    }

    /// Keeps the original of a message that was stored without it: ours, before
    /// it was sent.
    pub fn set_raw_message(&self, chat: &str, id: &str, raw: Option<&[u8]>) -> Result<()> {
        diesel::update(messages::table.find((chat, id))).set(messages::raw.eq(raw)).execute(&mut *self.db())?;
        Ok(())
    }

    pub fn raw_message(&self, chat: &str, id: &str) -> Result<Option<Vec<u8>>> {
        let raw: Option<Option<Vec<u8>>> =
            messages::table.find((chat, id)).select(messages::raw).first(&mut *self.rdb()).optional()?;
        Ok(raw.flatten())
    }

    pub fn message(&self, chat: &str, id: &str) -> Result<Option<ChatMessage>> {
        let row = messages::table
            .find((chat, id))
            .select(MessageRow::as_select())
            .first(&mut *self.rdb())
            .optional()?;
        Ok(row.map(|m| self.decorate(m.into())))
    }

    /// The first `limit` messages from `from` (Unix seconds, inclusive) on, oldest first.
    pub fn messages_after(&self, chat: &str, limit: u32, from: i64) -> Result<Vec<ChatMessage>> {
        let rows = messages::table
            .filter(messages::chat.eq(chat))
            .filter(messages::ts.ge(from))
            .order((messages::ts, rowid()))
            .limit(limit.into())
            .select(MessageRow::as_select())
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(|m| self.decorate(m.into())).collect())
    }

    /// Latest `limit` messages older than `before` (Unix seconds), oldest first.
    pub fn messages(&self, chat: &str, limit: u32, before: Option<i64>) -> Result<Vec<ChatMessage>> {
        let mut rows = messages::table
            .filter(messages::chat.eq(chat))
            .filter(messages::ts.lt(before.unwrap_or(i64::MAX)))
            // Those of the same second as they came.
            .order((messages::ts.desc(), rowid().desc()))
            .limit(limit.into())
            .select(MessageRow::as_select())
            .load(&mut *self.rdb())?;
        rows.reverse();
        Ok(rows.into_iter().map(|m| self.decorate(m.into())).collect())
    }

    /// Every photo message of `chat` (not revoked), oldest first, for
    /// browsing in the image viewer. Reactions are not attached.
    pub fn images(&self, chat: &str) -> Result<Vec<ChatMessage>> {
        let rows = messages::table
            .filter(messages::chat.eq(chat))
            .filter(messages::revoked.eq(false))
            .filter(messages::body.like(IMAGE))
            .order(messages::ts)
            .select(MessageRow::as_select())
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// What was sent in `chat` (not view-once, not revoked), newest first: at most `limit`
    /// messages after the first `skip`, and how many there are.
    pub fn shared(&self, chat: &str, what: Shared, skip: u32, limit: u32) -> Result<(Vec<ChatMessage>, u32)> {
        let kinds = match what {
            Shared::Media => messages::body.like(IMAGE).or(messages::body.like(VIDEO)),
            Shared::Audio => messages::body.like(AUDIO).or(messages::body.like(AUDIO)),
            Shared::Files => messages::body.like(DOCUMENT).or(messages::body.like(DOCUMENT)),
            Shared::Links => messages::body.like("%\"Text\":{%://%").or(messages::body.like("%\"Text\":{%www.%")),
        };
        let sent = messages::table
            .filter(messages::chat.eq(chat))
            .filter(messages::revoked.eq(false))
            .filter(kinds)
            .filter(messages::body.not_like(VIEW_ONCE));
        let db = &mut *self.rdb();
        let total: i64 = sent.count().get_result(db)?;
        let rows = sent.order(messages::ts.desc()).limit(limit.into()).offset(skip.into()).select(MessageRow::as_select()).load(db)?;
        Ok((rows.into_iter().map(Into::into).collect(), total as u32))
    }

    // ------------------------------------------------------------ stickers

    /// Records a sticker's download data. A newer reference (another upload of
    /// the same file) replaces an older one as a whole; flags stay as they are.
    pub fn upsert_sticker(&self, r: &StickerRef, animated: bool, emojis: &[String]) -> Result<()> {
        self.write(|db| upsert_sticker(db, r, animated, emojis))
    }

    /// The download data of a sticker.
    pub fn sticker_ref(&self, hash: &str) -> Result<Option<StickerRef>> {
        let row = stickers::table.find(hash).select(StickerData::as_select()).first(&mut *self.rdb()).optional()?;
        Ok(row.map(|s| StickerRef {
            hash: s.hash,
            direct_path: s.direct_path,
            media_key: s.media_key,
            enc_sha: s.enc_sha,
            mime: s.mime,
            width: s.width as u32,
            height: s.height as u32,
            file_length: s.file_length as u64,
            lottie: s.lottie,
        }))
    }

    pub fn set_sticker_favourite(&self, hash: &str, favourite: bool, ts: i64) -> Result<()> {
        diesel::update(stickers::table.find(hash))
            .set((stickers::favourite.eq(favourite), stickers::favourite_ts.eq(ts)))
            .execute(&mut *self.db())?;
        Ok(())
    }

    /// Marks a sticker as sent at `ts` (only ever later), or with 0 drops it from the recents.
    pub fn set_sticker_recent(&self, hash: &str, ts: i64) -> Result<()> {
        diesel::update(stickers::table.find(hash))
            .filter(stickers::recent_ts.lt(if ts == 0 { i64::MAX } else { ts }))
            .set(stickers::recent_ts.eq(ts))
            .execute(&mut *self.db())?;
        Ok(())
    }

    pub fn set_sticker_path(&self, hash: &str, path: &str) -> Result<()> {
        diesel::update(stickers::table.find(hash)).set(stickers::path.eq(path)).execute(&mut *self.db())?;
        Ok(())
    }

    pub fn sticker(&self, hash: &str) -> Result<Option<Sticker>> {
        let row = stickers::table.find(hash).select(StickerRow::as_select()).first(&mut *self.rdb()).optional()?;
        Ok(row.map(Into::into))
    }

    /// Our stickers (sent lately, or favourites) with the file the app has of each.
    pub fn own_stickers(&self) -> Result<Vec<Sticker>> {
        let rows = stickers::table
            .filter(stickers::recent_ts.gt(0).or(stickers::favourite.eq(true)))
            .filter(stickers::lottie.eq(false))
            .order((stickers::recent_ts.desc(), stickers::favourite_ts.desc()))
            .select(StickerRow::as_select())
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// Downloaded stickers whose pack is not known: hash and file.
    pub fn stickers_without_pack(&self) -> Result<Vec<(String, String)>> {
        Ok(stickers::table
            .filter(stickers::pack.is_null())
            .filter(stickers::path.is_not_null())
            .select((stickers::hash, stickers::path.assume_not_null()))
            .load(&mut *self.rdb())?)
    }

    /// Notes the pack a sticker's file names, unless its pack is known.
    pub fn set_sticker_pack(&self, hash: &str, pack: &StickerPackOf) -> Result<()> {
        self.write(|db| {
            let sticker = stickers::table.find(hash).filter(stickers::pack.is_null());
            if diesel::update(sticker).set(stickers::pack.eq(&pack.id)).execute(db)? > 0 {
                diesel::insert_or_ignore_into(sticker_packs::table)
                    .values((
                        sticker_packs::id.eq(&pack.id),
                        sticker_packs::name.eq(&pack.name),
                        sticker_packs::publisher.eq(&pack.publisher),
                    ))
                    .execute(db)?;
            }
            Ok(())
        })
    }

    /// Stickers we sent and the app has the file of, most recent first.
    pub fn recent_stickers(&self, limit: u32) -> Result<Vec<Sticker>> {
        let rows = stickers::table
            .filter(stickers::recent_ts.gt(0))
            .filter(stickers::path.is_not_null())
            .filter(stickers::lottie.eq(false))
            .order(stickers::recent_ts.desc())
            .limit(limit.into())
            .select(StickerRow::as_select())
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// Favourites the app has the file of, the latest first.
    pub fn favourite_stickers(&self) -> Result<Vec<Sticker>> {
        let rows = stickers::table
            .filter(stickers::favourite.eq(true))
            .filter(stickers::path.is_not_null())
            .filter(stickers::lottie.eq(false))
            .order(stickers::favourite_ts.desc())
            .select(StickerRow::as_select())
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// A pack's stickers: all of an installed one, of another those the app has
    /// the file of.
    pub fn pack_stickers(&self, pack: &str) -> Result<Vec<Sticker>> {
        let rows = stickers::table
            .inner_join(sticker_packs::table.on(sticker_packs::id.nullable().eq(stickers::pack)))
            .filter(stickers::pack.eq(pack))
            .filter(stickers::path.is_not_null().or(sticker_packs::installed.gt(0)))
            .filter(stickers::lottie.eq(false))
            .order((stickers::pack_pos, stickers::recent_ts.desc(), stickers::hash))
            .select(StickerRow::as_select())
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// Stores an installed pack with its stickers (replacing an earlier copy).
    pub fn save_sticker_pack(&self, pack: &StickerPackInfo, stickers: &[(StickerRef, Vec<String>)]) -> Result<()> {
        self.write(|db| {
            diesel::replace_into(sticker_packs::table)
                .values((
                    sticker_packs::id.eq(&pack.id),
                    sticker_packs::name.eq(&pack.name),
                    sticker_packs::publisher.eq(&pack.publisher),
                    sticker_packs::description.eq(&pack.description),
                    sticker_packs::animated.eq(pack.animated),
                    sticker_packs::tray.eq(&pack.tray),
                    sticker_packs::installed.eq(unix_now()),
                ))
                .execute(db)?;
            for (pos, (r, emojis)) in stickers.iter().enumerate() {
                upsert_sticker(db, r, pack.animated, emojis)?;
                diesel::update(stickers::table.find(&r.hash))
                    .set((stickers::pack.eq(&pack.id), stickers::pack_pos.eq(pos as i32)))
                    .execute(db)?;
            }
            Ok(())
        })
    }

    /// Installed packs, in the order they were added.
    pub fn sticker_packs(&self) -> Result<Vec<StickerPackInfo>> {
        Ok(self.sticker_groups()?.into_iter().filter(|p| p.installed).collect())
    }

    /// The packs the stickers are grouped in: the installed ones, then, by
    /// name, those our own stickers come from (see [`crate::sticker_file`]).
    pub fn sticker_groups(&self) -> Result<Vec<StickerPackInfo>> {
        type Row = (String, String, String, Option<String>, bool, Option<Vec<u8>>, i64);
        let ours = stickers::table
            .filter(stickers::pack.eq(sticker_packs::id.nullable()))
            .filter(stickers::path.is_not_null())
            .filter(stickers::lottie.eq(false))
            .filter(stickers::recent_ts.gt(0).or(stickers::favourite.eq(true)));
        let rows: Vec<Row> = sticker_packs::table
            .filter(sticker_packs::installed.gt(0).or(diesel::dsl::exists(ours)))
            .order((sticker_packs::installed.eq(0), sticker_packs::installed, sticker_packs::name))
            .select((
                sticker_packs::id,
                sticker_packs::name,
                sticker_packs::publisher,
                sticker_packs::description,
                sticker_packs::animated,
                sticker_packs::tray,
                sticker_packs::installed,
            ))
            .load(&mut *self.rdb())?;
        Ok(rows
            .into_iter()
            .map(|(id, name, publisher, description, animated, tray, installed)| StickerPackInfo {
                id,
                name,
                publisher,
                description,
                animated,
                tray: tray.unwrap_or_default(),
                tray_id: None,
                installed: installed > 0,
            })
            .collect())
    }

    /// Removes an installed pack; its stickers stay known while favourite or
    /// recent, but are not grouped any more.
    pub fn remove_sticker_pack(&self, id: &str) -> Result<()> {
        self.write(|db| {
            diesel::delete(sticker_packs::table.find(id)).execute(db)?;
            let of_pack = stickers::table.filter(stickers::pack.eq(id));
            diesel::delete(of_pack.filter(stickers::favourite.eq(false)).filter(stickers::recent_ts.eq(0))).execute(db)?;
            Ok(())
        })
    }

    // ----------------------------------------------------------- group members

    /// Replaces the stored member list of `group`.
    pub fn set_group_members(&self, group: &str, members: &[String]) -> Result<()> {
        self.write(|db| {
            diesel::delete(group_members::table.filter(group_members::grp.eq(group))).execute(db)?;
            for m in members {
                diesel::insert_or_ignore_into(group_members::table)
                    .values((group_members::grp.eq(group), group_members::member.eq(bare(m))))
                    .execute(db)?;
            }
            Ok(())
        })
    }

    /// The groups `jid` is a member of, under either of its addresses (as far
    /// as member lists are known).
    pub fn member_of(&self, jid: &str) -> Result<HashSet<String>> {
        let jid = bare(jid);
        let alias = self.alias_of(&jid).unwrap_or_default();
        let groups: Vec<String> = group_members::table
            .filter(group_members::member.eq_any([&jid, &alias]))
            .select(group_members::grp)
            .load(&mut *self.rdb())?;
        Ok(groups.into_iter().collect())
    }

    /// The groups whose member list is known.
    pub fn groups_with_members(&self) -> Result<HashSet<String>> {
        let groups: Vec<String> =
            group_members::table.select(group_members::grp).distinct().load(&mut *self.rdb())?;
        Ok(groups.into_iter().collect())
    }

    /// Groups (known chats) that `jid` is a member of, under either of its
    /// addresses, sorted by name.
    pub fn groups_in_common(&self, jid: &str) -> Result<Vec<ChatSummary>> {
        let groups = self.member_of(jid)?;
        let mut chats: Vec<ChatSummary> = groups.iter().filter_map(|g| self.chat(g).ok().flatten()).collect();
        chats.sort_by_key(|c| c.name.to_lowercase());
        Ok(chats)
    }

    /// How many members `group` has, as last fetched.
    pub fn group_member_count(&self, group: &str) -> u32 {
        let n: i64 = group_members::table
            .filter(group_members::grp.eq(group))
            .count()
            .get_result(&mut *self.rdb())
            .unwrap_or(0);
        n as u32
    }

    // ---------------------------------------------------- across all the chats

    pub fn starred(&self) -> Result<Vec<ChatMessage>> {
        let rows = messages::table
            .filter(messages::starred.eq(true))
            .order(messages::ts.desc())
            .select(MessageRow::as_select())
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(|m| self.decorate(m.into())).collect())
    }

    /// The newest `limit` messages with `query` in their text (or caption, file
    /// name, …), in all chats or only in `chat`. Upper and lower case are the
    /// same. With each message comes the text it was found in.
    pub fn search(&self, query: &str, chat: Option<&str>, limit: usize) -> Result<Vec<(ChatMessage, String)>> {
        /// Read at once; between two of these, others get at the database.
        const BATCH: i64 = 500;
        let query = query.trim().to_lowercase();
        let mut found = Vec::new();
        if query.is_empty() {
            return Ok(found);
        }
        let pattern = like_pattern(&query);
        for offset in (0..).step_by(BATCH as usize) {
            let mut select = messages::table
                .filter(messages::body.like(&pattern).escape('\\'))
                .filter(messages::revoked.eq(false))
                .filter(messages::chat.ne(service().status_chat()))
                .order((messages::ts.desc(), messages::id))
                .limit(BATCH)
                .offset(offset)
                .select(MessageRow::as_select())
                .into_boxed();
            if let Some(chat) = chat {
                select = select.filter(messages::chat.eq(chat));
            }
            let rows = select.load(&mut *self.rdb())?;
            let last = (rows.len() as i64) < BATCH;
            // The stored body holds more than the text (a quote, field names).
            for m in rows.into_iter().map(ChatMessage::from) {
                let text = m.content.searchable().into_iter().find(|t| t.to_lowercase().contains(&query)).map(str::to_string);
                if let Some(text) = text {
                    found.push((m, text));
                    if found.len() == limit {
                        return Ok(found);
                    }
                }
            }
            if last {
                break;
            }
        }
        Ok(found)
    }

    // ------------------------------------------------------------ pinned messages

    /// Pins a message in its chat since `at` until `until` (Unix seconds; 0: for ever). No
    /// more than [`MOST_PINS`] are: returns those that had to go, the oldest pins.
    pub fn pin_message(&self, chat: &str, id: &str, at: i64, until: i64) -> Result<Vec<MsgKey>> {
        self.write(|db| {
            let message = messages::table.find((chat, id)).filter(messages::revoked.eq(false));
            if diesel::update(message).set(messages::pinned.eq(true)).execute(db)? > 0 {
                let (key, value) = pin_note(chat, id, at, until);
                diesel::replace_into(notes::table).values((notes::key.eq(key), notes::value.eq(value))).execute(db)?;
            }
            Ok(())
        })?;
        let over: Vec<MsgKey> = self.pinned_messages(chat)?.into_iter().skip(MOST_PINS).map(|m| m.key).collect();
        for key in &over {
            self.unpin_message(&key.chat, &key.id)?;
        }
        Ok(over)
    }

    /// Whether it was pinned.
    pub fn unpin_message(&self, chat: &str, id: &str) -> Result<bool> {
        self.write(|db| {
            diesel::delete(notes::table.find(pin_note(chat, id, 0, 0).0)).execute(db)?;
            let message = messages::table.find((chat, id)).filter(messages::pinned.eq(true));
            Ok(diesel::update(message).set(messages::pinned.eq(false)).execute(db)? > 0)
        })
    }

    /// The pinned messages of a chat, the last pinned one first.
    pub fn pinned_messages(&self, chat: &str) -> Result<Vec<ChatMessage>> {
        let rows = messages::table
            .filter(messages::chat.eq(chat))
            .filter(messages::pinned.eq(true))
            .filter(messages::revoked.eq(false))
            .select(MessageRow::as_select())
            .load(&mut *self.rdb())?;
        let mut pinned: Vec<(i64, ChatMessage)> = rows
            .into_iter()
            .map(ChatMessage::from)
            .map(|m| (self.pin_times(&m.key).map_or(m.timestamp, |(at, _)| at), m))
            .collect();
        pinned.sort_by_key(|(at, m)| std::cmp::Reverse((*at, m.timestamp)));
        Ok(pinned.into_iter().map(|(_, m)| m).collect())
    }

    /// Since when and until when a message is pinned.
    fn pin_times(&self, key: &MsgKey) -> Option<(i64, i64)> {
        let note = self.note(&pin_note(&key.chat, &key.id, 0, 0).0)?;
        let (at, until) = note.split_once(' ')?;
        Some((at.parse().ok()?, until.parse().ok()?))
    }

    /// Unpins what was pinned until `now` only; returns the messages.
    pub fn end_pins(&self, now: i64) -> Result<Vec<MsgKey>> {
        let pinned: Vec<(String, String, bool, Option<String>)> = messages::table
            .filter(messages::pinned.eq(true))
            .select((messages::chat, messages::id, messages::from_me, messages::sender))
            .load(&mut *self.rdb())?;
        let mut over = Vec::new();
        for (chat, id, from_me, sender) in pinned {
            let key = MsgKey { chat, id, from_me, sender };
            if self.pin_times(&key).is_some_and(|(_, until)| until > 0 && until <= now) {
                self.unpin_message(&key.chat, &key.id)?;
                over.push(key);
            }
        }
        Ok(over)
    }

    /// Status updates of the last 24 hours, newest first.
    pub fn statuses(&self, now: i64) -> Result<Vec<ChatMessage>> {
        let rows = messages::table
            .filter(messages::chat.eq(service().status_chat()))
            .filter(messages::ts.gt(now - 86_400))
            .filter(messages::revoked.eq(false))
            .order(messages::ts.desc())
            .select(MessageRow::as_select())
            .load(&mut *self.rdb())?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// [`Store::statuses`] by person: ours first, then whoever posted last.
    pub fn statuses_by_person(&self, now: i64) -> Result<Vec<PersonStatuses>> {
        let mut people: Vec<PersonStatuses> = Vec::new();
        for m in self.statuses(now)? {
            let from_me = m.key.from_me;
            // The same person may have posted as phone number and as LID.
            let who = bare(m.key.sender.as_deref().unwrap_or_default());
            let who = self.alias_of(&who).filter(|a| service().is_main(a)).unwrap_or(who);
            match people.iter_mut().find(|p| p.from_me == from_me && (from_me || p.who == who)) {
                Some(p) => p.updates.push(m),
                None => people.push(PersonStatuses { who, from_me, updates: vec![m] }),
            }
        }
        for p in &mut people {
            p.updates.reverse();
        }
        people.sort_by_key(|p| !p.from_me);
        Ok(people)
    }

    /// Adds the reactions and poll votes, which are kept in their own tables.
    fn decorate(&self, mut m: ChatMessage) -> ChatMessage {
        let db = &mut *self.rdb();
        let reacted: Vec<(String, String)> = reactions::table
            .filter(reactions::chat.eq(&m.key.chat))
            .filter(reactions::id.eq(&m.key.id))
            .select((reactions::sender, reactions::emoji))
            .load(db)
            .unwrap_or_default();
        m.reactions = reacted.into_iter().map(|(sender, emoji)| Reaction { sender, emoji }).collect();
        if let Content::Poll { options, .. } = &m.content {
            let mut tally: Vec<PollTally> =
                options.iter().map(|o| PollTally { option: o.clone(), voters: vec![] }).collect();
            let votes: Vec<(String, String)> = poll_votes::table
                .filter(poll_votes::chat.eq(&m.key.chat))
                .filter(poll_votes::id.eq(&m.key.id))
                .select((poll_votes::voter, poll_votes::options))
                .load(db)
                .unwrap_or_default();
            for (voter, json) in votes {
                let chosen: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
                for t in tally.iter_mut().filter(|t| chosen.contains(&t.option)) {
                    t.voters.push(voter.clone());
                }
            }
            m.poll_tally = tally;
        }
        m
    }
}

// --------------------------------------------------------------- shared queries

/// The order in which rows were added.
fn rowid() -> diesel::expression::SqlLiteral<diesel::sql_types::BigInt> {
    diesel::dsl::sql("rowid")
}

/// Patterns for a message's kind in its JSON body ([`Body`]).
const IMAGE: &str = "%\"Image\":{%";
const VIDEO: &str = "%\"Video\":{%";
const AUDIO: &str = "%\"Audio\":{%";
const DOCUMENT: &str = "%\"Document\":{%";
const STICKER: &str = "%\"Sticker\":{%";
const VIEW_ONCE: &str = "%\"view_once\":true%";

/// Messages of `chat` from others, newer than `ts`.
#[diesel::dsl::auto_type(no_type_alias)]
fn incoming_after<'a>(chat: &'a str, ts: i64) -> _ {
    messages::table
        .filter(messages::chat.eq(chat))
        .filter(messages::from_me.eq(false))
        .filter(messages::revoked.eq(false))
        // Not system messages (`Content::Info`) or calls: never unread, no receipts.
        .filter(messages::body.not_like("{\"content\":{\"Info\":%"))
        .filter(messages::body.not_like("{\"content\":{\"Call\":%"))
        .filter(messages::ts.gt(ts))
}

fn upsert_call(db: &mut SqliteConnection, c: &CallRecord) -> Result<()> {
    let mut call = CallRow {
        id: c.id.clone(),
        peer: c.peer.clone(),
        from_me: c.from_me,
        video: c.video,
        grp: c.group,
        result: c.result.as_str().into(),
        ts: c.timestamp,
        duration: c.duration,
    };
    let known = calls::table.find(&c.id).select(CallRow::as_select()).first(db).optional()?;
    if let Some(known) = known {
        if call.peer.is_empty() {
            call.peer = known.peer;
        }
        if c.result == CallResult::Ringing {
            call.result = known.result;
        }
        if known.ts != 0 {
            call.ts = call.ts.min(known.ts);
        }
        call.from_me = known.from_me;
        call.video |= known.video;
        call.grp |= known.grp;
        call.duration = call.duration.max(known.duration);
    }
    diesel::replace_into(calls::table).values(&call).execute(db)?;
    write_call_line(db, &call)
}

/// So many messages can be pinned in a chat, in all services.
pub const MOST_PINS: usize = 3;

/// The note (key and value) that says since when and until when a message is pinned: see
/// [`Store::pin_message`]. For histories, which bring many at once.
pub fn pin_note(chat: &str, id: &str, at: i64, until: i64) -> (String, String) {
    (format!("pin {chat} {id}"), format!("{at} {until}"))
}

/// The id of the message that shows a call in its chat.
pub fn call_line_id(call: &str) -> String {
    format!("{}-call-{call}", crate::service::get().id())
}

/// The call's line in its chat ([`call_line_id`]), written or brought up
/// to date; a new one becomes the chat's latest line if it is. Only for chats
/// the app has (a call log can name people never written with).
fn write_call_line(db: &mut SqliteConnection, c: &CallRow) -> Result<()> {
    if c.peer.is_empty() || chats::table.find(&c.peer).count().get_result::<i64>(db)? == 0 {
        return Ok(());
    }
    let id = call_line_id(&c.id);
    let result = CallResult::parse(&c.result);
    let body = Body { content: Content::Call { video: c.video, result, duration: c.duration }, quoted: None, forwarded: false, styles: vec![] }
        .to_stored()?;
    let updated = diesel::update(messages::table.find((&c.peer, &id)))
        .set((messages::body.eq(&body), messages::ts.eq(c.ts), messages::from_me.eq(c.from_me)))
        .execute(db)?;
    if updated == 0 {
        diesel::insert_into(messages::table)
            .values((
                messages::chat.eq(&c.peer),
                messages::id.eq(&id),
                messages::from_me.eq(c.from_me),
                messages::sender_name.eq(""),
                messages::ts.eq(c.ts),
                messages::body.eq(&body),
                messages::status.eq(MessageStatus::Delivered as i32),
            ))
            .execute(db)?;
    }
    let summary = Summary::Call { video: c.video, result }.to_stored();
    diesel::update(chats::table.find(&c.peer))
        .filter(chats::last_ts.le(c.ts))
        .set((chats::preview.eq(summary), chats::preview_sender.eq(None::<String>), chats::last_ts.eq(c.ts)))
        .execute(db)?;
    Ok(())
}

fn upsert_sticker(db: &mut SqliteConnection, r: &StickerRef, animated: bool, emojis: &[String]) -> Result<()> {
    let mut s = StickerData {
        hash: r.hash.clone(),
        direct_path: r.direct_path.clone(),
        media_key: r.media_key.clone(),
        enc_sha: r.enc_sha.clone(),
        mime: r.mime.clone(),
        width: r.width as i32,
        height: r.height as i32,
        file_length: r.file_length as i64,
        animated,
        lottie: r.lottie,
        emojis: emojis.join(" "),
    };
    let known = stickers::table.find(&r.hash).select(StickerData::as_select()).first(db).optional()?;
    let Some(known) = known else {
        diesel::insert_into(stickers::table).values(&s).execute(db)?;
        return Ok(());
    };
    // The address and the keys for it belong together.
    if s.direct_path.is_none() {
        s.direct_path = known.direct_path;
        s.media_key = known.media_key;
        s.enc_sha = known.enc_sha;
    }
    if s.emojis.is_empty() {
        s.emojis = known.emojis;
    }
    s.mime = known.mime;
    s.width = s.width.max(known.width);
    s.height = s.height.max(known.height);
    s.file_length = s.file_length.max(known.file_length);
    s.animated |= known.animated;
    s.lottie |= known.lottie;
    diesel::update(stickers::table.find(&r.hash)).set(&s).execute(db)?;
    Ok(())
}

// ------------------------------------------------------------------------ rows

/// A LIKE pattern (escaped with `\`) that every stored body containing `query`
/// matches, and some others: LIKE knows upper and lower case only of ASCII
/// letters, and JSON writes quotes and the like differently.
fn like_pattern(query: &str) -> String {
    let mut pattern = String::from("%");
    for c in query.chars() {
        match c {
            '%' | '_' => pattern.extend(['\\', c]),
            '"' | '\\' => pattern.push('%'),
            c if c.is_control() => pattern.push('%'),
            c if c.is_ascii() => pattern.push(c),
            _ => pattern.push('%'),
        }
    }
    pattern.push('%');
    pattern
}

/// Someone's saved name, push name and partly hidden number.
type PersonNames = (Option<String>, Option<String>, Option<String>);

/// The address book, the names people chose and their numbers, in memory (see
/// [`Store::names`]).
pub struct Names {
    people: HashMap<String, PersonNames>,
    /// The other address of an account: LID → phone number and back.
    other: HashMap<String, String>,
}

impl Names {
    /// Like [`Store::display_name`], for people.
    pub fn display_name(&self, jid: &str) -> String {
        self.known_name(jid).unwrap_or_else(|| {
            let jid = bare(jid);
            if service().is_main(&jid) { fl!("unknown-contact") } else { service().user(&jid).to_string() }
        })
    }

    /// Everybody who is not in the address book, but whose own name is known (from chats
    /// and groups), once each and by that name.
    pub fn strangers(&self) -> Vec<SavedContact> {
        let has = |n: &Option<String>| n.as_deref().is_some_and(|n| !n.trim().is_empty());
        let mut found = std::collections::BTreeMap::new();
        for (jid, person) in self.people.iter().filter(|(_, p)| has(&p.1)) {
            let other = self.other.get(jid);
            let saved = [Some(person), other.and_then(|o| self.people.get(o))]
                .into_iter()
                .flatten()
                .any(|p| has(&p.0) && !service().is_placeholder(p.0.as_deref().unwrap_or_default()));
            if saved || service().kind(jid) != ChatKind::Direct {
                continue;
            }
            // Under the address their chat has.
            let main = if service().is_main(jid) { jid } else { other.unwrap_or(jid) };
            let name = self.display_name(main);
            let number = [Some(main), self.other.get(main)].into_iter().flatten().find_map(|j| service().phone_number(j)).map(format_phone);
            let number = number.filter(|n| *n != name).unwrap_or_default();
            let chosen = person.1.clone().unwrap_or_default().trim().to_string();
            found.entry(main.clone()).or_insert(SavedContact { jid: main.clone(), name, number, chosen });
        }
        let mut found: Vec<_> = found.into_values().collect();
        found.sort_by_cached_key(|c| c.chosen.to_lowercase());
        found
    }

    /// The same, if there is a name or a number to show.
    pub fn known_name(&self, jid: &str) -> Option<String> {
        let jid = bare(jid);
        let other = self.other.get(&jid);
        let known = || [Some(&jid), other].into_iter().flatten().filter_map(|j| self.people.get(j));
        let saved = known().find_map(|p| p.0.clone().filter(|n| !n.trim().is_empty() && !service().is_placeholder(n)));
        let own = || known().find_map(|p| p.1.clone().filter(|n| !n.trim().is_empty()));
        let number = || [Some(&jid), other].into_iter().flatten().find_map(|j| service().phone_number(j)).map(format_phone);
        let masked = || self.people.get(&jid).and_then(|p| p.2.clone());
        if service().trusts_own_names() {
            return saved.or_else(own).or_else(number).or_else(masked);
        }
        saved.or_else(number).or_else(|| own().map(|n| format!("~{n}"))).or_else(masked)
    }
}

/// Fields of a message row that are serialized together as JSON.
#[derive(serde::Serialize, serde::Deserialize)]
struct Body {
    content: Content,
    quoted: Option<Quoted>,
    forwarded: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    styles: Vec<StyledRange>,
}

impl Body {
    fn to_stored(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| Fault::SavedData.with(e.to_string()))
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = chats)]
struct ChatRow {
    jid: String,
    name: String,
    kind: String,
    preview: String,
    preview_sender: Option<String>,
    last_ts: i64,
    unread: i64,
    pinned: i64,
    archived: bool,
    muted_until: i64,
    favourite: bool,
    locked: bool,
    ephemeral: i64,
    parent: Option<String>,
    request: bool,
}

/// Whether a chat has a message that is not a system message.
#[diesel::dsl::auto_type]
fn written() -> _ {
    diesel::dsl::exists(
        messages::table.filter(messages::chat.eq(chats::jid)).filter(messages::body.not_like("{\"content\":{\"Info\":%")),
    )
}

impl From<(ChatRow, bool)> for ChatSummary {
    fn from((c, written): (ChatRow, bool)) -> Self {
        ChatSummary {
            jid: c.jid,
            name: c.name,
            kind: ChatKind::parse(&c.kind),
            announcements: c.kind == ANNOUNCEMENTS,
            // Kept as a summary, worded in the current language.
            preview: Summary::from_stored(&c.preview).text(),
            preview_sender: c.preview_sender,
            last_ts: c.last_ts,
            empty: !written,
            unread: c.unread as u32,
            // A chat that was deleted, or left, may still have its pin.
            pinned: if c.last_ts > 0 { c.pinned } else { 0 },
            archived: c.archived,
            muted_until: c.muted_until,
            favourite: c.favourite,
            locked: c.locked,
            ephemeral: c.ephemeral as u32,
            parent: c.parent,
            request: c.request,
        }
    }
}

/// A message without its original bytes (see [`Store::raw_message`]).
#[derive(Queryable, Selectable)]
#[diesel(table_name = messages)]
struct MessageRow {
    chat: String,
    id: String,
    from_me: bool,
    sender: Option<String>,
    sender_name: String,
    ts: i64,
    body: String,
    status: i32,
    starred: bool,
    pinned: bool,
    edited: bool,
    revoked: bool,
    media_path: Option<String>,
}

impl From<MessageRow> for ChatMessage {
    fn from(m: MessageRow) -> Self {
        let body: Body = serde_json::from_str(&m.body).unwrap_or(Body {
            content: Content::Unsupported { kind: "corrupt".into() },
            quoted: None,
            forwarded: false,
            styles: vec![],
        });
        // Names that are words, not names, in the current language.
        let sender_name = if m.from_me {
            fl!("you")
        } else if m.sender_name.is_empty() {
            fl!("unknown-contact")
        } else {
            m.sender_name
        };
        ChatMessage {
            key: MsgKey { chat: m.chat, id: m.id, from_me: m.from_me, sender: m.sender },
            sender_name,
            timestamp: m.ts,
            content: body.content,
            styles: body.styles,
            quoted: body.quoted,
            forwarded: body.forwarded,
            status: MessageStatus::from_i64(m.status.into()),
            starred: m.starred,
            pinned: m.pinned,
            edited: m.edited,
            revoked: m.revoked,
            reactions: vec![],
            poll_tally: vec![],
            media_path: m.media_path,
        }
    }
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = calls)]
struct CallRow {
    id: String,
    peer: String,
    from_me: bool,
    video: bool,
    grp: bool,
    result: String,
    ts: i64,
    duration: i64,
}

impl From<CallRow> for CallRecord {
    fn from(c: CallRow) -> Self {
        CallRecord {
            id: c.id,
            peer: c.peer,
            from_me: c.from_me,
            video: c.video,
            group: c.grp,
            result: CallResult::parse(&c.result),
            timestamp: c.ts,
            duration: c.duration,
        }
    }
}

/// What is known of a sticker's file ([`StickerRef`] and how it looks).
#[derive(Queryable, Selectable, Insertable, AsChangeset)]
#[diesel(table_name = stickers, treat_none_as_null = true)]
struct StickerData {
    hash: String,
    direct_path: Option<String>,
    media_key: Option<Vec<u8>>,
    enc_sha: Option<Vec<u8>>,
    mime: String,
    width: i32,
    height: i32,
    file_length: i64,
    animated: bool,
    lottie: bool,
    emojis: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = stickers)]
struct StickerRow {
    hash: String,
    animated: bool,
    lottie: bool,
    favourite: bool,
    pack: Option<String>,
    emojis: String,
    path: Option<String>,
}

impl From<StickerRow> for Sticker {
    fn from(s: StickerRow) -> Self {
        Sticker {
            hash: s.hash,
            animated: s.animated,
            lottie: s.lottie,
            favourite: s.favourite,
            pack: s.pack,
            emojis: s.emojis.split_whitespace().map(str::to_string).collect(),
            path: s.path,
        }
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// What it takes to download (and resend) a sticker.
#[derive(Debug, Clone, PartialEq)]
pub struct StickerRef {
    pub hash: String,
    pub direct_path: Option<String>,
    pub media_key: Option<Vec<u8>>,
    pub enc_sha: Option<Vec<u8>>,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub file_length: u64,
    pub lottie: bool,
}

/// The type of a list the user made; those of other types are the
/// service's own, and not shown.
pub const CUSTOM_LIST: i32 = 5;

fn bare(address: &str) -> String {
    service().bare(address)
}

/// A message of a history (see [`Store::import`]).
#[derive(Debug, Clone)]
pub struct Imported {
    pub message: ChatMessage,
    pub raw: Option<Vec<u8>>,
    /// See [`Store::set_expiry`].
    pub expires_after: u32,
    /// When it disappears (Unix seconds); 0: not yet running.
    pub expires_at: i64,
    pub receipts: Vec<Receipt>,
    /// Of a poll: who chose what.
    pub votes: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone, Copy)]
pub enum ChatFlag {
    Unread,
    /// When (Unix time in milliseconds), 0: not pinned.
    Pinned,
    Archived,
    MutedUntil,
    Favourite,
    Locked,
    Ephemeral,
    /// See [`crate::backend::Requests`].
    Request,
}

#[derive(Debug, Clone, Copy)]
pub enum MessageFlag {
    Starred,
    Pinned,
    Revoked,
    Status,
}

/// Loads the rules [`format_phone`] works with, which the first number formatted
/// would otherwise wait for.
pub fn load_phone_formats() {
    let _ = &*phonenumber::metadata::DATABASE;
}

/// `4915712345678` → `+49 157 12345678`: international format with the
/// country's own grouping (libphonenumber metadata). Falls back to `+digits` for anything the library cannot parse.
pub fn format_phone(digits: &str) -> String {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    // Parsing walks libphonenumber's metadata; names are drawn for every message row.
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let digits: String = digits.chars().filter(|c| c.is_ascii_digit()).collect();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(f) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&digits) {
        return f.clone();
    }
    let formatted = match phonenumber::parse(None, format!("+{digits}")) {
        Ok(n) => n.format().mode(phonenumber::Mode::International).to_string(),
        Err(_) => format!("+{digits}"),
    };
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(digits, formatted.clone());
    formatted
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;

    fn text(chat: &str, id: &str, ts: i64, t: &str) -> ChatMessage {
        ChatMessage {
            key: MsgKey { chat: chat.into(), id: id.into(), from_me: false, sender: None },
            sender_name: "A".into(),
            timestamp: ts,
            content: Content::Text { text: t.into() },
            styles: vec![],
            quoted: None,
            forwarded: false,
            status: MessageStatus::Delivered,
            starred: false,
            edited: false,
            revoked: false,
            pinned: false,
            reactions: vec![],
            poll_tally: vec![],
            media_path: None,
        }
    }

    #[test]
    fn no_encryption_without_sqlcipher() {
        // The kit's own tests run with plain SQLite: it has to refuse.
        let dir = std::env::temp_dir().join(format!("kit-test-key-{}", std::process::id()));
        let path = dir.join("t.db");
        assert!(Store::open_encrypted(&path, &Key::new([7; 32])).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_that_are_missing() {
        let dir = std::env::temp_dir().join(format!("kit-test-missing-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
        let audio = |view_once| Content::Audio { seconds: 1, voice_note: true, mime: "audio/ogg".into(), waveform: vec![], view_once };
        let document = Content::Document { file_name: "a.pdf".into(), mime: "application/pdf".into(), size: 1, caption: None, pages: 0 };
        let sticker = Content::Sticker { animated: false, thumbnail: vec![] };
        for (id, ts, content) in [("a", 10, audio(false)), ("once", 20, audio(true)), ("d", 30, document.clone()), ("here", 40, document.clone()), ("s", 50, sticker)] {
            let mut m = text(chat, id, ts, "");
            m.content = content;
            store.insert_message(&m, Some(b"raw")).unwrap();
        }
        store.set_media_path(chat, "here", "/tmp/a.pdf").unwrap();
        store.insert_message(&text(chat, "t", 60, "about \"Audio\":{ things"), Some(b"raw")).unwrap();
        // Without what is needed to get it.
        let mut m = text(chat, "lost", 70, "");
        m.content = document;
        store.insert_message(&m, None).unwrap();
        let ids: Vec<String> = store.files_missing(0).unwrap().into_iter().map(|k| k.id).collect();
        assert_eq!(ids, ["s", "d", "a"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_history_is_filed_at_once() {
        let dir = std::env::temp_dir().join(format!("kit-test-import-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
        // One of them came by itself already, and was read since.
        store.insert_message(&text(chat, "2", 20, "two"), None).unwrap();
        let import = |id: &str, ts, words: &str| {
            let mut message = text(chat, id, ts, words);
            message.reactions = vec![Reaction { sender: "me".into(), emoji: "👍".into() }];
            let receipt = Receipt { who: chat.into(), delivered: 5, read: 0, played: 0 };
            Imported { message, raw: Some(vec![1]), expires_after: 60, expires_at: 500, receipts: vec![receipt], votes: vec![] }
        };
        let items = [import("1", 10, "one"), import("2", 20, "other"), import("3", 30, "three")];
        assert_eq!(store.import(&items).unwrap(), 2);
        assert_eq!(store.import(&items).unwrap(), 0);
        store.settle_chat(chat, 20).unwrap();
        let c = store.chat(chat).unwrap().unwrap();
        assert_eq!((c.preview.as_str(), c.last_ts, c.unread), ("three", 30, 1));
        let words: Vec<String> = store.messages(chat, 10, None).unwrap().iter().map(|m| m.content.preview()).collect();
        assert_eq!(words, ["one", "two", "three"]);
        assert_eq!(store.message(chat, "1").unwrap().unwrap().reactions.len(), 1);
        assert_eq!(store.receipts(chat, "3").unwrap().len(), 1);
        assert_eq!(store.expired(600).unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hidden_text_stays_out_of_the_chat_list() {
        let dir = std::env::temp_dir().join(format!("kit-test-spoiler-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
        let hidden = StyledRange { start: 4, end: 14, style: TextStyle::Spoiler };
        let m = ChatMessage { styles: vec![hidden], ..text(chat, "a", 5, "It’s the butler") };
        store.insert_message(&m, None).unwrap();
        store.bump_chat_with(&m, 1).unwrap();
        assert_eq!(store.message(chat, "a").unwrap().unwrap().styles, [hidden]);
        assert_eq!(store.chat(chat).unwrap().unwrap().preview, "It’▒ ▒▒▒ ▒▒▒ler");
        store.replace_content(chat, "a", &Content::Notice { notice: Notice::Deleted }, None).unwrap();
        assert!(store.message(chat, "a").unwrap().unwrap().styles.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn messages_of_one_second_stay_in_order() {
        let dir = std::env::temp_dir().join(format!("kit-test-second-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
        for id in ["c", "a", "b"] {
            store.insert_message(&text(chat, id, 5, id), None).unwrap();
        }
        let ids = |list: Vec<ChatMessage>| list.into_iter().map(|m| m.key.id).collect::<Vec<_>>();
        assert_eq!(ids(store.messages(chat, 10, None).unwrap()), ["c", "a", "b"]);
        assert_eq!(ids(store.messages(chat, 2, None).unwrap()), ["a", "b"]);
        assert_eq!(ids(store.messages_after(chat, 10, 5).unwrap()), ["c", "a", "b"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn messages_disappear_after_they_were_read() {
        let dir = std::env::temp_dir().join(format!("kit-test-expiry-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
        for (id, ts) in [("5:a", 5), ("6:a", 6), ("6:a:1", 6)] {
            let m = text(chat, id, ts, id);
            store.insert_message(&m, None).unwrap();
            store.bump_chat_with(&m, 1).unwrap();
        }
        for id in ["6:a", "6:a:1"] {
            store.set_expiry(chat, id, 60).unwrap();
        }
        assert_eq!(store.next_expiry().unwrap(), None);
        store.start_expiry(chat, &["5:a".into(), "6:a".into()], 100).unwrap();
        // Read again: the time that runs stays.
        store.start_expiry(chat, &["6:a".into()], 130).unwrap();
        assert_eq!(store.next_expiry().unwrap(), Some(160));
        assert!(store.expired(159).unwrap().is_empty());
        let over: Vec<String> = store.expired(160).unwrap().into_iter().map(|(k, _)| k.id).collect();
        assert_eq!(over, ["6:a"]);

        let found: Vec<String> = store.messages_with_id("6:a").unwrap().into_iter().map(|k| k.id).collect();
        assert_eq!(found, ["6:a", "6:a:1"]);
        for id in found {
            store.delete_message(chat, &id).unwrap();
        }
        store.refresh_preview(chat).unwrap();
        let c = store.chat(chat).unwrap().unwrap();
        assert_eq!((c.preview.as_str(), c.last_ts), ("5:a", 5));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn database_version() {
        use diesel::migration::MigrationSource;
        let dir = std::env::temp_dir().join(format!("kit-test-version-{}", std::process::id()));
        let path = dir.join("t.db");
        let versions = |s: &Store| {
            let mut v: Vec<_> = s.db().applied_migrations().unwrap().iter().map(|v| v.to_string()).collect();
            v.sort();
            v
        };
        let all: Vec<_> = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
            .unwrap()
            .iter()
            .map(|m| m.name().version().to_string())
            .collect();
        let chat = "1@s.whatsapp.net";
        let store = Store::open(&path).unwrap();
        assert_eq!(versions(&store), all);
        store.ensure_chat(chat, Some("One"), ChatKind::Direct).unwrap();
        drop(store);
        // Opened again: nothing is left to do.
        assert_eq!(versions(&Store::open(&path).unwrap()), all);
        let store = Store::open(&path).unwrap();
        // A chat's own picture.
        store.set_chat_background(chat, Some("/data/chat-backgrounds/x.jpg")).unwrap();
        assert_eq!(store.chat_background(chat).as_deref(), Some("/data/chat-backgrounds/x.jpg"));
        store.set_chat_background(chat, None).unwrap();
        assert_eq!(store.chat_background(chat), None);
        // Readers cannot write.
        assert!(diesel::delete(chats::table).execute(&mut *store.rdb()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merged_chats_keep_one_of_each() {
        let dir = std::env::temp_dir().join(format!("kit-test-merge-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let (pn, lid) = ("4915000@s.whatsapp.net", "777@lid");
        for (chat, own) in [(pn, "P"), (lid, "L")] {
            store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
            store.set_list_member("101", chat, true).unwrap();
            for id in ["both", own] {
                store.insert_message(&text(chat, id, 1, chat), None).unwrap();
                store.set_reaction(chat, id, "x", own).unwrap();
                store.set_poll_vote(chat, id, "x", &[own.into()]).unwrap();
            }
        }
        store.set_reaction(pn, "both", "y", "P").unwrap();
        store.bump_chat(pn, None, &Summary::Text("newer".into()).to_stored(), 9, 2).unwrap();
        store.bump_chat(lid, None, &Summary::Text("older".into()).to_stored(), 5, 1).unwrap();
        store.set_chat_background(pn, Some("p.jpg")).unwrap();
        assert!(store.merge_chat(pn, lid).unwrap());
        assert_eq!(store.chat_background(lid).as_deref(), Some("p.jpg"));
        let c = store.chat(lid).unwrap().unwrap();
        assert_eq!((c.preview.as_str(), c.last_ts, c.unread), ("newer", 9, 3));
        let mut msgs = store.messages(lid, 10, None).unwrap();
        msgs.sort_by(|a, b| a.key.id.cmp(&b.key.id));
        let seen: Vec<_> = msgs
            .iter()
            .map(|m| (m.key.id.as_str(), m.reactions.iter().map(|r| r.emoji.as_str()).collect::<Vec<_>>()))
            .collect();
        assert_eq!(seen, [("L", vec!["L"]), ("P", vec!["P"]), ("both", vec!["L", "P"])]);
        assert!(store.messages(pn, 10, None).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quiet_lines_do_not_bring_a_chat_up() {
        use crate::info::{Info, InfoKind};
        let dir = std::env::temp_dir().join(format!("kit-test-quiet-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        store.ensure_chat(chat, Some("Anna"), ChatKind::Direct).unwrap();
        let line = |id: &str, ts, kind| ChatMessage { content: Content::Info(Info::new(kind)), ..text(chat, id, ts, "") };
        let add = |m: ChatMessage| {
            store.insert_message(&m, None).unwrap();
            store.bump_chat_with(&m, 0).unwrap();
        };
        let shown = || store.chat(chat).unwrap().map(|c| (c.preview, c.last_ts)).unwrap();
        // The first in every chat.
        add(line("e", 5, InfoKind::Encrypted));
        assert_eq!(shown(), (String::new(), 0));
        add(text(chat, "a", 10, "Hello"));
        for (n, kind) in InfoKind::QUIET.into_iter().enumerate() {
            add(line(&format!("q{n}"), 20 + n as i64, kind));
        }
        assert_eq!(shown(), ("Hello".into(), 10));
        // All of them are in the chat.
        assert_eq!(store.messages(chat, 50, None).unwrap().len(), 9);
        // The same when the list is worked out anew: after a history, or a deletion.
        store.refresh_preview(chat).unwrap();
        assert_eq!(shown(), ("Hello".into(), 10));
        assert!(store.preview_edited(chat, "a").unwrap() && !store.preview_edited(chat, "q3").unwrap());
        add(line("s", 40, InfoKind::Subject));
        assert_eq!(shown().1, 40);
        // One from before that was the last in the list.
        let old = Summary::Info { info: Info::new(InfoKind::Picture), names: Default::default() }.to_stored();
        store.bump_chat(chat, None, &old, 50, 0).unwrap();
        store.delete_message(chat, "s").unwrap();
        assert!(store.refresh_info_previews().unwrap());
        assert_eq!(shown(), ("Hello".into(), 10));
        store.delete_message(chat, "a").unwrap();
        store.refresh_preview(chat).unwrap();
        assert_eq!(shown(), (String::new(), 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_was_shared() {
        let dir = std::env::temp_dir().join(format!("kit-test-shared-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "g@g.us";
        store.ensure_chat(chat, Some("G"), ChatKind::Group).unwrap();
        let add = |id: &str, ts, content| store.insert_message(&ChatMessage { content, ..text(chat, id, ts, "") }, None).unwrap();
        let says = |t: &str| Content::Text { text: t.into() };
        add("words", 1, says("No link in here, nor in a \"quote\": {}"));
        add("link", 2, says("See https://example.org/a?b=c"));
        add("www", 3, says("Or www.example.org"));
        add("voice", 4, Content::Audio { seconds: 3, voice_note: true, mime: "audio/ogg".into(), waveform: vec![], view_once: false });
        add("heard", 5, Content::Audio { seconds: 3, voice_note: true, mime: "audio/ogg".into(), waveform: vec![], view_once: true });
        let ids = |what, skip, limit| {
            let (some, all) = store.shared(chat, what, skip, limit).unwrap();
            (some.into_iter().map(|m| m.key.id).collect::<Vec<_>>().join(" "), all)
        };
        assert_eq!(ids(Shared::Links, 0, 9), ("www link".into(), 2));
        assert_eq!(ids(Shared::Links, 1, 1), ("link".into(), 2));
        assert_eq!(ids(Shared::Audio, 0, 9), ("voice".into(), 1));
        assert_eq!((ids(Shared::Media, 0, 9).1, ids(Shared::Files, 0, 9).1), (0, 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pinned_messages_end() {
        let dir = std::env::temp_dir().join(format!("kit-test-message-pins-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "g@g.us";
        store.ensure_chat(chat, Some("G"), ChatKind::Group).unwrap();
        for i in 1..=5 {
            store.insert_message(&text(chat, &format!("m{i}"), i, "Hello"), None).unwrap();
        }
        let ids = || store.pinned_messages(chat).unwrap().into_iter().map(|m| m.key.id).collect::<Vec<_>>();
        assert!(store.pin_message(chat, "m1", 100, 200).unwrap().is_empty());
        store.pin_message(chat, "m5", 90, 0).unwrap();
        store.pin_message(chat, "m3", 110, 150).unwrap();
        // By when they were pinned, not written; one not known is none.
        store.pin_message(chat, "nothing", 1, 0).unwrap();
        assert_eq!(ids(), ["m3", "m1", "m5"]);
        // A fourth: the oldest pin goes.
        assert_eq!(store.pin_message(chat, "m4", 120, 0).unwrap().iter().map(|k| k.id.as_str()).collect::<Vec<_>>(), ["m5"]);
        assert_eq!(ids(), ["m4", "m3", "m1"]);
        // Pinned again, for longer.
        store.pin_message(chat, "m1", 130, 300).unwrap();
        assert_eq!(ids(), ["m1", "m4", "m3"]);
        assert!(store.end_pins(149).unwrap().is_empty());
        assert_eq!(store.end_pins(250).unwrap().iter().map(|k| k.id.as_str()).collect::<Vec<_>>(), ["m3"]);
        assert!(store.unpin_message(chat, "m4").unwrap() && !store.unpin_message(chat, "m4").unwrap());
        // Deleted for everyone.
        store.set_message_flag(chat, "m1", MessageFlag::Revoked, 1).unwrap();
        assert!(ids().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pinned_chats_by_when_they_were_pinned() {
        let dir = std::env::temp_dir().join(format!("kit-test-pins-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        for (jid, ts) in [("1@lid", 10), ("2@lid", 20), ("3@lid", 30), ("4@lid", 40), ("5@lid", 0)] {
            store.ensure_chat(jid, None, ChatKind::Direct).unwrap();
            if ts > 0 {
                store.bump_chat(jid, None, &Summary::Text("x".into()).to_stored(), ts, 0).unwrap();
            }
        }
        let order = || store.chats().unwrap().into_iter().map(|c| c.jid[..1].to_string()).collect::<String>();
        assert_eq!(order(), "43215");
        store.set_chat_flag("2@lid", ChatFlag::Archived, 1).unwrap();
        store.set_chat_flag("2@lid", ChatFlag::Pinned, 2000).unwrap();
        store.set_chat_flag("1@lid", ChatFlag::Pinned, 3000).unwrap();
        // Deleted, but its pin is still among the settings: not on top.
        store.set_chat_flag("5@lid", ChatFlag::Pinned, 4000).unwrap();
        assert_eq!(order(), "12435");
        assert!(!store.chat("2@lid").unwrap().unwrap().archived);
        store.set_chat_flag("1@lid", ChatFlag::Pinned, 0).unwrap();
        assert_eq!(order(), "24315");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_at_once_are_the_same() {
        let dir = std::env::temp_dir().join(format!("kit-test-names-at-once-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        store.set_alias("1@lid", "4915550000001@s.whatsapp.net").unwrap();
        store.set_alias("2@lid", "4915550000002@s.whatsapp.net").unwrap();
        store.set_contact_name("4915550000001@s.whatsapp.net", Some("Anna"), Some("anna")).unwrap();
        store.set_contact_name("2@lid", None, Some("Ben")).unwrap();
        store.set_contact_name("3@lid", None, Some("Cleo")).unwrap();
        store.set_masked_number("4@lid", "+49∙∙∙∙∙∙∙∙∙01").unwrap();
        let names = store.names().unwrap();
        for jid in ["1@lid", "1:7@lid", "4915550000001@s.whatsapp.net", "2@lid", "4915550000002@s.whatsapp.net", "3@lid", "4@lid", "5@lid", "4915550000005@s.whatsapp.net"] {
            assert_eq!(names.display_name(jid), store.display_name(jid), "{jid}");
        }
        assert_eq!(names.display_name("1@lid"), "Anna");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn receipts_by_person() {
        let dir = std::env::temp_dir().join(format!("kit-test-receipts-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let r = |who: &str, delivered, read| Receipt { who: who.into(), delivered, read, played: 0 };
        store.note_receipt("g@g.us", "m", &r("1@lid", 10, 0)).unwrap();
        store.note_receipt("g@g.us", "m", &r("2@lid", 11, 0)).unwrap();
        // Read says nothing of when it was delivered; another device later.
        store.note_receipt("g@g.us", "m", &r("1@lid", 0, 20)).unwrap();
        store.note_receipt("g@g.us", "m", &r("1@lid", 30, 0)).unwrap();
        assert_eq!(store.receipts("g@g.us", "m").unwrap(), [r("1@lid", 10, 20), r("2@lid", 11, 0)]);
        assert!(store.receipts("g@g.us", "other").unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edit_changes_the_preview_of_the_newest_message_only() {
        let dir = std::env::temp_dir().join(format!("kit-test-edit-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        store.ensure_chat("1@lid", None, ChatKind::Direct).unwrap();
        // The last two in the same second.
        for (id, ts, t) in [("a", 10, "first"), ("b", 20, "second"), ("c", 20, "third")] {
            let m = text("1@lid", id, ts, t);
            store.insert_message(&m, None).unwrap();
            store.bump_chat_with(&m, 1).unwrap();
        }
        let edit = |id: &str, t: &str| {
            store.replace_content("1@lid", id, &text("1@lid", id, 0, t).content, None).unwrap();
            let shown = store.preview_edited("1@lid", id).unwrap();
            let chat = store.chat("1@lid").unwrap().unwrap();
            assert_eq!(chat.unread, 3);
            (shown, chat.preview)
        };
        assert_eq!(edit("a", "older"), (false, "third".into()));
        assert_eq!(edit("b", "older"), (false, "third".into()));
        assert_eq!(edit("c", "changed"), (true, "changed".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chats_without_messages_are_empty() {
        let dir = std::env::temp_dir().join(format!("kit-test-empty-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        store.ensure_chat("1@lid", None, ChatKind::Direct).unwrap();
        let empty = || (store.chat("1@lid").unwrap().unwrap().empty, store.chats().unwrap()[0].empty);
        assert_eq!(empty(), (true, true));
        let mut notice = text("1@lid", "a", 10, "");
        notice.content = Content::Info(serde_json::from_str(r#"{"kind":"encrypted"}"#).unwrap());
        store.insert_message(&notice, None).unwrap();
        assert_eq!(empty(), (true, true));
        store.insert_message(&text("1@lid", "b", 20, "Info"), None).unwrap();
        assert_eq!(empty(), (false, false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_finds_texts_only() {
        let dir = std::env::temp_dir().join(format!("kit-test-search-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        for (chat, id, ts, t) in [
            ("1@lid", "a", 10, "Über den \"Wolken\""),
            ("1@lid", "b", 20, "50% off_now"),
            ("2@lid", "c", 30, "über Nacht"),
            ("2@lid", "d", 40, "nothing"),
        ] {
            store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
            store.insert_message(&text(chat, id, ts, t), None).unwrap();
        }
        let ids = |q: &str, chat: Option<&str>| {
            store.search(q, chat, 10).unwrap().into_iter().map(|(m, _)| m.key.id).collect::<String>()
        };
        assert_eq!(ids("ÜBER", None), "ca");
        assert_eq!(ids("über", Some("1@lid")), "a");
        assert_eq!(ids("\"wolken\"", None), "a");
        assert_eq!(ids("50%", None), "b");
        assert_eq!(ids("f_n", None), "b");
        assert_eq!(ids("0_", None), "");
        // A field's name in the stored body, not something written.
        assert_eq!(ids("link_title", None), "");
        assert_eq!(ids("  ", None), "");
        assert_eq!(store.search("n", None, 2).unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn insert_dedup_and_order() {
        let dir = std::env::temp_dir().join(format!("kit-test-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        store.ensure_chat("1@s.whatsapp.net", Some("One"), ChatKind::Direct).unwrap();
        assert!(store.insert_message(&text("1@s.whatsapp.net", "a", 10, "hi"), None).unwrap());
        assert!(!store.insert_message(&text("1@s.whatsapp.net", "a", 10, "hi"), None).unwrap());
        store.insert_message(&text("1@s.whatsapp.net", "b", 5, "earlier"), None).unwrap();
        let msgs = store.messages("1@s.whatsapp.net", 10, None).unwrap();
        assert_eq!(msgs.iter().map(|m| m.key.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        store.set_reaction("1@s.whatsapp.net", "a", "x", "👍").unwrap();
        assert_eq!(store.message("1@s.whatsapp.net", "a").unwrap().unwrap().reactions.len(), 1);
        store.raise_status("1@s.whatsapp.net", "a", MessageStatus::Read).unwrap();
        store.raise_status("1@s.whatsapp.net", "a", MessageStatus::Sent).unwrap();
        assert_eq!(store.message("1@s.whatsapp.net", "a").unwrap().unwrap().status, MessageStatus::Read);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn view_once_media_is_opened_or_expires() {
        let dir = std::env::temp_dir().join(format!("kit-test-once-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        let photo = |once| ChatMessage {
            content: Content::Image { caption: None, mime: "image/jpeg".into(), width: 0, height: 0, thumbnail: vec![], view_once: once, size: 0 },
            ..text(chat, "V", 1000, "")
        };
        assert_eq!(photo(false).view_once_state(1000), None);
        store.insert_message(&photo(true), None).unwrap();
        let state = |now| store.message(chat, "V").unwrap().unwrap().view_once_state(now).unwrap();
        assert_eq!(state(1000 + 14 * 86400 - 1), ViewOnceState::Unopened);
        assert_eq!(state(1000 + 14 * 86400), ViewOnceState::Expired);
        assert!(store.raise_status(chat, "V", MessageStatus::Read).unwrap());
        assert_eq!(state(1000), ViewOnceState::Unopened);
        // Opened on the phone: for good, whatever is reported later.
        assert!(store.raise_status(chat, "V", MessageStatus::Played).unwrap());
        assert!(!store.raise_status(chat, "V", MessageStatus::Played).unwrap());
        assert!(!store.raise_status(chat, "V", MessageStatus::Read).unwrap());
        assert_eq!(state(1000 + 30 * 86400), ViewOnceState::Opened);
        // Known only as word that view-once media came, then from the phone.
        let notice = ChatMessage { content: Content::ViewOnce, ..text(chat, "N", 1000, "") };
        assert!(store.insert_message(&notice, None).unwrap());
        assert_eq!(notice.view_once_state(1000), Some(ViewOnceState::Unopened));
        assert!(!store.insert_message(&ChatMessage { key: notice.key.clone(), ..photo(true) }, Some(b"raw")).unwrap());
        assert_eq!(store.message(chat, "N").unwrap().unwrap().content, photo(true).content);
        assert_eq!(store.raw_message(chat, "N").unwrap().as_deref(), Some(&b"raw"[..]));
        // A notice again changes nothing.
        assert!(!store.insert_message(&notice, None).unwrap());
        assert_eq!(store.message(chat, "N").unwrap().unwrap().content, photo(true).content);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn saved_contacts_are_listed_once_and_found_by_name_or_number() {
        let dir = std::env::temp_dir().join(format!("kit-test-saved-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let (lid, pn) = ("100000000000004@lid", "4915550000004@s.whatsapp.net");
        // Under both addresses, only one, only a name of their own, hidden.
        store.set_alias(lid, pn).unwrap();
        store.set_contact_name(lid, Some("Zoe Example"), None).unwrap();
        store.set_contact_name(pn, Some("Zoe Example"), None).unwrap();
        store.set_contact_name("4915550000005@s.whatsapp.net", Some("Adam"), None).unwrap();
        store.set_contact_name("100000000000006@lid", None, Some("Stranger")).unwrap();
        let saved = store.saved_contacts().unwrap();
        let listed: Vec<_> = saved.iter().map(|c| (c.jid.as_str(), c.name.as_str())).collect();
        assert_eq!(listed, [("4915550000005@s.whatsapp.net", "Adam"), (lid, "Zoe Example")]);
        let zoe = &saved[1];
        assert_eq!(zoe.number, format_phone("4915550000004"));
        for found in ["zoe", "example", "+49 1555 0000004", "01555 0000", "0004"] {
            assert!(zoe.matches(found), "{found}");
        }
        for not in ["adam", "01555 0000005", "zoe 0004", "49"] {
            assert!(!zoe.matches(not), "{not}");
        }
        // Others by the name they gave themselves; with their number, if it is known.
        store.set_alias("100000000000007@lid", "4915550000007@s.whatsapp.net").unwrap();
        store.set_contact_name("4915550000007@s.whatsapp.net", None, Some("Jane Doe")).unwrap();
        store.set_contact_name(lid, None, Some("Zoe herself")).unwrap();
        let others = store.names().unwrap().strangers();
        let listed: Vec<_> = others.iter().map(|c| (c.jid.as_str(), c.name.clone(), c.chosen.as_str())).collect();
        assert_eq!(listed, [
            ("100000000000007@lid", format_phone("4915550000007"), "Jane Doe"),
            ("100000000000006@lid", "~Stranger".into(), "Stranger"),
        ]);
        assert!(["jane", "doe", "0155 50000007", "0007"].iter().all(|q| others[0].matches(q)) && !others[0].matches("zoe"));
        // Removed on the phone, under either address.
        store.forget_contact_name(pn).unwrap();
        assert_eq!(store.saved_name(lid), None);
        assert_eq!(store.saved_contacts().unwrap().len(), 1);
        drop(store);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn linking_again_starts_over() {
        let dir = std::env::temp_dir().join(format!("kit-test-over-{}", std::process::id()));
        let path = dir.join("t.db");
        let store = Store::open(&path).unwrap();
        let (anna, ben) = ("100000000000003@lid", "100000000000004@lid");
        for chat in [anna, ben] {
            store.ensure_chat(chat, Some("Name"), ChatKind::Direct).unwrap();
            store.insert_message(&text(chat, "m", 5, "hello"), None).unwrap();
            store.set_history_complete(chat).unwrap();
        }
        store.set_contact_name(anna, Some("Anna"), None).unwrap();
        store.set_draft(anna, "unsent").unwrap();
        store.set_chat_background(ben, Some("b.jpg")).unwrap();
        // A table an older the app had, with a step that does not exist any more.
        connect(&path)
            .unwrap()
            .batch_execute("ALTER TABLE chats ADD COLUMN theme TEXT; CREATE TABLE gone (x); INSERT INTO __diesel_schema_migrations (version) VALUES ('0002')")
            .unwrap();

        store.start_over().unwrap();
        assert!(store.messages(anna, 10, None).unwrap().is_empty() && store.saved_contacts().unwrap().is_empty());
        assert!(!store.history_complete(anna) && store.chat(anna).unwrap().is_none());
        assert_eq!(store.drafts().unwrap().get(anna).map(String::as_str), Some("unsent"));
        assert_eq!(store.chat_background(ben).as_deref(), Some("b.jpg"));
        let left = |sql: &str| connect(&path).unwrap().batch_execute(sql);
        assert!(left("SELECT * FROM gone").is_err() && left("SELECT theme FROM chats").is_err());
        assert_eq!(store.db().applied_migrations().unwrap().len(), 1);
        // And is filled again.
        assert!(store.insert_message(&text(anna, "m", 5, "hello"), None).unwrap());
        drop(store);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn announcements_groups_stay_known() {
        let dir = std::env::temp_dir().join(format!("kit-test-announcements-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let (news, other) = ("120000000000000001@g.us", "120000000000000002@g.us");
        for g in [news, other] {
            store.ensure_chat(g, Some("Club"), ChatKind::Group).unwrap();
            store.set_chat_kind(g, ChatKind::Group, Some("120000000000000000@g.us")).unwrap();
        }
        store.set_announcements_group(news).unwrap();
        // A message arriving there does not change what it is.
        store.ensure_chat(news, None, ChatKind::Group).unwrap();
        assert!(store.is_announcements_group(news) && !store.is_announcements_group(other));
        let c = store.chat(news).unwrap().unwrap();
        assert_eq!((c.kind, c.announcements), (ChatKind::Group, true));
        drop(store);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn statuses_are_listed_by_person() {
        let dir = std::env::temp_dir().join(format!("kit-test-statuses-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let (anna, anna_pn, ben) = ("100000000000003@lid", "4915550000003@s.whatsapp.net", "100000000000004@lid");
        store.set_alias(anna, anna_pn).unwrap();
        let post = |id: &str, ts: i64, sender: &str, from_me: bool| {
            let mut m = text("status@broadcast", id, ts, id);
            m.key.sender = Some(sender.into());
            m.key.from_me = from_me;
            store.insert_message(&m, None).unwrap();
        };
        let now = 1_000_000;
        post("expired", now - 90_000, ben, false);
        post("a1", now - 500, anna, false);
        post("mine", now - 450, "100000000000001@lid", true);
        post("b1", now - 400, ben, false);
        post("a2", now - 300, anna_pn, false);
        let people = store.statuses_by_person(now).unwrap();
        let listed: Vec<_> = people.iter().map(|p| (p.who.as_str(), p.updates.iter().map(|m| m.key.id.as_str()).collect::<Vec<_>>())).collect();
        assert_eq!(listed, [("100000000000001@lid", vec!["mine"]), (anna, vec!["a1", "a2"]), (ben, vec!["b1"])]);
        drop(store);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn group_previews_know_their_sender() {
        use crate::info::{Info, InfoKind, ME};
        let dir = std::env::temp_dir().join(format!("kit-test-sender-{}", std::process::id()));
        let path = dir.join("t.db");
        let store = Store::open(&path).unwrap();
        let (group, anna) = ("120000000000000001@g.us", "100000000000003@lid");
        store.ensure_chat(group, Some("Book club"), ChatKind::Group).unwrap();
        store.ensure_chat(anna, Some("Anna"), ChatKind::Direct).unwrap();
        let shown = |chat: &str| {
            let c = store.chat(chat).unwrap().unwrap();
            (c.preview_sender, c.preview)
        };
        let post = |chat: &str, id: &str, ts: i64, from_me: bool, content: Option<Content>| {
            let mut m = text(chat, id, ts, id);
            m.key.from_me = from_me;
            m.key.sender = (!from_me).then(|| anna.to_string());
            if let Some(c) = content {
                m.content = c;
            }
            store.insert_message(&m, None).unwrap();
            store.bump_chat_with(&m, 0).unwrap();
        };
        post(group, "hello", 5, false, None);
        assert_eq!(shown(group), (Some(anna.into()), "hello".into()));
        // An older one arriving late changes nothing.
        post(group, "late", 4, true, None);
        assert_eq!(shown(group), (Some(anna.into()), "hello".into()));
        post(group, "hi", 6, true, None);
        assert_eq!(shown(group), (Some(ME.into()), "hi".into()));
        // In a direct chat it is clear who wrote.
        post(anna, "you", 6, false, None);
        assert_eq!(shown(anna), (None, "you".into()));

        post(group, "left", 7, false, Some(Content::Info(Info::new(InfoKind::Left).targets(vec![anna.into()]))));
        assert_eq!(shown(group).0, None, "nobody's message");
        drop(store);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn someone_who_only_left_gets_their_number() {
        use crate::info::{Info, InfoKind};
        crate::i18n::init();
        let dir = std::env::temp_dir().join(format!("kit-test-left-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let (group, who) = ("120000000000000001@g.us", "100000000000003@lid");
        store.ensure_chat(group, Some("Book club"), ChatKind::Group).unwrap();
        let info = Info::new(InfoKind::Left).targets(vec![who.to_string()]);
        let names = [(who.to_string(), (store.display_name(who), false))].into();
        let mut m = text(group, "L", 5, "");
        m.content = Content::Info(info.clone());
        store.insert_message(&m, None).unwrap();
        store.bump_chat(group, None, &Summary::Info { info, names }.to_stored(), 5, 0).unwrap();
        let preview = || store.chat(group).unwrap().unwrap().preview;
        assert!(preview().contains("Unknown contact"));
        assert!(!store.refresh_info_previews().unwrap(), "nothing new");
        // Looked for although they never wrote, and named once known.
        assert_eq!(store.lids_without_alias().unwrap(), [who]);
        // The same person, from one of their devices.
        store.set_reaction(group, "L", "100000000000003:7@lid", "x").unwrap();
        assert_eq!(store.lids_without_alias().unwrap(), [who]);
        store.set_alias(who, "4915550000003@s.whatsapp.net").unwrap();
        assert!(store.lids_without_alias().unwrap().is_empty());
        assert!(store.refresh_info_previews().unwrap());
        assert!(preview().contains(&store.phone_number(who).unwrap()), "{}", preview());
        drop(store);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn names_never_show_internal_ids() {
        crate::i18n::init();
        let dir = std::env::temp_dir().join(format!("kit-test-names-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        // A group by its name; without one, never its number.
        store.ensure_chat("120000000000000001@g.us", Some("Book club"), ChatKind::Group).unwrap();
        assert_eq!(store.display_name("120000000000000001@g.us"), "Book club");
        assert_eq!(store.display_name("120000000000000002@g.us"), "Unknown group");
        assert_eq!(store.display_name("120000000000000003@newsletter"), "Unknown channel");
        // A person not in the address book: the phone number, also by LID.
        store.set_alias("100000000000001@lid", "4915550000001@s.whatsapp.net").unwrap();
        let shown = store.display_name("100000000000001@lid");
        assert!(shown.starts_with('+') && !shown.contains("100000000000001"), "{shown}");
        assert_eq!(store.display_name("100000000000002@lid"), "Unknown contact");
        // Number kept back by WhatsApp: what it shows of it. A name is none.
        store.set_masked_number("100000000000002@lid", "Anna").unwrap();
        assert_eq!(store.display_name("100000000000002@lid"), "Unknown contact");
        store.set_masked_number("100000000000002@lid", "+49∙∙∙∙∙∙∙∙∙81").unwrap();
        assert_eq!(store.display_name("100000000000002@lid"), "+49∙∙∙∙∙∙∙∙∙81");
        assert!(store.contacts().unwrap().is_empty(), "not someone to pick");
        drop(store);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn calls_show_in_their_chats() {
        let dir = std::env::temp_dir().join(format!("kit-test-call-lines-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "7@lid";
        let call = |id: &str, result| CallRecord {
            id: id.into(),
            peer: chat.into(),
            from_me: false,
            video: true,
            group: false,
            result,
            timestamp: 100,
            duration: 0,
        };
        // Someone the app has no chat with: in the call log only.
        store.upsert_call(&call("A", CallResult::Ringing)).unwrap();
        assert!(store.message(chat, "test-call-A").unwrap().is_none());
        store.ensure_chat(chat, Some("Seven"), ChatKind::Direct).unwrap();
        store.upsert_call(&call("B", CallResult::Ringing)).unwrap();
        let line = |id: &str| store.message(chat, id).unwrap().unwrap().content;
        assert_eq!(line("test-call-B"), Content::Call { video: true, result: CallResult::Ringing, duration: 0 });
        assert!(store.finish_call("B", CallResult::Missed, 0, true).unwrap());
        assert_eq!(line("test-call-B"), Content::Call { video: true, result: CallResult::Missed, duration: 0 });
        let c = store.chat(chat).unwrap().unwrap();
        assert_eq!((c.preview.as_str(), c.unread), ("Missed video call", 0));
        // Never unread: nothing to send a receipt for.
        store.mark_read_until(chat, 0).unwrap();
        assert_eq!(store.chat(chat).unwrap().unwrap().unread, 0);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn system_messages_are_never_unread() {
        use crate::info::{Info, InfoKind};
        let dir = std::env::temp_dir().join(format!("kit-test-info-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@g.us";
        store.ensure_chat(chat, Some("G"), ChatKind::Group).unwrap();
        let line = ChatMessage { content: Content::Info(Info::new(InfoKind::Left).targets(vec!["2@lid".into()])), ..text(chat, "I", 20, "") };
        store.insert_message(&line, None).unwrap();
        store.insert_message(&text(chat, "M", 30, "hi"), None).unwrap();
        store.mark_read_until(chat, 10).unwrap();
        assert_eq!(store.chat(chat).unwrap().unwrap().unread, 1);
        assert_eq!(store.unread_incoming(chat).unwrap().into_iter().map(|(id, _)| id).collect::<Vec<_>>(), ["M"]);
        assert_eq!(store.message(chat, "I").unwrap().unwrap().content, line.content);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn resent_copy_fills_a_missing_thumbnail() {
        let dir = std::env::temp_dir().join(format!("kit-test-thumb-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let photo = |thumb: Vec<u8>| ChatMessage {
            content: Content::Image { caption: None, mime: "image/jpeg".into(), width: 10, height: 10, thumbnail: thumb, view_once: false, size: 0 },
            ..text("1@s.whatsapp.net", "P1", 5, "")
        };
        let thumb_of = |s: &Store| match s.message("1@s.whatsapp.net", "P1").unwrap().unwrap().content {
            Content::Image { thumbnail, .. } => thumbnail,
            _ => panic!("not a photo"),
        };
        assert!(store.insert_message(&photo(vec![]), None).unwrap());
        assert!(!store.insert_message(&photo(vec![1, 2, 3]), None).unwrap());
        assert_eq!(thumb_of(&store), vec![1, 2, 3]);
        // One already there stays.
        assert!(!store.insert_message(&photo(vec![9]), None).unwrap());
        assert_eq!(thumb_of(&store), vec![1, 2, 3]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_elsewhere_survives_late_messages() {
        let dir = std::env::temp_dir().join(format!("kit-test-read-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
        let unread = |s: &Store| s.chat(chat).unwrap().unwrap().unread;
        let arrive = |id: &str, ts: i64| {
            store.insert_message(&text(chat, id, ts, "hi"), None).unwrap();
            store.bump_chat(chat, None, "hi", ts, 1).unwrap();
        };
        arrive("A", 50);
        assert_eq!(unread(&store), 1);
        // The phone reads at 100; messages sent before that arrive afterwards
        // (offline catch-up) and stay read, newer ones count.
        store.mark_read_until(chat, 100).unwrap();
        assert_eq!(unread(&store), 0);
        arrive("B", 90);
        assert_eq!(unread(&store), 0);
        arrive("C", 110);
        assert_eq!(unread(&store), 1);
        // An older read receipt changes nothing.
        store.mark_read_until(chat, 80).unwrap();
        assert_eq!(unread(&store), 1);
        store.mark_read_until(chat, 120).unwrap();
        assert_eq!(unread(&store), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unread_incoming_lists_only_the_unread() {
        let dir = std::env::temp_dir().join(format!("kit-test-unread-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
        for (id, ts) in [("OLD", 10), ("A", 50), ("B", 60)] {
            store.insert_message(&text(chat, id, ts, "hi"), None).unwrap();
        }
        let mine = ChatMessage { key: MsgKey { from_me: true, ..text(chat, "MINE", 70, "").key }, ..text(chat, "MINE", 70, "") };
        store.insert_message(&mine, None).unwrap();
        // Nothing unread: no receipts, however old the cache.
        assert!(store.unread_incoming(chat).unwrap().is_empty());
        store.set_chat_flag(chat, ChatFlag::Unread, 2).unwrap();
        let ids: Vec<_> = store.unread_incoming(chat).unwrap().into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["B", "A"]);
        store.mark_read_until(chat, 55).unwrap();
        store.set_chat_flag(chat, ChatFlag::Unread, 2).unwrap();
        let ids: Vec<_> = store.unread_incoming(chat).unwrap().into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["B"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_words_follow_the_language() {
        let dir = std::env::temp_dir().join(format!("kit-test-words-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let chat = "1@s.whatsapp.net";
        store.ensure_chat(chat, None, ChatKind::Direct).unwrap();
        let deleted = ChatMessage { content: Content::Notice { notice: Notice::Deleted }, ..text(chat, "D", 5, "") };
        store.insert_message(&deleted, None).unwrap();
        let m = store.message(chat, "D").unwrap().unwrap();
        assert_eq!(m.content.preview(), "🚫 This message was deleted");
        // Chat previews are kept as data; a chat without messages has none.
        assert_eq!(store.chat(chat).unwrap().unwrap().preview, "");
        let photo = Content::Image { caption: Some("Hi".into()), mime: "image/jpeg".into(), width: 1, height: 1, thumbnail: vec![], view_once: false, size: 0 };
        store.bump_chat(chat, None, &photo.summary().to_stored(), 6, 0).unwrap();
        assert_eq!(store.chat(chat).unwrap().unwrap().preview, "📷 Photo · Hi");
        for s in [Summary::Voice(65), Summary::Photo(None), Summary::Gif(Some("x".into())), Summary::Notice(Notice::Call), Summary::Text("plain".into())] {
            assert_eq!(Summary::from_stored(&s.to_stored()), s);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn call_log_keeps_known_outcomes() {
        let dir = std::env::temp_dir().join(format!("kit-test-calls-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let ring = CallRecord {
            id: "C1".into(),
            peer: "1234@lid".into(),
            from_me: false,
            video: false,
            group: false,
            result: CallResult::Ringing,
            timestamp: 100,
            duration: 0,
        };
        store.upsert_call(&ring).unwrap();
        assert!(store.finish_call("C1", CallResult::Missed, 0, true).unwrap());
        // A later "ringing" report (e.g. the offer replayed) keeps the outcome.
        store.upsert_call(&ring).unwrap();
        assert_eq!(store.call("C1").unwrap().unwrap().result, CallResult::Missed);
        // Only a ringing call takes a guessed outcome.
        assert!(!store.finish_call("C1", CallResult::Failed, 0, true).unwrap());
        // The phone's log completes it.
        store.upsert_call(&CallRecord { result: CallResult::Connected, duration: 42, ..ring.clone() }).unwrap();
        let c = store.call("C1").unwrap().unwrap();
        assert_eq!((c.result, c.duration), (CallResult::Connected, 42));
        store.upsert_call(&CallRecord { id: "C2".into(), timestamp: 200, ..ring }).unwrap();
        let ids: Vec<_> = store.recent_calls(10).unwrap().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["C2", "C1"]);
        // Once the caller's two addresses are known, the call is filed under the LID.
        let old = CallRecord { id: "C0".into(), peer: "4915000@s.whatsapp.net".into(), timestamp: 50, ..c };
        store.upsert_calls(&[old]).unwrap();
        store.set_alias("1234@lid", "4915000@s.whatsapp.net").unwrap();
        assert!(store.recent_calls(10).unwrap().iter().all(|c| c.peer == "1234@lid"));
    }

    #[test]
    fn a_person_is_one_under_every_address() {
        let dir = std::env::temp_dir().join(format!("kit-test-person-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("test.db")).unwrap();
        let (lid, pn) = ("100@lid", "4915550000001@s.whatsapp.net");
        assert_eq!(store.person("4915550000001:7@s.whatsapp.net"), pn);
        assert!(!store.same_person(lid, pn));
        store.set_own("4915550000001:7@s.whatsapp.net");
        assert!(store.is_me(pn) && !store.is_me(lid));
        // Learnt later: from then on both are us.
        store.set_alias(lid, pn).unwrap();
        assert!(store.is_me(pn) && store.is_me("100:3@lid") && !store.is_me("200@lid"));
        assert_eq!((store.person(pn), store.person(lid)), (lid.to_string(), lid.to_string()));
        assert!(store.same_person(lid, "4915550000001:7@s.whatsapp.net") && !store.same_person(lid, "200@lid"));
        assert_eq!(store.kind_of("1@g.us"), ChatKind::Group);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drafts_round_trip() {
        let dir = std::env::temp_dir().join(format!("kit-test-drafts-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        store.set_draft("a@s.whatsapp.net", "line one\nline two").unwrap();
        store.set_draft("b@s.whatsapp.net", "x").unwrap();
        store.set_draft("b@s.whatsapp.net", "  ").unwrap();
        let drafts = store.drafts().unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts["a@s.whatsapp.net"], "line one\nline two");
    }

    #[test]
    fn sticker_list() {
        let dir = std::env::temp_dir().join(format!("kit-test-stickers-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        let r = |hash: &str, path: Option<&str>| StickerRef {
            hash: hash.into(),
            direct_path: path.map(str::to_string),
            media_key: Some(vec![1; 32]),
            enc_sha: Some(vec![2; 32]),
            mime: "image/webp".into(),
            width: 512,
            height: 512,
            file_length: 100,
            lottie: false,
        };
        store.upsert_sticker(&r("A", Some("/old")), false, &[]).unwrap();
        // A reference without a path keeps the known one.
        store.upsert_sticker(&r("A", None), true, &["😀".into()]).unwrap();
        assert_eq!(store.sticker_ref("A").unwrap().unwrap().direct_path.as_deref(), Some("/old"));
        let a = store.sticker("A").unwrap().unwrap();
        assert!(a.animated);
        assert_eq!(a.emojis, ["😀"]);
        // Recents: newest first, only ever later, removable.
        store.upsert_sticker(&r("B", Some("/b")), false, &[]).unwrap();
        store.set_sticker_recent("A", 100).unwrap();
        store.set_sticker_recent("B", 200).unwrap();
        store.set_sticker_recent("B", 50).unwrap();
        // Only those whose file is here.
        assert!(store.recent_stickers(10).unwrap().is_empty());
        store.set_sticker_path("A", "/a.webp").unwrap();
        store.set_sticker_path("B", "/b.webp").unwrap();
        assert_eq!(store.recent_stickers(10).unwrap().iter().map(|s| s.hash.as_str()).collect::<Vec<_>>(), ["B", "A"]);
        store.set_sticker_recent("B", 0).unwrap();
        assert_eq!(store.recent_stickers(10).unwrap().len(), 1);
        store.set_sticker_favourite("B", true, 5).unwrap();
        assert_eq!(store.favourite_stickers().unwrap()[0].hash, "B");
        // A pack and its removal: favourites and recents stay known.
        let pack = StickerPackInfo {
            id: "p".into(),
            name: "Pack".into(),
            publisher: "WhatsApp".into(),
            description: None,
            animated: false,
            tray: vec![],
            tray_id: None,
            installed: true,
        };
        store.save_sticker_pack(&pack, &[(r("C", Some("/c")), vec![]), (r("B", Some("/b2")), vec![])]).unwrap();
        assert_eq!(store.pack_stickers("p").unwrap().iter().map(|s| s.hash.as_str()).collect::<Vec<_>>(), ["C", "B"]);
        assert_eq!(store.sticker_packs().unwrap().len(), 1);
        store.remove_sticker_pack("p").unwrap();
        assert!(store.sticker("C").unwrap().is_none());
        assert!(store.sticker_groups().unwrap().is_empty());
        // Packs named in the files: only of stickers that are ours, and there.
        let of = |id: &str, name: &str| StickerPackOf { id: id.into(), name: name.into(), publisher: String::new() };
        for hash in ["D", "E", "F", "G"] {
            store.upsert_sticker(&r(hash, Some("/x")), false, &[]).unwrap();
        }
        for (hash, pack) in [("A", of("z", "Zebras")), ("D", of("z", "Zebras")), ("E", of("z", "Zebras")), ("F", of("c", "Cats")), ("G", of("d", "Dogs"))] {
            store.set_sticker_pack(hash, &pack).unwrap();
        }
        // Removed above: not grouped again.
        store.set_sticker_pack("B", &of("z", "Zebras")).unwrap();
        store.set_sticker_recent("F", 300).unwrap();
        // F is not here yet, A is.
        assert_eq!(store.sticker_groups().unwrap().iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Zebras"]);
        assert_eq!(store.own_stickers().unwrap().len(), 3);
        for hash in ["A", "B", "D", "F", "G"] {
            store.set_sticker_path(hash, "/file").unwrap();
        }
        assert_eq!(store.sticker_groups().unwrap().iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Cats", "Zebras"]);
        assert_eq!(store.pack_stickers("z").unwrap().iter().map(|s| s.hash.as_str()).collect::<Vec<_>>(), ["A", "D"]);
        assert!(store.sticker_packs().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lists_favourites_and_status_audience() {
        let dir = std::env::temp_dir().join(format!("kit-test-lists-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        store.ensure_chat("1@s.whatsapp.net", Some("One"), ChatKind::Direct).unwrap();
        store.ensure_chat("2@g.us", Some("Two"), ChatKind::Group).unwrap();
        store.upsert_list("101", "Family", 0, 0, 5).unwrap();
        store.upsert_list("3", "Business label", 0, 0, 0).unwrap();
        store.set_list_member("101", "2@g.us", true).unwrap();
        let lists = store.lists().unwrap();
        assert_eq!(lists.len(), 1, "only CUSTOM lists are user lists");
        assert_eq!(lists[0].chats, vec!["2@g.us".to_string()]);
        assert_eq!(store.max_list_id().unwrap(), 101);
        store.set_favourites(&["1@s.whatsapp.net".into()]).unwrap();
        assert_eq!(store.favourites().unwrap(), vec!["1@s.whatsapp.net".to_string()]);
        store.record_status("S1", &["1@s.whatsapp.net".into()]).unwrap();
        assert_eq!(store.status_audience("S1").unwrap(), vec!["1@s.whatsapp.net".to_string()]);
        store.insert_message(&text("2@g.us", "old", 5, "a"), None).unwrap();
        store.insert_message(&text("2@g.us", "new", 9, "b"), None).unwrap();
        assert_eq!(store.oldest_message("2@g.us").unwrap().map(|o| o.0), Some("old".into()));
        store.delete_list("101").unwrap();
        assert!(store.lists().unwrap().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn lid_alias_names_and_merge() {
        let dir = std::env::temp_dir().join(format!("kit-test-alias-{}", std::process::id()));
        let store = Store::open(&dir.join("t.db")).unwrap();
        store.set_contact_name("4915000@s.whatsapp.net", Some("Robin"), None).unwrap();
        assert_eq!(store.display_name("777@lid"), "Unknown contact");
        // libphonenumber's international format, with each country's grouping.
        assert_eq!(format_phone("4915712345678"), "+49 1571 2345678");
        assert_eq!(format_phone("12025550123"), "+1 202-555-0123");
        assert_eq!(format_phone("971501234567"), "+971 50 123 4567");
        assert!(store.set_alias("777:3@lid", "4915000@s.whatsapp.net").unwrap());
        assert!(!store.set_alias("777@lid", "4915000@s.whatsapp.net").unwrap());
        assert_eq!(store.display_name("777@lid"), "Robin");
        assert_eq!(store.alias_of("4915000@s.whatsapp.net").as_deref(), Some("777@lid"));
        store.ensure_chat("4915000@s.whatsapp.net", None, ChatKind::Direct).unwrap();
        store.ensure_chat("777@lid", None, ChatKind::Direct).unwrap();
        store.insert_message(&text("4915000@s.whatsapp.net", "a", 1, "old"), None).unwrap();
        store.insert_message(&text("777@lid", "b", 2, "new"), None).unwrap();
        assert!(store.merge_chat("4915000@s.whatsapp.net", "777@lid").unwrap());
        assert_eq!(store.messages("777@lid", 10, None).unwrap().len(), 2);
        assert!(store.chat("4915000@s.whatsapp.net").unwrap().is_none());
        store.set_contact_name("888@lid", None, Some("Push")).unwrap();
        store.set_alias("888@lid", "4916000@s.whatsapp.net").unwrap();
        // Not in the address book: the phone number, the push name beside it for senders.
        assert_eq!(store.display_name("4916000@s.whatsapp.net"), "+49 16000");
        assert_eq!(store.display_name("888@lid"), "+49 16000");
        assert_eq!(store.sender_label("888@lid"), "+49 16000 ~Push");
        store.set_contact_name("555@lid", None, Some("Hidden")).unwrap();
        assert_eq!(store.display_name("555@lid"), "~Hidden");
        assert_eq!(store.sender_label("555@lid"), "~Hidden");
        assert_eq!(store.display_name("999@lid"), "Unknown contact");
        assert_eq!(store.lids_without_alias().unwrap(), vec!["555@lid".to_string()]);
        store.set_alias("999@lid", "4917000@s.whatsapp.net").unwrap();
        assert_eq!(store.display_name("999@lid"), "+49 17000");
        assert_eq!(store.sender_label("777@lid"), "Robin");
        // Groups in common: found under either address of the person.
        store.ensure_chat("g1@g.us", Some("Climbing"), ChatKind::Group).unwrap();
        store.set_group_members("g1@g.us", &["4915000@s.whatsapp.net".into(), "me@s.whatsapp.net".into()]).unwrap();
        assert_eq!(store.groups_in_common("777@lid").unwrap().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Climbing"]);
        assert_eq!(store.group_member_count("g1@g.us"), 2);
        // A hidden number WhatsApp sends for strangers is never taken as a name.
        assert!(service().is_placeholder("+49∙∙∙∙∙∙∙∙∙81"));
        assert!(!service().is_placeholder("+49 1512 3456789"));
        store.set_contact_name("444@lid", Some("+49∙∙∙∙∙∙81"), None).unwrap();
        assert_eq!(store.display_name("444@lid"), "Unknown contact");
        std::fs::remove_dir_all(dir).ok();
    }
}
