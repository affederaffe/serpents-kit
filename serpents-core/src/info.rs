//! System messages: the lines between messages that say what happened to the
//! chat itself (who joined or left, who changed the name, that disappearing
//! messages were turned on, …).
//!
//! They are kept as data ([`Info`]): who did it, to whom, and the new value.
//! Names and words are filled in when shown, so a contact saved later, or
//! another language, shows up in old lines too.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::fl;

/// Marks the account itself where its address is not known (own actions in
/// the history).
pub const ME: &str = "me";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub kind: InfoKind,
    /// Who did it, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// To whom: members added, removed, made admin, …
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    /// A new name, a timer in seconds, `on`/`off`, …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// Everything there is a line for in the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InfoKind {
    // Members.
    Created,
    Added,
    Removed,
    Left,
    JoinedByLink,
    Promoted,
    Demoted,
    ChangedNumber,
    InviteSent,
    JoinedByInvite,
    JoinRequested,
    AddRequested,
    MembersChanged,
    // The group.
    Subject,
    Picture,
    PictureRemoved,
    Description,
    Deleted,
    InviteLinkReset,
    InviteLinkLocked,
    InviteLinkUnlocked,
    /// Only admins may edit the group's info (`value` `on`), or all members.
    EditInfo,
    /// Only admins may send messages (`value` `on`), or all members.
    SendMessages,
    OnlyAdminsCanSend,
    FrequentlyForwarded,
    MembershipApproval,
    /// `value`: `admin_add` or `all_member_add`.
    MemberAddMode,
    AdminReports,
    Suspended,
    Unsuspended,
    // Disappearing messages: `value` is the timer in seconds, 0 = off.
    Disappearing,
    KeepInChat,
    /// Someone pinned a message.
    PinnedMessage,
    // Communities.
    CommunityCreated,
    AddedToCommunity,
    RemovedFromCommunity,
    /// `targets`: the groups added.
    CommunityGroupsAdded,
    CommunityGroupsRemoved,
    CommunityDeactivated,
    JoinedFromCommunity,
    CommunityPromoted,
    CommunityDemoted,
    CommunityOwner,
    /// `value` `on`: every member may add groups.
    NonAdminGroups,
    AutoAddDisabled,
    // Direct chats and security.
    Encrypted,
    EncryptedNow,
    SecurityCode,
    NumberChanged,
    Blocked,
    /// `value`: `voice`, `video`, `group_voice` or `group_video`.
    MissedCall,
    /// Text the server words itself (`value`).
    Notice,
}

impl InfoKind {
    /// Those that are only worth a line in the chat: they do not bring it up in the chat
    /// list, where the last message before them stays.
    pub const QUIET: [InfoKind; 7] = [
        InfoKind::ChangedNumber,
        InfoKind::NumberChanged,
        InfoKind::Picture,
        InfoKind::PictureRemoved,
        InfoKind::SecurityCode,
        InfoKind::Encrypted,
        InfoKind::EncryptedNow,
    ];

    pub fn is_quiet(self) -> bool {
        Self::QUIET.contains(&self)
    }
}

/// What wording a line needs that it does not carry: names and who "you" is.
pub struct InfoContext<'a> {
    pub name: &'a dyn Fn(&str) -> String,
    pub is_me: &'a dyn Fn(&str) -> bool,
    /// The chat is a community (its announcements group says "community").
    pub community: bool,
}

impl Info {
    pub fn new(kind: InfoKind) -> Self {
        Self { kind, actor: None, targets: vec![], value: None }
    }

    pub fn actor(mut self, actor: Option<String>) -> Self {
        self.actor = actor.filter(|a| !a.is_empty());
        self
    }

    pub fn targets(mut self, targets: Vec<String>) -> Self {
        self.targets = targets;
        self
    }

    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    /// Everyone the line names.
    pub fn people(&self) -> impl Iterator<Item = &String> {
        self.actor.iter().chain(&self.targets)
    }

