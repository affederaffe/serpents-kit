# English UI text. `{ $app }` is the app and `{ $service }` the messenger
# service, by name. Copy this file to i18n/<language>/ to translate it.

## avatars.rs
view-profile-picture = View profile picture
profile-picture = Profile picture

## chat_info.rs
group-subtitle = { $count ->
    [one] Group · { $count } member
   *[other] Group · { $count } members
}
call = Call
call-voice = Voice
contact-message = Message
call-video = Video
group-info = Group info
contact-info = Contact info
description = Description
about = About
media = Media
groups-in-common = Groups in common
new-group-with = New group with { $name }
groups-in-common-count = { $count ->
    [0] No groups in common
    [one] { $count } group in common
   *[other] { $count } groups in common
}
member-count = { $count ->
    [one] { $count } member
   *[other] { $count } members
}
cancel = Cancel
add = Add
no-group-to-add-to = There is no other group to add them to.
added-to-group = Added to the group
create = Create
group-name = Group name
unblock = Unblock
block = Block
block-confirm = Block { $name }?
block-confirm-body = They can no longer call you or send you messages.
unblocked = Unblocked
blocked = Blocked

## image_view.rs
view-photo = View photo
asking-your-phone = Asking your phone…
photo-expired-hint = Click to download. If { $service } no longer has it, it comes from your phone.
you = You
preview-from = { $sender }: { $message }
# strftime format of the photo viewer's date
format-photo-time = %d.%m.%Y, %H:%M
previous-photo = Previous photo
next-photo = Next photo
photo-from-phone-hint = If this photo is old, your phone is being asked to send it again.
    Keep { $service } on your phone online.
save-as = Save as…
open-with-other-app = Open with another app
photo-position = { $time } · { $index } of { $total }
fit-to-window = Fit to window
zoom = Zoom
saved-to = Saved to { $path }

## lightbox.rs
close = Close

## main.rs
start-failed = { $app } could not start
logged-out-relinking = Logged out. Preparing a new code to link { $app } again…
linked-setting-up = Linked. Setting up encryption…
disconnected-reconnecting = Connection to { $service } lost. Reconnecting…
syncing-messages = Syncing messages: { $count ->
    [one] { $count } message
   *[other] { $count } messages
}
syncing-media = Downloading media: { $files } of { $all }
link-title = Link { $app } to your { $service } account
connecting = Connecting…
phone-number-placeholder = Phone number with country code
link-with-phone-number = Link with phone number
pair-code-hint = Enter { $code } on your phone: Linked devices → Link a device → Link with phone number

## media_view.rs
play-voice-message = Play voice message
play-audio = Play audio
playback-speed = Playback speed
pause = Pause
play = Play
cannot-play-file = Can’t play this file
play-failed = Your computer can’t play this file.
play-gif = Play GIF
play-video = Play video
download = Download
download-video = Download and play
gif-badge = GIF
larger-view = Larger view

## prefs.rs
general = General
privacy = Privacy
who-can-see-my-info = Who can see my personal info
who-can-see-my-info-description = Stored on { $service }’s servers and applied to all your devices.
privacy-setting-saved = Privacy setting saved
disappearing-messages = Disappearing messages
timer-off = Off
timer-24-hours = 24 hours
timer-7-days = 7 days
timer-90-days = 90 days
default-message-timer = Default message timer
default-message-timer-subtitle = Applies to new chats you start
default-timer-saved = Default timer saved
blocked-contacts = Blocked contacts
loading = Loading…
what-app-sends = What { $app } sends
what-app-sends-description = Only on this computer.
show-online = Show me as online
show-online-subtitle = Send “online” while the { $app } window is focused
send-read-receipts = Send read receipts
send-read-receipts-subtitle = Blue ticks when you open a chat. Your phone marks it read either way
send-typing = Send typing indicators
send-typing-subtitle = “typing…” and “recording audio…”
drafts-first = Chats with drafts on top
drafts-first-subtitle = Right after the pinned ones, until the message is sent or deleted
could-not-save = Your computer couldn’t save this setting.
profile = Profile
your-name = Your name
current-mood = Current mood (24 hours)
change-profile-picture = Change profile picture
name-updated = Name updated
about-updated = About updated
mood-set = Mood set for 24 hours
profile-picture-updated = Profile picture updated

