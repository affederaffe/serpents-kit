-- The tables. Changed in place while the kit is in development; see "Database" in
-- the README.
CREATE TABLE chats (
    jid          TEXT PRIMARY KEY,
    name         TEXT NOT NULL DEFAULT '',
    kind         TEXT NOT NULL DEFAULT 'direct',
    preview      TEXT NOT NULL DEFAULT '',
    last_ts      INTEGER NOT NULL DEFAULT 0,
    unread       INTEGER NOT NULL DEFAULT 0,
    pinned       INTEGER NOT NULL DEFAULT 0, -- when (in ms); 0: not pinned
    archived     INTEGER NOT NULL DEFAULT 0,
    muted_until  INTEGER NOT NULL DEFAULT 0,
    favourite    INTEGER NOT NULL DEFAULT 0,
    locked       INTEGER NOT NULL DEFAULT 0,
    ephemeral    INTEGER NOT NULL DEFAULT 0,
    parent       TEXT,
    read_ts      INTEGER NOT NULL DEFAULT 0, -- read (here or on another device) up to this time
    background   TEXT,               -- its own background picture, a file in the data directory
    preview_sender TEXT,             -- in a group: who wrote `preview` (an address, "me" for us);
                                     -- NULL for system messages and calls
    request      INTEGER NOT NULL DEFAULT 0 -- from someone we have not agreed to talk to yet
);
CREATE TABLE messages (
    chat         TEXT NOT NULL,
    id           TEXT NOT NULL,
    from_me      INTEGER NOT NULL,
    sender       TEXT,
    sender_name  TEXT NOT NULL DEFAULT '',
    ts           INTEGER NOT NULL,
    body         TEXT NOT NULL,      -- JSON: Content + quote + flags; calls have a line too (see call_line_id)
    raw          BLOB,               -- encoded wa::Message
    status       INTEGER NOT NULL DEFAULT 1,
    starred      INTEGER NOT NULL DEFAULT 0,
    pinned       INTEGER NOT NULL DEFAULT 0,
    edited       INTEGER NOT NULL DEFAULT 0,
    revoked      INTEGER NOT NULL DEFAULT 0,
    media_path   TEXT,
    expires_after INTEGER NOT NULL DEFAULT 0, -- disappears so many seconds after it was read (or sent); 0: stays
    expires_at   INTEGER NOT NULL DEFAULT 0, -- when that is; 0: not read yet
    PRIMARY KEY (chat, id)
);
CREATE INDEX messages_by_time ON messages(chat, ts);
CREATE INDEX messages_by_id ON messages(id);
CREATE INDEX messages_by_end ON messages(expires_at) WHERE expires_at > 0;
CREATE TABLE reactions (
    chat   TEXT NOT NULL,
    id     TEXT NOT NULL,
    sender TEXT NOT NULL,
    emoji  TEXT NOT NULL,
    PRIMARY KEY (chat, id, sender)
);
CREATE TABLE receipts (              -- who got and read a message of ours
    chat      TEXT NOT NULL,
    id        TEXT NOT NULL,
    who       TEXT NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0, -- when; 0: not (known)
    read      INTEGER NOT NULL DEFAULT 0,
    played    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chat, id, who)
);
CREATE TABLE poll_votes (
    chat   TEXT NOT NULL,
    id     TEXT NOT NULL,
    voter  TEXT NOT NULL,
    options TEXT NOT NULL,           -- JSON array of option names
    PRIMARY KEY (chat, id, voter)
);
CREATE TABLE stickers (
    hash         TEXT PRIMARY KEY,   -- base64 SHA-256 of the file
    direct_path  TEXT,
    media_key    BLOB,
    enc_sha      BLOB,
    mime         TEXT NOT NULL DEFAULT 'image/webp',
    width        INTEGER NOT NULL DEFAULT 0,
    height       INTEGER NOT NULL DEFAULT 0,
    file_length  INTEGER NOT NULL DEFAULT 0,
    animated     INTEGER NOT NULL DEFAULT 0,
    lottie       INTEGER NOT NULL DEFAULT 0,
    favourite    INTEGER NOT NULL DEFAULT 0,
    favourite_ts INTEGER NOT NULL DEFAULT 0,
    recent_ts    INTEGER NOT NULL DEFAULT 0,  -- last sent by us; 0 = not a recent
    pack         TEXT,
    pack_pos     INTEGER NOT NULL DEFAULT 0,
    emojis       TEXT NOT NULL DEFAULT '',
    path         TEXT
);
CREATE INDEX stickers_by_pack ON stickers(pack, pack_pos);
CREATE TABLE sticker_packs (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    publisher   TEXT NOT NULL DEFAULT '',
    description TEXT,
    animated    INTEGER NOT NULL DEFAULT 0,
    tray        BLOB,
    installed   INTEGER NOT NULL DEFAULT 0  -- time it was added
);
CREATE TABLE group_members (
    grp    TEXT NOT NULL,            -- group JID
    member TEXT NOT NULL,            -- bare member JID (LID or phone number)
    PRIMARY KEY (grp, member)
);
CREATE INDEX group_members_by_member ON group_members(member);
CREATE TABLE history_complete (
    chat TEXT PRIMARY KEY            -- the phone has nothing older than what is cached
);
CREATE TABLE lists (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    color       INTEGER NOT NULL DEFAULT 0,
    order_index INTEGER NOT NULL DEFAULT 0,
    list_type   INTEGER NOT NULL DEFAULT 5
);
CREATE TABLE list_members (
    list_id TEXT NOT NULL,
    chat    TEXT NOT NULL,
    PRIMARY KEY (list_id, chat)
);
CREATE TABLE status_posts (
    id       TEXT PRIMARY KEY,
    audience TEXT NOT NULL            -- JSON array of JIDs
);
CREATE TABLE jid_alias (
    lid TEXT PRIMARY KEY,               -- the address chats are filed under
    pn  TEXT NOT NULL                   -- the phone number's address
);
CREATE INDEX jid_alias_pn ON jid_alias(pn);
CREATE TABLE avatars (
    jid        TEXT PRIMARY KEY,
    picture_id TEXT,
    path       TEXT,
    checked_at INTEGER NOT NULL
);
CREATE TABLE contacts (
    jid        TEXT PRIMARY KEY,
    name       TEXT,
    push_name  TEXT,
    masked_number TEXT               -- "+49∙∙∙∙∙∙∙∙∙81": shown while the service keeps the full one back
);
CREATE TABLE notes (               -- what a backend keeps for itself
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE drafts (
    chat TEXT PRIMARY KEY,
    text TEXT NOT NULL
);
CREATE TABLE calls (
    id        TEXT PRIMARY KEY,
    peer      TEXT NOT NULL,     -- the other person (or the group, for group calls)
    from_me   INTEGER NOT NULL,
    video     INTEGER NOT NULL DEFAULT 0,
    grp       INTEGER NOT NULL DEFAULT 0,
    result    TEXT NOT NULL,     -- CallResult as text
    ts        INTEGER NOT NULL,
    duration  INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX calls_by_time ON calls(ts);