    /// The line, worded.
    pub fn text(&self, cx: &InfoContext) -> String {
        let me = |j: &str| j == ME || (cx.is_me)(j);
        // me / other / none: who did it.
        let who = match self.actor.as_deref() {
            Some(a) if me(a) => "me",
            Some(_) => "other",
            None => "none",
        };
        let actor = self.actor.as_deref().map(|a| (cx.name)(a)).unwrap_or_default();
        let others: Vec<&String> = self.targets.iter().filter(|t| !me(t)).collect();
        let names = join_names(&others.iter().map(|t| (cx.name)(t)).collect::<Vec<_>>());
        // The line is about us alone.
        let target = if !self.targets.is_empty() && others.is_empty() { "me" } else { "other" };
        let count = self.targets.len().max(1) as i64;
        let value = self.value.clone().unwrap_or_default();
        let on = if matches!(value.as_str(), "on" | "true" | "1") { "on" } else { "off" };
        let place = if cx.community { "community" } else { "group" };
        let named = if value.trim().is_empty() { "no" } else { "yes" };
        use InfoKind::*;
        match self.kind {
            Created => fl!("info-created", who = who, actor = actor, value = value, named = named),
            Added if self.actor.is_none() || (self.targets.len() == 1 && self.actor.as_ref() == self.targets.first()) => {
                fl!("info-joined", target = target, names = names)
            }
            Added => fl!("info-added", who = who, actor = actor, target = target, names = names),
            Removed => fl!("info-removed", who = who, actor = actor, target = target, names = names),
            Left => fl!("info-left", target = target, names = names),
            JoinedByLink => fl!("info-joined-by-link", target = target, names = names),
            Promoted => fl!("info-promoted", target = target, names = names, count = count),
            Demoted => fl!("info-demoted", target = target, names = names, count = count),
            ChangedNumber => fl!("info-changed-number", actor = actor),
            InviteSent => fl!("info-invite-sent", names = names),
            JoinedByInvite => fl!("info-joined-by-invite", names = names),
            JoinRequested => fl!("info-join-requested", actor = actor),
            AddRequested => fl!("info-add-requested", actor = actor, names = names),
            MembersChanged => fl!("info-members-changed", place = place),
            Subject => fl!("info-subject", who = who, actor = actor, value = value, place = place),
            Picture => fl!("info-picture", who = who, actor = actor),
            PictureRemoved => fl!("info-picture-removed", who = who, actor = actor),
            Description => fl!("info-description", who = who, actor = actor, place = place),
            Deleted => fl!("info-deleted", place = place),
            InviteLinkReset => fl!("info-invite-link-reset", who = who, actor = actor),
            InviteLinkLocked => fl!("info-invite-link-locked"),
            InviteLinkUnlocked => fl!("info-invite-link-unlocked"),
            EditInfo => fl!("info-edit-info", who = who, actor = actor, on = on),
            SendMessages => fl!("info-send-messages", who = who, actor = actor, on = on),
            OnlyAdminsCanSend => fl!("info-only-admins-can-send"),
            FrequentlyForwarded => fl!("info-frequently-forwarded", who = who, actor = actor, on = on),
            MembershipApproval => fl!("info-membership-approval", who = who, actor = actor, on = on),
            MemberAddMode => fl!(
                "info-member-add-mode",
                who = who,
                actor = actor,
                mode = if value == "admin_add" { "admins" } else { "all" }
            ),
            AdminReports => fl!("info-admin-reports", who = who, actor = actor, on = on),
            Suspended => fl!("info-suspended", service = crate::service::get().name()),
            Unsuspended => fl!("info-unsuspended"),
            Disappearing => {
                let seconds: u64 = value.parse().unwrap_or(0);
                if seconds == 0 {
                    fl!("info-disappearing-off", who = who, actor = actor)
                } else {
                    fl!("info-disappearing-on", who = who, actor = actor, duration = duration(seconds))
                }
            }
            KeepInChat => fl!("info-keep-in-chat"),
            PinnedMessage => fl!("info-pinned-message", who = who, actor = actor),
            CommunityCreated => fl!("info-community-created", who = who, actor = actor, value = value, named = named),
            AddedToCommunity => fl!("info-added-to-community", who = who, actor = actor, value = value, named = named),
            RemovedFromCommunity => fl!("info-removed-from-community", who = who, actor = actor, value = value, named = named),
            CommunityGroupsAdded => fl!("info-community-groups-added", who = who, actor = actor, count = count),
            CommunityGroupsRemoved => fl!("info-community-groups-removed", who = who, actor = actor, count = count),
            CommunityDeactivated => fl!("info-community-deactivated"),
            JoinedFromCommunity => fl!("info-joined-from-community", target = target, names = names),
            CommunityPromoted => fl!("info-community-promoted", target = target, names = names),
            CommunityDemoted => fl!("info-community-demoted", target = target, names = names),
            CommunityOwner => fl!("info-community-owner", target = target, names = names),
            NonAdminGroups => fl!("info-non-admin-groups", on = on),
            AutoAddDisabled => fl!("info-auto-add-disabled"),
            Encrypted => fl!("info-encrypted"),
            EncryptedNow => fl!("info-encrypted-now"),
            SecurityCode => fl!("info-security-code", names = names, count = count),
            NumberChanged => fl!("info-number-changed", actor = actor, names = names),
            Blocked => fl!("info-blocked", on = on),
            MissedCall => fl!("info-missed-call", kind = if value.is_empty() { "voice" } else { value.as_str() }),
            Notice => value,
        }
    }