## sidebar.rs
filter-all = All
filter-unread = Unread
filter-favourites = Favourites
filter-groups = Groups
filter-archived = Archived
new-chat = New chat
new-group = New group
new-community = New community
join-group-by-link = Join group by link
new = New
starred-messages = Starred messages
chat-lists = Chat lists
settings = Settings
about-app = About { $app }
log-out = Log out
search-chats-placeholder = Search chats, contacts and messages
# In the menu of a chat
search-in-chat = Search
search-chat-placeholder = Search this chat
searching-in = Searching in { $name }
search-everywhere = Search all chats
no-messages-found = No messages found
tab-chats = Chats
new-call-link = New call link
join-call-link = Join call link
tab-calls = Calls
post-text-status = { $stories ->
    [yes] Post text story
   *[no] Post text status
    }
post-media-status = { $stories ->
    [yes] Post photo or video story
   *[no] Post photo or video status
    }
status-media-title = { $stories ->
    [yes] Photo or video for your story
   *[no] Photo or video for your status
    }
tab-status = { $stories ->
    [yes] Stories
   *[no] Status
    }
follow-channel = Follow a channel
tab-channels = Channels
tab-communities = Communities
favourites = Favourites
add-favourites = Add favourites
favourites-hint = Add the people you call most, to call them with one click.
recent-calls = Recent
# In the call list: a group that was left and deleted
unknown-group = Unknown group
no-calls = No calls yet.
no-status-updates = { $stories ->
    [yes] No stories
   *[no] No status updates
    }
my-status = { $stories ->
    [yes] My story
   *[no] My status
    }
status-updates =
    { $count ->
        [one] { $count } update · { $time }
       *[other] { $count } updates · { $time }
    }
# Beside a person's picture
status-new = New
previous-status = { $stories ->
    [yes] Previous story
   *[no] Previous status
    }
next-status = { $stories ->
    [yes] Next story
   *[no] Next status
    }
delete-status-confirm = { $stories ->
    [yes] Delete this story?
   *[no] Delete this status?
    }
status-viewers =
    { $count ->
        [0] No views yet
        [one] { $count } view
       *[other] { $count } views
    }
status-viewed-by = Viewed
status-not-viewed = Not viewed yet
status-reply-to = Reply to { $name }
status-reply-sent = Reply sent
delete-status-body = It is deleted for everyone who received it.
no-channels = No channels
no-channels-hint = Follow a channel with its invite link.
channel-followers = { $count ->
    [one] { $count } follower
   *[other] { $count } followers
}
channel-followers-verified = { $count ->
    [one] { $count } follower · verified
   *[other] { $count } followers · verified
}
note-to-self = Note to self
locked-chat = 🔒 Locked chat
# Before a chat's unsent text in the chat list
draft-label = Draft:
unpin-chat = Unpin chat
pin-chat = Pin chat
unarchive-chat = Unarchive chat
archive-chat = Archive chat
unmute = Unmute
mark-as-unread = Mark as unread
remove-from-favourites = Remove from favourites
add-to-favourites = Add to favourites
new-list = New list…
add-to-list = Add to list
delete-chat = Delete chat
video-call = Video call
voice-call = Voice call
# $kind is "video" or "voice"
call-missed = { $kind ->
    [video] Missed video call
   *[voice] Missed voice call
}
call-declined = { $kind ->
    [video] Declined video call
   *[voice] Declined voice call
}
call-answered-elsewhere = Answered on another device
call-outgoing = { $kind ->
    [video] Outgoing video call
   *[voice] Outgoing voice call
}
call-incoming = { $kind ->
    [video] Incoming video call
   *[voice] Incoming voice call
}
call-outgoing-duration = { $kind ->
    [video] Outgoing video call · { $duration }
   *[voice] Outgoing voice call · { $duration }
}
call-incoming-duration = { $kind ->
    [video] Incoming video call · { $duration }
   *[voice] Incoming voice call · { $duration }
}
call-outgoing-unanswered = { $kind ->
    [video] Outgoing video call · not answered
   *[voice] Outgoing voice call · not answered
}
duration-seconds = { $seconds } s
duration-minutes = { $minutes } min
duration-hours = { $hours } h { $minutes } min

