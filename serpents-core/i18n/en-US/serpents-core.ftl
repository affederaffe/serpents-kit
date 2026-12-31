# English text of serpents-core. Copy this file to i18n/<language>/ to translate it.

## error.rs: who is at fault, in one short sentence (at most 60 characters:
## a toast has one line). No technical words; those are for the log.
error-offline = No connection to { $service }. Check your internet.
error-not-linked = { $app } isn’t linked to your phone.
error-elsewhere = Disconnected: { $app } is open somewhere else.
error-no-answer = { $service } isn’t answering. Try again in a moment.
error-service-down = { $service } has a problem right now. Try again later.
error-refused = { $service } didn’t accept this.
error-not-allowed = { $service } doesn’t allow you to do this.
error-not-found = { $service } can’t find this. It may no longer exist.
error-too-many = { $service } says that was too often. Wait a while.
error-banned = { $service } has blocked your account for some time.
error-only-admin = You are the only admin. Make someone else admin first.
error-pins-full = No more chats can be pinned. Unpin another one first.
error-name = Your name cannot be empty.
error-username = Usernames need 3 to 32 letters or digits, a letter first.
error-username-taken = This username is not available. Try another one.
error-changed = Someone else just changed this. Try again.
error-sticker-store = { $service }’s sticker store isn’t working right now.
error-media-expired = This file is no longer on { $service }’s servers.
error-recipient = This person’s devices can’t be reached right now.
error-phone-silent = Your phone isn’t answering. Open { $service } on it.
error-phone-lost-file = Your phone no longer has this file.
error-phone-failed = Your phone couldn’t send this file again.
error-phone-damaged-file = Your phone sent a damaged copy. Try to open it there.
error-number = This isn’t a valid phone number.
error-number-refused = { $service } didn’t accept this number. Check it or wait.
error-code-shown = You already have a code. Use it, or wait a while.
error-list-name = Give the list a name.
error-status-file = Choose a photo or an MP4 video.
error-status-too-long = Choose a video of up to 30 seconds.
error-status-off = Stories are off. Turn them on in { $service } on your phone.
error-nobody-chosen = Nobody would see this. Choose a list with people on it.
error-gif-file = Choose a short MP4 video to send as a GIF.
error-picture = This picture is damaged or in an unknown format.
error-picture-too-large = This picture is too large (at most 20 MB).
error-picture-format = Choose a JPEG, PNG or WebP picture.
error-theme-file = This isn’t a working { $app } theme.
error-theme-picture = The theme’s picture is missing beside its file.
error-call-over = This call is already over.
error-message-gone = This message is no longer in { $app }.
error-message-incomplete = This message arrived incomplete.
error-disk-full = Your disk is full.
error-file-gone = This file no longer exists on your computer.
error-file-denied = Your computer doesn’t let { $app } use this file.
error-file = Your computer couldn’t read or save this file.
error-saved-data = { $app } can’t read or save its data on this computer.
error-keyring = { $app } needs your desktop’s password storage, unlocked.
error-sound = Your computer’s microphone or speakers don’t work.
error-app = Something went wrong in { $app }.

## model.rs
preview-photo = 📷 Photo
preview-gif = GIF
preview-video = 🎥 Video
preview-voice-message = 🎤 Voice message ({ $duration })
preview-audio = 🎵 Audio
preview-sticker = Sticker
preview-location = Location
preview-story = { $stories ->
    [yes] Story
   *[no] Status
    }
preview-unsupported = Unsupported message
preview-view-once = { $kind ->
    [photo] View-once photo
    [video] View-once video
    [voice] View-once voice message
   *[other] View-once message
}
privacy-last-seen = Last seen
privacy-online = Online
privacy-profile-photo = Profile photo
privacy-about = About
privacy-groups = Who can add me to groups
privacy-read-receipts = Read receipts
privacy-calls = Who can call me
privacy-messages = Who can message me
privacy-everyone = Everyone
privacy-my-contacts = My contacts
privacy-nobody = Nobody
privacy-my-contacts-except = My contacts except…
privacy-same-as-last-seen = Same as last seen
privacy-known-numbers = Known numbers
privacy-other = Other

