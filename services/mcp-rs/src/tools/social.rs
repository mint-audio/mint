use super::*;
use crate::schema::*;

pub fn tools() -> Vec<Tool> {
    let jam = || ("jamId", text(3, 64), true);
    let blend = || ("blendId", text(3, 64), true);
    let code = || ("code", text(6, 16), true);
    let name = || text(1, 60);
    vec![
        read("jam_current", "Current Jam", "The Jam the member is in, if any, with members, shared queue and playback state.", object(vec![]), "/api/jams/current", &[]),
        read("jam_get", "Read a Jam", "A Jam's latest state.", object(vec![jam()]), "/api/jams/{jamId}", &[]),
        write("jam_create", "Start a Jam", "Host a new Jam. The host's queue is carried in.", object(vec![("name", name(), false)]), Method::POST, "/api/jams", Body::Rest),
        read("jam_preview", "Preview a Jam invite", "The Jam's name, host and members before joining.", object(vec![code()]), "/api/jams/preview/{code}", &[]),
        write("jam_join", "Join a Jam", "Join a Jam with its 8-character code.", object(vec![code()]), Method::POST, "/api/jams/join", Body::Rest),
        write("jam_leave", "Leave a Jam", "Leave the Jam. When the host leaves, the next person takes over; it ends when nobody is left.", object(vec![jam()]), Method::POST, "/api/jams/{jamId}/leave", Body::None),
        write("jam_end", "End a Jam", "End the Jam for everyone (host only).", object(vec![jam()]), Method::POST, "/api/jams/{jamId}/end", Body::None).destructive(),
        write("jam_queue", "Edit the Jam queue", "Add, remove, move, replace or clear the Jam's shared queue. Guests need the host's permission.",
            object(vec![jam(), ("change", tagged("op", vec![
                ("add", vec![("trackIds", list(uuid(), 1, 500), true), ("playNext", boolean(), false)]),
                ("remove", vec![("entryId", int(0, i64::MAX), true)]),
                ("move", vec![("entryId", int(0, i64::MAX), true), ("toIndex", int(0, 100_000), true)]),
                ("replace", vec![("trackIds", list(uuid(), 1, 500), true), ("startIndex", int(0, 100_000), false)]),
                ("clear", vec![]),
            ]), true)]), Method::POST, "/api/jams/{jamId}/queue", Body::Field("change")),
        write("jam_playback", "Control Jam playback", "Play, pause, skip, jump to a queue entry or seek (positionMs) in the Jam.",
            object(vec![jam(), ("action", choice(&["play", "pause", "next", "previous", "jump", "seek"]), true), ("positionMs", int(0, 86_400_000), false), ("entryId", text(1, 100), false)]), Method::POST, "/api/jams/{jamId}/playback", Body::Rest),
        write("jam_settings", "Change Jam settings", "Rename the Jam or change whether guests can add songs or control playback, and whether people without an account can add songs with the code (host only).",
            object(vec![jam(), ("name", name(), false), ("guestsCanAdd", boolean(), false), ("guestsCanControl", boolean(), false), ("visitorsCanAdd", boolean(), false)]), Method::POST, "/api/jams/{jamId}/settings", Body::Rest),
        custom("jam_rotate_code", "Rotate the Jam code", "Replace the invite code so the old one stops working.", false, object(vec![jam()]), |api, args, _| {
            Box::pin(async move { api.post(&format!("/api/jams/{}/code", segment(str_arg(&args, "jamId")?)), json!({"rotate": true})).await })
        }),
        write("jam_remove_member", "Remove a Jam member", "Remove a guest from the Jam and change its code, so the old one can't bring them back (host only).", object(vec![jam(), ("userId", uuid(), true)]), Method::POST, "/api/jams/{jamId}/members/{userId}/remove", Body::None).destructive(),
        read("blends_list", "Blends", "The member's Blends (shared taste playlists).", object(vec![]), "/api/blends", &[]),
        read("blend_get", "Read a Blend", "A Blend with its members and tracks.", object(vec![blend()]), "/api/blends/{blendId}", &[]),
        write("blend_create", "Start a Blend", "Create a Blend and get its invite code.", object(vec![]), Method::POST, "/api/blends", Body::None),
        read("blend_preview", "Preview a Blend invite", "See who invited you before joining.", object(vec![code()]), "/api/blends/preview/{code}", &[]),
        write("blend_join", "Join a Blend", "Join a Blend with an invite code.", object(vec![code()]), Method::POST, "/api/blends/join", Body::Rest),
        write("blend_refresh", "Refresh a Blend", "Recompute a Blend from current listening.", object(vec![blend()]), Method::POST, "/api/blends/{blendId}/refresh", Body::None),
        write("blend_rename", "Rename a Blend", "Rename a Blend.", object(vec![blend(), ("name", name(), true)]), Method::POST, "/api/blends/{blendId}/rename", Body::Rest),
        write("blend_leave", "Leave a Blend", "Leave a Blend.", object(vec![blend()]), Method::POST, "/api/blends/{blendId}/leave", Body::None).destructive(),
    ]
}