    /// The names the line needs, to word it without the address book (the
    /// chat list's summary); `true` marks the account itself.
    pub fn names(&self, cx: &InfoContext) -> BTreeMap<String, (String, bool)> {
        self.people().map(|j| (j.clone(), ((cx.name)(j), j == ME || (cx.is_me)(j)))).collect()
    }
}

/// "Anna", "Anna and Ben", "Anna, Ben and Carl".
fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => fl!("info-names-and", first = rest.join(", "), last = last.clone()),
    }
}

/// A disappearing-message timer: "24 hours", "7 days", "90 days".
fn duration(seconds: u64) -> String {
    match seconds {
        s if s % 86_400 == 0 => {
            let count = (s / 86_400) as i64;
            fl!("info-days", count = count)
        }
        s if s % 3_600 == 0 => {
            let count = (s / 3_600) as i64;
            fl!("info-hours", count = count)
        }
        s if s % 60 == 0 => {
            let count = (s / 60) as i64;
            fl!("info-minutes", count = count)
        }
        s => {
            let count = s as i64;
            fl!("info-seconds", count = count)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx<'a>(name: &'a dyn Fn(&str) -> String, is_me: &'a dyn Fn(&str) -> bool) -> InfoContext<'a> {
        InfoContext { name, is_me, community: false }
    }

    #[test]
    fn lines_are_worded() {
        let name = |j: &str| j.split('@').next().unwrap_or_default().to_string();
        let is_me = |j: &str| j == "anna@lid";
        let cx = cx(&name, &is_me);
        let text = |i: Info| i.text(&cx);
        let add = |actor: &str, targets: &[&str]| Info::new(InfoKind::Added).actor(Some(actor.into())).targets(targets.iter().map(|t| t.to_string()).collect());
        assert_eq!(text(add("anna@lid", &["ben@lid"])), "You added ben");
        assert_eq!(text(add("ben@lid", &["anna@lid"])), "ben added you");
        assert_eq!(text(add("ben@lid", &["carl@lid", "dora@lid", "emil@lid"])), "ben added carl, dora and emil");
        assert_eq!(text(add("ben@lid", &["ben@lid"])), "ben joined");
        assert_eq!(text(Info::new(InfoKind::Left).targets(vec!["anna@lid".into()])), "You left");
        assert_eq!(text(Info::new(InfoKind::Promoted).targets(vec!["ben@lid".into(), "carl@lid".into()])), "ben and carl are now admins");
        assert_eq!(text(Info::new(InfoKind::Subject).actor(Some(ME.into())).value("Hiking")), "You changed the group name to “Hiking”");
        assert_eq!(
            text(Info::new(InfoKind::Disappearing).actor(Some("ben@lid".into())).value("604800")),
            "ben turned on disappearing messages: new messages disappear after 7 days"
        );
        assert_eq!(text(Info::new(InfoKind::Disappearing).value("0")), "Disappearing messages were turned off");
        let community = InfoContext { community: true, ..cx };
        assert_eq!(Info::new(InfoKind::Description).actor(Some("ben@lid".into())).text(&community), "ben changed the community description");
    }
}