## stickers.rs
added-to-favourites = Added to favourites
removed-from-favourites = Removed from favourites
sticker-pack-empty = This pack is empty
no-recent-stickers = No recent stickers
no-favourite-stickers = No favourite stickers
stickers-recent = Recent
get-stickers = Get stickers
create-sticker = Create a sticker from an image
remove-from-recents = Remove from recents
removed-from-recents = Removed from recents
sticker-store-failed = No sticker packs to show
remove = Remove
removed = Removed
added = Added
sticker-pack-added = Sticker pack added
sticker-pack-removed = Sticker pack removed
sticker-pack = Sticker pack
sticker-pack-view = View sticker pack
sticker-pack-add = Add to my stickers
sticker-pack-remove = Remove from my stickers
sticker-pack-gone = This pack can’t be shown
sticker-pack-link = Link to a sticker pack
sticker-pack-link-wrong = This isn’t a link to a sticker pack

## util.rs
# strftime formats (GLib): message times today and on other days
format-time-today = %H:%M
format-time-other-day = %d.%m.%Y %H:%M
status-sending = Sending
status-sent = Sent
status-delivered = Delivered
status-read = Read
status-not-sent = Not sent

## chat_info.rs
add-to-group = Add to group

## recorder.rs
recording-too-short = Too short. Record for at least a second.

## dialogs.rs
timer-days = { $count ->
    [one] { $count } day
   *[other] { $count } days
}
timer-hours = { $count ->
    [one] { $count } hour
   *[other] { $count } hours
}
timer-minutes = { $count ->
    [one] { $count } minute
   *[other] { $count } minutes
}
timer-seconds = { $count ->
    [one] { $count } second
   *[other] { $count } seconds
}
new-chat-body = Phone number with country code, or @username.
open = Open
number-or-username = Number or @username
no-account-with-username = No { $service } account with that username
number-not-on-service = This number is not on { $service }
next = Next
add-members = Add members
new-community-body = A community bundles topic groups and an announcement group.
name = Name
community-created = Community created
join-group = Join group
join-group-body = Paste an invite link.
join = Join
invite-link = Invite link
joined = Joined
follow-channel-title = Follow channel
follow-channel-body = Paste a channel link.
follow = Follow
channel-link = Channel link
following-channel = Following { $name }
call-link-created = Call link created
call-link-created-body = { $link }

    Copied to the clipboard. Anyone with the link can ask to join.
join-now = Join now
join-call = Join call
call-link = Call link
camera-unavailable = Your camera isn’t available. Is another app using it?
camera-not-allowed = You haven’t allowed { $app } to use the camera.
camera-none-found = No camera found on your computer.
no-video-codec = Your computer is missing a codec for video calls.
# $kind is "video" or "voice"; $group is "yes" for group calls
incoming-call-title = { $group ->
    [yes] { $kind ->
        [video] Incoming group video call
       *[voice] Incoming group voice call
    }
   *[no] { $kind ->
        [video] Incoming video call
       *[voice] Incoming voice call
    }
}
decline = Decline
mute = Mute
unmute-microphone = Unmute
call-enlarge = Show large
camera = Camera
share-screen = Share screen
raise-hand = Raise hand
call-ringing = Ringing…
call-reconnecting = Connection lost. Reconnecting…
call-peer-camera-off = Camera off
call-peer-video-paused = Video paused
call-peer-video-waiting = Waiting for video…
call-more-reactions = More reactions
call-detach = Open in its own window
call-attach = Back into the main window
call-resize = Drag to resize
add-people = Add people
end-call = End call
require-approval-to-join = Require approval to join
add-to-call = Add to call
invite = Invite
screen-share-ended = Screen sharing has ended
screen-capture-failed = Your computer couldn’t share the screen.
wants-to-join = { $name } wants to join
deny = Deny
admit = Admit
switch-to-video = Switch to video?
switch-to-video-body = The other person wants to turn on video.
not-now = Not now
turn-on-camera = Turn on camera
text-status = { $stories ->
    [yes] Text story
   *[no] Text status
    }
text-status-body = Disappears after 24 hours. You choose who can see it.
status-colour = Background { $number }
status-text = { $stories ->
    [yes] Story text
   *[no] Status text
    }