## client.rs
you = You
message-deleted = 🚫 This message was deleted
you-deleted-message = 🚫 You deleted this message

## convert.rs
group-invitation = Group invitation: { $name }
call-message = 📞 Call

## store.rs
unknown-contact = Unknown contact
unknown-group = Unknown group
unknown-channel = Unknown channel

## info.rs: system messages. $who / $target: me, other or none (not known).
info-names-and = { $first } and { $last }
info-created = { $who ->
    [me] { $named ->
            [yes] You created the group “{ $value }”
            *[no] You created this group
        }
    [other] { $named ->
            [yes] { $actor } created the group “{ $value }”
            *[no] { $actor } created this group
        }
   *[none] { $named ->
           [yes] The group “{ $value }” was created
           *[no] This group was created
       }
}
info-joined = { $target ->
    [me] You joined
   *[other] { $names } joined
}
info-added = { $who ->
    [me] You added { $names }
    [other] { $target ->
        [me] { $actor } added you
       *[other] { $actor } added { $names }
    }
   *[none] { $target ->
        [me] You were added
       *[other] { $names } was added
    }
}
info-removed = { $who ->
    [me] You removed { $names }
    [other] { $target ->
        [me] { $actor } removed you
       *[other] { $actor } removed { $names }
    }
   *[none] { $target ->
        [me] You were removed
       *[other] { $names } was removed
    }
}
info-left = { $target ->
    [me] You left
   *[other] { $names } left
}
info-joined-by-link = { $target ->
    [me] You joined using this group’s invite link
   *[other] { $names } joined using this group’s invite link
}
info-promoted = { $target ->
    [me] You’re now an admin
   *[other] { $count ->
        [one] { $names } is now an admin
       *[other] { $names } are now admins
    }
}
info-demoted = { $target ->
    [me] You’re no longer an admin
   *[other] { $count ->
        [one] { $names } is no longer an admin
       *[other] { $names } are no longer admins
    }
}
info-changed-number = { $actor } changed their phone number to a new number
info-invite-sent = You invited { $names } to join
info-joined-by-invite = { $names } joined using your invite
info-join-requested = { $actor } asked to join
info-add-requested = { $actor } asked to add { $names }
info-members-changed = { $place ->
    [community] Community members have changed
   *[group] Group members have changed
}
info-subject = { $who ->
    [me] You changed the { $place ->
            [community] community
            *[group] group
        } name to “{ $value }”
    [other] { $actor } changed the { $place ->
            [community] community
            *[group] group
        } name to “{ $value }”
   *[none] The { $place ->
           [community] community
           *[group] group
       } name was changed to “{ $value }”
}
info-picture = { $who ->
    [me] You changed this group’s icon
    [other] { $actor } changed this group’s icon
   *[none] This group’s icon was changed
}
info-picture-removed = { $who ->
    [me] You deleted this group’s icon
    [other] { $actor } deleted this group’s icon
   *[none] This group’s icon was deleted
}
info-description = { $who ->
    [me] You changed the { $place ->
            [community] community
            *[group] group
        } description
    [other] { $actor } changed the { $place ->
            [community] community
            *[group] group
        } description
   *[none] The { $place ->
           [community] community
           *[group] group
       } description was changed
}
info-deleted = { $place ->
    [community] This community is no longer available
   *[group] This group has ended
}
info-invite-link-reset = { $who ->
    [me] You reset this group’s invite link
    [other] { $actor } reset this group’s invite link
   *[none] This group’s invite link was reset
}
info-invite-link-locked = Invite via link became unavailable
info-invite-link-unlocked = Invite via link became available again
info-edit-info = { $on ->
    [on] { $who ->
        [me] You changed the settings so only admins can edit the group settings
        [other] { $actor } changed the settings so only admins can edit the group settings
       *[none] Only admins can edit the group settings now
    }
   *[off] { $who ->
        [me] You changed the settings so all members can edit the group settings
        [other] { $actor } changed the settings so all members can edit the group settings
       *[none] All members can edit the group settings now
    }
}
info-send-messages = { $on ->
    [on] { $who ->
        [me] You allowed only admins to send messages to this group
        [other] { $actor } allowed only admins to send messages to this group
       *[none] Only admins can send messages to this group now
    }
   *[off] { $who ->
        [me] You allowed all members to send messages to this group
        [other] { $actor } allowed all members to send messages to this group
       *[none] All members can send messages to this group now
    }
}
info-only-admins-can-send = Only admins can message this group
info-frequently-forwarded = { $on ->
    [on] { $who ->
        [me] You changed this group’s settings to not allow messages that have been forwarded many times
        [other] { $actor } changed this group’s settings to not allow messages that have been forwarded many times
       *[none] Messages that have been forwarded many times are no longer allowed in this group
    }
   *[off] { $who ->
        [me] You changed this group’s settings to allow messages that have been forwarded many times
        [other] { $actor } changed this group’s settings to allow messages that have been forwarded many times
       *[none] Messages that have been forwarded many times are allowed in this group again
    }
}
info-membership-approval = { $on ->
    [on] { $who ->
        [me] You turned on admin approval to join this group
        [other] { $actor } turned on admin approval to join this group
       *[none] New members need admin approval to join this group
    }
   *[off] { $who ->
        [me] You turned off admin approval to join this group
        [other] { $actor } turned off admin approval to join this group
       *[none] Admin approval to join this group was turned off
    }
}
info-member-add-mode = { $mode ->
    [admins] { $who ->
        [me] You allowed only admins to add others to this group
        [other] { $actor } allowed only admins to add others to this group
       *[none] Only admins can add others to this group now
    }
   *[all] { $who ->
        [me] You allowed all members to add others to this group
        [other] { $actor } allowed all members to add others to this group
       *[none] All members can add others to this group now
    }
}
info-admin-reports = { $on ->
    [on] { $who ->
        [me] You turned on send for admin review for this group
        [other] { $actor } turned on send for admin review for this group
       *[none] Send for admin review is turned on for this group
    }
   *[off] { $who ->
        [me] You turned off send for admin review for this group
        [other] { $actor } turned off send for admin review for this group
       *[none] Send for admin review is turned off for this group
    }
}
info-suspended = This group was suspended by { $service }
info-unsuspended = This group is no longer suspended
info-disappearing-on = { $who ->
    [me] You turned on disappearing messages: new messages disappear after { $duration }
    [other] { $actor } turned on disappearing messages: new messages disappear after { $duration }
   *[none] Disappearing messages were turned on: new messages disappear after { $duration }
}
info-disappearing-off = { $who ->
    [me] You turned off disappearing messages
    [other] { $actor } turned off disappearing messages
   *[none] Disappearing messages were turned off
}
info-keep-in-chat = Disappearing messages now support keeping messages in the chat
info-pinned-message = { $who ->
    [me] You pinned a message
    [other] { $actor } pinned a message
   *[none] A message was pinned
}
info-community-created = { $who ->
    [me] { $named ->
            [yes] You created the community “{ $value }”
            *[no] You created the community
        }
    [other] { $named ->
            [yes] { $actor } created the community “{ $value }”
            *[no] { $actor } created the community
        }
   *[none] { $named ->
           [yes] The community “{ $value }” was created
           *[no] The community was created
       }
}
info-added-to-community = { $who ->
    [me] { $named ->
            [yes] You added this group to the community “{ $value }”
            *[no] You added this group to a community
        }
    [other] { $named ->
            [yes] { $actor } added this group to the community “{ $value }”
            *[no] { $actor } added this group to a community
        }
   *[none] { $named ->
           [yes] This group was added to the community “{ $value }”
           *[no] This group was added to a community
       }
}
info-removed-from-community = { $who ->
    [me] { $named ->
            [yes] You removed this group from the community “{ $value }”
            *[no] You removed this group from a community
        }
    [other] { $named ->
            [yes] { $actor } removed this group from the community “{ $value }”
            *[no] { $actor } removed this group from a community
        }
   *[none] { $named ->
           [yes] This group is no longer part of the community “{ $value }”
           *[no] This group is no longer part of a community
       }
}
info-community-groups-added = { $who ->
    [me] { $count ->
            [one] You added a group
            *[other] You added { $count } groups
        }
    [other] { $count ->
            [one] { $actor } added a group
            *[other] { $actor } added { $count } groups
        }
   *[none] { $count ->
           [one] A group was added
           *[other] { $count } groups were added
       }
}
info-community-groups-removed = { $who ->
    [me] { $count ->
            [one] You removed a group
            *[other] You removed { $count } groups
        }
    [other] { $count ->
            [one] { $actor } removed a group
            *[other] { $actor } removed { $count } groups
        }
   *[none] { $count ->
           [one] A group was removed
           *[other] { $count } groups were removed
       }
}
info-community-deactivated = This community was deactivated
info-joined-from-community = { $target ->
    [me] You joined from the community
   *[other] { $names } joined from the community
}
info-community-promoted = { $target ->
    [me] You’re now a community admin
   *[other] { $names } is now a community admin
}
info-community-demoted = { $target ->
    [me] You’re no longer a community admin
   *[other] { $names } is no longer a community admin
}
info-community-owner = { $target ->
    [me] You are the new owner
   *[other] { $names } is the new owner
}
info-non-admin-groups = { $on ->
    [on] Everyone in this community can now add groups
   *[off] Only community admins can add groups
}
info-auto-add-disabled = New community members are no longer added to this group
info-encrypted = Messages and calls are end-to-end encrypted. Only people in this chat can read, listen to, or share them
info-encrypted-now = Messages and calls are now end-to-end encrypted
info-security-code = { $count ->
    [one] Your security code with { $names } changed
   *[other] Your security code with all members changed
}
info-number-changed = { $actor } changed to { $names }
info-blocked = { $on ->
    [on] You blocked this contact
   *[off] You unblocked this contact
}
info-missed-call = { $kind ->
    [video] Missed video call
    [group_voice] Missed group voice call
    [group_video] Missed group video call
   *[voice] Missed voice call
}
info-days = { $count ->
    [one] { $count } day
   *[other] { $count } days
}
info-hours = { $count ->
    [one] { $count } hour
   *[other] { $count } hours
}
info-minutes = { $count ->
    [one] { $count } minute
   *[other] { $count } minutes
}
info-seconds = { $count ->
    [one] { $count } second
   *[other] { $count } seconds
}

## Calls in chats. $kind: voice or video.
preview-call = { $kind ->
    [video] 📹 Video call
   *[voice] 📞 Voice call
}
preview-missed-call = { $kind ->
    [video] Missed video call
   *[voice] Missed voice call
}
call-line-incoming = { $kind ->
    [video] Video call
   *[voice] Voice call
}
call-line-outgoing = { $kind ->
    [video] Video call
   *[voice] Voice call
}
call-line-missed = { $kind ->
    [video] Missed video call
   *[voice] Missed voice call
}
call-line-declined = { $kind ->
    [video] Declined video call
   *[voice] Declined voice call
}
call-line-connected = Answered
call-line-elsewhere = Answered on another device
call-line-ringing = Ringing…
call-line-call-back = Click to call back
call-line-no-answer = No answer
call-line-declined-by-them = Declined
call-line-cancelled = Cancelled
call-line-unavailable = Unavailable
call-line-failed = Could not connect
call-duration-hours = { $hours } h { $minutes } min
call-duration-minutes = { $minutes } min { $seconds } s
call-duration-seconds = { $seconds } s
