//! The tables of the local database as Diesel sees them. They are created by the files in
//! `serpents-core/migrations`; keep both in step.

diesel::table! {
    chats (jid) {
        jid -> Text,
        name -> Text,
        kind -> Text,
        preview -> Text,
        last_ts -> BigInt,
        unread -> BigInt,
        pinned -> BigInt,
        archived -> Bool,
        muted_until -> BigInt,
        favourite -> Bool,
        locked -> Bool,
        ephemeral -> BigInt,
        parent -> Nullable<Text>,
        read_ts -> BigInt,
        background -> Nullable<Text>,
        preview_sender -> Nullable<Text>,
        request -> Bool,
    }
}

diesel::table! {
    messages (chat, id) {
        chat -> Text,
        id -> Text,
        from_me -> Bool,
        sender -> Nullable<Text>,
        sender_name -> Text,
        ts -> BigInt,
        body -> Text,
        raw -> Nullable<Binary>,
        status -> Integer,
        starred -> Bool,
        pinned -> Bool,
        edited -> Bool,
        revoked -> Bool,
        media_path -> Nullable<Text>,
        expires_after -> BigInt,
        expires_at -> BigInt,
    }
}

diesel::table! {
    reactions (chat, id, sender) {
        chat -> Text,
        id -> Text,
        sender -> Text,
        emoji -> Text,
    }
}

diesel::table! {
    receipts (chat, id, who) {
        chat -> Text,
        id -> Text,
        who -> Text,
        delivered -> BigInt,
        read -> BigInt,
        played -> BigInt,
    }
}

diesel::table! {
    poll_votes (chat, id, voter) {
        chat -> Text,
        id -> Text,
        voter -> Text,
        options -> Text,
    }
}

diesel::table! {
    stickers (hash) {
        hash -> Text,
        direct_path -> Nullable<Text>,
        media_key -> Nullable<Binary>,
        enc_sha -> Nullable<Binary>,
        mime -> Text,
        width -> Integer,
        height -> Integer,
        file_length -> BigInt,
        animated -> Bool,
        lottie -> Bool,
        favourite -> Bool,
        favourite_ts -> BigInt,
        recent_ts -> BigInt,
        pack -> Nullable<Text>,
        pack_pos -> Integer,
        emojis -> Text,
        path -> Nullable<Text>,
    }
}

diesel::table! {
    sticker_packs (id) {
        id -> Text,
        name -> Text,
        publisher -> Text,
        description -> Nullable<Text>,
        animated -> Bool,
        tray -> Nullable<Binary>,
        installed -> BigInt,
    }
}

diesel::table! {
    group_members (grp, member) {
        grp -> Text,
        member -> Text,
    }
}

diesel::table! {
    history_complete (chat) {
        chat -> Text,
    }
}

diesel::table! {
    lists (id) {
        id -> Text,
        name -> Text,
        color -> Integer,
        order_index -> Integer,
        list_type -> Integer,
    }
}

diesel::table! {
    list_members (list_id, chat) {
        list_id -> Text,
        chat -> Text,
    }
}

diesel::table! {
    status_posts (id) {
        id -> Text,
        audience -> Text,
    }
}

diesel::table! {
    jid_alias (lid) {
        lid -> Text,
        pn -> Text,
    }
}

diesel::table! {
    avatars (jid) {
        jid -> Text,
        picture_id -> Nullable<Text>,
        path -> Nullable<Text>,
        checked_at -> BigInt,
    }
}

diesel::table! {
    contacts (jid) {
        jid -> Text,
        name -> Nullable<Text>,
        push_name -> Nullable<Text>,
        masked_number -> Nullable<Text>,
    }
}

diesel::table! {
    notes (key) {
        key -> Text,
        value -> Text,
    }
}

diesel::table! {
    drafts (chat) {
        chat -> Text,
        text -> Text,
    }
}

diesel::table! {
    calls (id) {
        id -> Text,
        peer -> Text,
        from_me -> Bool,
        video -> Bool,
        grp -> Bool,
        result -> Text,
        ts -> BigInt,
        duration -> BigInt,
    }
}

diesel::allow_tables_to_appear_in_same_query!(chats, messages, reactions, receipts, poll_votes, stickers, sticker_packs, group_members, history_complete, lists, list_members, status_posts, jid_alias, avatars, contacts, notes, drafts, calls);