share-with = Share with
audience-people =
    { $count ->
        [one] { $count } person
       *[other] { $count } people
    }
audience-group = Group · { $people }
post = Post
status-posted = { $stories ->
    [yes] Story posted
   *[no] Status posted
    }
caption = Caption
caption-body = { $stories ->
    [yes] Optional text shown with your story.
   *[no] Optional text shown with your status.
    }
uploading-status = { $stories ->
    [yes] Uploading story…
   *[no] Uploading status…
    }
delete = Delete
status-deleted = { $stories ->
    [yes] Story deleted for everyone who received it
   *[no] Status deleted for everyone who received it
    }
share-contact = Share contact
send = Send
phone-number = Phone number
share-location = Share location
share-location-body = { $app } never looks up your location; enter coordinates.
latitude = Latitude
longitude = Longitude
place-name-optional = Place name (optional)
invalid-coordinates = Check the coordinates: numbers like 50.78 and 6.08.
question = Question
poll-option = Option { $number }
allow-multiple-answers = Allow multiple answers
poll-needs-options = A poll needs a question and at least two options
event-name = Event name
description-optional = Description (optional)
event-start = Start (YYYY-MM-DD HH:MM)
event-end = End (optional)
location-optional = Location (optional)
add-call-link = Add { $service } call link
invalid-start-time = Check the start: it should look like 2027-01-31 18:00.
forward-to = Forward to
forward = Forward
forwarded = Forwarded
poll-no-votes = No votes yet. Older votes are fetched from your phone when it is online.
poll-people-voted = { $count ->
    [one] { $count } person voted
   *[other] { $count } people voted
}
poll-votes = { $count ->
    [one] { $count } vote
   *[other] { $count } votes
}
poll-votes-title = Poll votes
message-info = Message info
message-info-sent = Sent
message-info-received = Received
message-info-played = Played
message-info-waiting = Not delivered yet
message-info-edited = Edited
message-info-reactions = Reactions
no-starred-messages = No starred messages
edit-group = Edit group
group-permissions = Group permissions
only-admins-send = Only admins can send messages
only-admins-edit = Only admins can edit group settings
approve-new-members = Approve new members
copy-invite-link = Copy invite link
reset-invite-link = Reset invite link
group-owner = Group owner
group-admin = Group admin
dismiss-as-admin = Dismiss as admin
make-group-admin = Make group admin
updated = Updated
exit-group = Exit group
name-changed = Name changed
description-changed = Description changed
saved = Saved
copied = Copied { $text }
members-added = Members added
groups-in-community = Groups in this community
new-group-in-community = New group in community
deactivate-community = Deactivate community
group-created = Group created
deactivate-community-confirm = Deactivate community?
deactivate-community-body = Groups are disconnected and the announcement group is closed. This cannot be undone.
deactivate = Deactivate
community-deactivated = Community deactivated
delete-chat-confirm = Delete chat?
delete-chat-body = Messages are removed from all your linked devices.
exit-group-confirm = Exit group?
exit-group-body = Only admins are notified when you leave.
exit = Exit
you-left-group = You left the group
log-out-confirm = Log out?
log-out-body = This device is unlinked from your account. When you link { $app } again, its stored messages are deleted and your phone sends them anew.
new-list-title = New list
new-list-body = Lists appear as filters above your chats and sync with your phone.
list-name = List name
chats-in-list = Chats in this list
list-created = List created
done = Done
chat-lists-description = Synced with { $service } on your phone. Use a chat’s right-click menu to add it to a list.
chat-count = { $count ->
    [one] { $count } chat
   *[other] { $count } chats
}
list-renamed = List renamed
list-deleted = List deleted

## chat_view.rs
back = Back
chat-info = Chat info
attach-media = Photo or video
attach-view-once = View-once photo or video
attach-document = Document
attach-audio = Audio file
attach-sticker = Sticker from image
attach-gif = GIF (MP4 file)
attach-contact = Contact
attach-location = Location
attach-poll = Poll
attach-event = Event
attach = Attach
emoji = Emoji
stickers = Stickers
type-a-message = Type a message
record-voice-message = Record voice message
discard-recording = Stop and discard the recording
recording-discarded = Recording discarded
jump-to-newest = Jump to the newest message
empty-state = Select a chat to start messaging.
disappearing-messages-subtitle = Disappearing messages: { $timer }
# $activity is "typing" or "recording"
activity = { $activity ->
    [recording] recording audio…
   *[typing] typing…
}
activity-one = { $activity ->
    [recording] { $name } is recording audio…
   *[typing] { $name } is typing…
}
activity-two = { $activity ->
    [recording] { $first } and { $second } are recording audio…
   *[typing] { $first } and { $second } are typing…
}
activity-many = { $activity ->
    [recording] { $first } and { $count } others are recording audio…
   *[typing] { $first } and { $count } others are typing…
}
online = online
last-seen = last seen { $time }
edit-message = Edit message
could-not-open-file = Couldn’t open the file.
could-not-open = No app could open this.
drop-to-attach = Drop files here to attach them
# Name of a pasted picture's file; the date follows
pasted-picture = Picture
paste-failed = Couldn’t paste the picture.
drop-only-files = Only files on this computer can be sent.
tray-remove = Don’t send this file
cannot-record = Can’t record. Check your microphone.
recording-failed = Your computer couldn’t save the recording.
channel = Channel
unfollow-channel = Unfollow channel
unfollowed = Unfollowed
reaction-sent = Reaction sent
message-edited = edited · { $time }
menu = Menu
load-older-messages = Load older messages
read-more = Read more
loading-older-from-phone = Loading older messages from your phone…
phone-did-not-answer = Your phone didn’t answer. Is it online?
try-again = Try again
phone-sent-nothing = Your phone didn’t send older messages.
older-only-on-phone = Older messages are only on your phone
loading-messages = Loading messages
reply = Reply
react = React
more-emoji = More emoji
reactions = Reactions
click-to-remove = Click to remove
open-view-once = Open view-once media
view-once-opened = Opened
# $kind: photo, video, voice or other (not known)
view-once-expired = { $kind ->
    [photo] View-once photo · Expired
    [video] View-once video · Expired
    [voice] View-once voice message · Expired
   *[other] View-once message · Expired
}
view-once-on-phone = { $kind ->
    [photo] View-once photo. You can only open it on your phone.
    [video] View-once video. You can only open it on your phone.
    [voice] View-once voice message. You can only open it on your phone.
   *[other] View-once message. You can only open it on your phone.
}
view-once-sent-elsewhere = { $kind ->
    [photo] You sent a view-once photo from another device.
    [video] You sent a view-once video from another device.
    [voice] You sent a view-once voice message from another device.
   *[other] You sent a view-once message from another device.
}
play-video-button = ▶ Play video
open-photo = Open photo
message-contact = Message
location = Location
live-location = Live location · { $place }
open-map = Open map
poll-select-one = Select one
poll-select-many = Select one or more
view-votes = View votes
view-votes-count = { $count ->
    [one] View votes ({ $count } person)
   *[other] View votes ({ $count } people)
}
event-cancelled = Cancelled
unsupported-message = { $app } can’t show this message yet. Open it on your phone.
remove-reaction = Remove reaction
copy = Copy
unpin = Unpin
pin-24-hours = Pin for 24 hours
pin-7-days = Pin for 7 days
pin-30-days = Pin for 30 days
pin-forever = Pin until unpinned
pinned-message = Pinned message
pinned-message-of = Pinned message { $number } of { $count }
pinned-go = Go to the message
delete-message-question = Delete this message?
delete-message-body = A deleted message cannot be brought back.
pin = Pin
unstar = Unstar
star = Star
save-attachment = Save attachment
edit = Edit
cancel-event = Cancel event
info = Info
delete-for-me = Delete for me
delete-for-everyone = Delete for everyone
copied-plain = Copied
event-cancelled-toast = Event cancelled
unarchive = Unarchive
archive = Archive
mute-2-hours-short = 2 hours
mute-8-hours-short = 8 hours
mute-1-day = 1 day
mute-1-week = 1 week
mute-always = Always
unlock-chat = Unlock chat
lock-chat = Lock chat

## chat_view.rs
forwarded-label = ↪ Forwarded
group-invite-message = Invitation to join the group “{ $name }”

## notify.rs
notifications = Notifications
show-notifications = Show notifications
show-notifications-subtitle = For calls, and for messages in chats that are not muted or archived
show-message-text = Show message text
show-message-text-subtitle = Turn this off if others can see your screen
run-in-background = Keep running when the window is closed
run-in-background-subtitle = Messages still arrive and are announced. To end the app: main menu → Quit.
new-messages = New messages
new-messages-count = { $messages ->
    [one] New message
   *[other] { $messages } new messages
}
# Several chats at once; there is always more than one chat and message
new-messages-in-chats = { $messages } new messages in { $chats } chats
# A message in a group, with its author
notification-group-line = { $name }: { $text }
mark-as-read = Mark as read
quit = Quit
reply-to = Reply to { $name }
background-refused = The desktop does not allow { $app } to keep running. You can change this in its settings, under Apps.

## Themes
appearance = Appearance
style = Style
style-system = Follow system style
style-light = Light style
style-dark = Dark style
density = Density
density-subtitle = How much space there is between chats, messages and buttons
density-compact = Compact
density-standard = Standard
density-spacious = Spacious
app-theme = Theme
app-theme-description = Colours for all of { $app }: windows, the chats pane, dialogs and chats, and a background picture for chats. A chat can have a picture of its own: chat info → Chat background.
system-colors = System colours
system-colors-subtitle = The accent colour of your desktop
builtin-theme = Comes with { $app }
new-theme = New theme
new-theme-name = My theme
import-theme = Load theme file…
open-themes-folder = Open themes folder
edit-theme = Edit theme
customize-theme = Edit a copy
export-theme = Save as theme file…
delete-theme = Delete theme
delete-theme-question = Delete “{ $name }”?
delete-theme-body = Other apps that share your themes with { $app } lose it, too. Where it was in use, the system’s colours come back.
theme-files = Theme files
theme-imported = Theme loaded
theme-exported = Theme saved
export-failed = Your computer couldn’t save the theme.
copy-of-theme = { $name } (copy)
theme-name = Name
theme-colors = Colours
theme-colors-description = Switched off, a colour comes from the system or from the colours above it.
primary-color = Primary colour
primary-color-subtitle = Buttons, links, ticks and your messages
secondary-color = Secondary colour
secondary-color-subtitle = Tints windows, panes and dialogs, other people’s messages and the chat background
more-colors = More colours
more-colors-subtitle = Set exactly instead of derived from the two above
colored-icons = Coloured icons
colored-icons-subtitle = And a colour of its own for each person’s name and messages
contrast-links = High-contrast links
contrast-links-subtitle = In the colour that is easiest to read on each message, instead of the primary colour
your-messages = Your messages
your-messages-text = Text of your messages
others-messages = Other people’s messages
others-messages-text = Text of other people’s messages
chat-background-color = Chat background
background-picture = Background picture
choose = Choose…
remove-picture = Remove picture
no-picture = None
picture-set = A picture is set
pictures = Pictures
fade-picture = Fade picture
fade-picture-subtitle = Percent, towards the window colour, so messages stay readable
theme-dark-colors-kept = This theme has colours of its own for the dark style; they are kept. Edit them in the theme file.
save = Save
chat-background = Chat background
chat-background-description = A picture behind this chat’s messages, here in { $app }. Colours come from the app’s theme.
chat-background-none = The app theme’s background
chat-background-choose = Choose…
chat-background-own = A picture of its own
chat-background-reset = Use the app theme’s background

## Communities tree
no-communities = No communities
community-info = Community details
collapse-community = Hide its groups
expand-community = Show its groups
community-announcements = Announcements
community-groups-joined = Your groups
community-groups-joinable = Groups you can join
loading-groups = Loading groups…
join-group-tooltip = You are not in this group: click to join
group-member-count = { $count ->
    [one] { $count } member
   *[other] { $count } members
}
joined-group = You joined the group
join-requested = Request to join sent: the group’s admins decide
group-created-by-on = Created by { $name } on { $date }
group-created-by = Created by { $name }
group-created-on = Created on { $date }
call-again-voice = Call again
call-again-video = Video call again

## Voice note transcription
transcription = Transcription
transcription-models = Voice note transcription
transcription-models-description = Voice notes are transcribed on this computer with Whisper and never leave it. Choose a model and download it: it comes from whisper.cpp’s repository on Hugging Face, always in its latest version.
transcription-enable = Transcribe voice notes
transcription-enable-subtitle = Adds a Transcribe button to voice notes
transcription-model = Model
transcription-model-size = { $name } · { $size } · { $note }
transcription-model-suggested = { $model } (suggested for your language)
transcription-model-status = Model download
transcription-model-ready = Downloaded
transcription-model-latest = Downloaded, latest version
transcription-update-checking = Downloaded · looking for a newer version…
transcription-update-available = A newer version is available
transcription-update = Update
transcription-model-downloading = Downloading…
transcription-model-missing = Not downloaded
transcription-remove-models = Remove downloaded models ({ $size })
transcription-remove-other-models = Remove other downloaded models ({ $size })
transcription-delete-model = Delete the model
transcription-delete-shared = Delete the model for all apps?
transcription-delete-shared-body = Another messenger on this computer uses it, too, and could not transcribe voice notes until it is downloaded again.
transcription-note-whisper-tiny = fastest, least accurate
transcription-note-whisper-base = very fast, rough
transcription-note-whisper-small = fast, good for English
transcription-note-whisper-medium = slow, accurate
transcription-note-whisper-turbo = fast for its accuracy
transcription-note-whisper-large = slowest, most accurate
transcription-no-connection = Can’t reach Hugging Face. Check your internet.
transcription-bad-download = Hugging Face sent a broken file. Try again later.
transcription-not-saved = Your computer couldn’t save the model. Is the disk full?
transcription-language = Language
transcription-language-subtitle = The language of your voice notes, or detected for each one
transcription-language-automatic = Detect automatically
transcribe = Transcribe
transcribe-again = Transcribe again with { $model }
transcription-no-model = Download a transcription model first
transcription-failed = { $app } couldn’t transcribe this message.
transcription-model-broken = The speech model is damaged. Download it again.
transcription-unreadable = This voice message is damaged.
transcription-empty = No speech recognised

## safety.rs
safety-number = Safety number
safety-number-verified = Verified
safety-number-not-verified = Not verified
safety-number-switch = You compared it, and it is the same.
safety-number-body = Compare this with { $name }: read the digits to each other, or let them scan the code with { $service } on their phone. If both are the same, nobody else can read or change your messages.

## Requests from strangers (chat_view.rs)
request-accept = Accept
request-person = { $name } wants to write to you. They won’t know that you have read this until you accept.
request-group = You were added to “{ $name }”. Its members won’t know that you have read this until you accept.

see-all = See all

# Settings: the profile
first-name = First name
family-name = Last name
username = Username
username-description = Others can find you by it, without knowing your phone number.
apply = Apply
username-name = Name
username-number = Number
username-number-any = Any
username-hint = 3 to 32 letters, digits or underscores, and a number of 2 or more digits. Leave the number empty to get any one that is free.
username-name-rule = The name needs 3 to 32 letters, digits or underscores, and cannot begin with a digit.
username-number-rule = The number needs 2 or more digits. It cannot be 00, and cannot begin with 0 if it is longer than 2 digits.
username-code = Code to scan
username-link = Link to you
username-new-link = New link
username-new-link-body = The link and the code you have now will not work any more.
username-new-link-confirm = Get a new one
username-remove = Remove username
username-remove-body = Others cannot find you by it any more, and someone else may take it. Your link stops working.
username-remove-confirm = Remove
username-updated = Your username is now { $name }

# All that was sent in a chat
shared-title = Media, links and files
shared-media = Media
shared-audio = Audio
shared-links = Links
shared-files = Files
no-shared-media = No photos or videos
no-shared-audio = No audio
no-shared-links = No links
no-shared-files = No files
show-in-chat = Show in chat

# Group info: looking for a member
search-members = Search members
no-members-found = Nobody found

# Going to a chat with Ctrl+K
go-to = Go to…
go-to-placeholder = Where to?
nothing-found = Nothing found

# The desktop's own search
desktop-search = Chats in the desktop’s search
desktop-search-subtitle = Finds them by name in GNOME’s overview or in KRunner. Locked chats are never shown.
open-chat = Open chat
group-chat = Group
