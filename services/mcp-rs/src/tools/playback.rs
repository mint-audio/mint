use super::*;
use crate::schema::*;

/// The queue the member is listening to: the one on their playing device, else the most recently seen.
async fn active_queue(api: &Api, position: Option<i64>) -> Result<(String, Value, i64), ApiError> {
    let devices = api.get("/api/devices", &[]).await?;
    let mut candidates: Vec<&Value> = devices
        .as_array()
        .into_iter()
        .flatten()
        .filter(|device| device.pointer("/state/queueContext").is_some_and(|context| !context.is_null()))
        .collect();
    let flag = |device: &Value, pointer: &str| device.pointer(pointer).and_then(Value::as_bool).unwrap_or(false);
    let seen = |device: &Value| device["lastSeenAt"].as_str().unwrap_or("").to_owned();
    candidates.sort_by(|a, b| {
        flag(b, "/state/playing")
            .cmp(&flag(a, "/state/playing"))
            .then(flag(b, "/online").cmp(&flag(a, "/online")))
            .then(seen(b).cmp(&seen(a)))
    });
    let context = candidates
        .first()
        .map(|device| &device["state"]["queueContext"])
        .ok_or_else(|| ApiError::local("No device has a queue. Start one with queue_open."))?;
    let id = context["id"].as_str().ok_or_else(|| ApiError::local("The queue has no id."))?.to_owned();
    let current = context["position"].as_i64().unwrap_or(0);
    let page = api
        .get(&format!("/api/player/queue/{}", segment(&id)), &[("position", position.unwrap_or(current).into())])
        .await?;
    Ok((id, page, current))
}

async fn edit_queue(api: &Api, edit: Value) -> Result<Value, ApiError> {
    let (id, page, position) = active_queue(api, None).await?;
    let offset = page.pointer("/context/offset").and_then(Value::as_i64).unwrap_or(0);
    let item = usize::try_from(position - offset).ok().and_then(|index| page["items"].get(index));
    let current = item
        .and_then(|item| item.get("queueId").or_else(|| item.get("occurrenceId")))
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::local("The queue has no current song to anchor the edit; open a queue first with queue_open."))?;
    let revision = page.pointer("/context/revision").cloned().unwrap_or(Value::Null);
    api.post(&format!("/api/player/queue/{}", segment(&id)), json!({"revision": revision, "currentId": current, "edit": edit})).await
}

pub fn tools() -> Vec<Tool> {
    let shuffle_mode = || choice(&["spread", "random"]);
    let collection = described(
        tagged("kind", vec![
            ("library", vec![("query", text(0, 100), false)]),
            ("liked", vec![]),
            ("playlist", vec![("id", uuid(), true)]),
            ("album", vec![("id", text(1, 200), true)]),
            ("artist", vec![("id", text(1, 200), true)]),
        ]),
        "What to play: the whole library, liked songs, a playlist, album or artist",
    );
    let command = tagged("action", vec![
        ("play", vec![]),
        ("pause", vec![]),
        ("next", vec![]),
        ("previous", vec![]),
        ("clear", vec![]),
        ("seek", vec![("value", described(number(0.0, 604_800.0), "Seconds"), true)]),
        ("volume", vec![("value", number(0.0, 100.0), true)]),
        ("queue", vec![("trackIds", list(uuid(), 1, 1000), true), ("currentIndex", int(0, 100_000), true)]),
    ]);
    vec![
        custom("queue_get", "Listening queue", "The queue on the member's active device: a window of entries around the playing song (or around `position`), with the queue revision and total.", true,
            object(vec![("position", described(int(0, 1_000_000), "Centre the window on this queue position"), false)]), |api, args, _| {
                Box::pin(async move { Ok(active_queue(&api, args.get("position").and_then(Value::as_i64)).await?.1) })
            }),
        write("queue_open", "Start a queue", "Replace the queue with a collection and optionally start at a track. Takes effect on the active playback device.",
            object(vec![("collection", collection, true), ("shuffle", default(boolean(), false), false), ("shuffleMode", shuffle_mode(), false), ("trackId", uuid(), false)]), Method::POST, "/api/player/queue", Body::Rest),
        custom("queue_add", "Add songs to the queue", "Add tracks to the end of the queue, or right after the current song when `next` is true.", false,
            object(vec![("trackIds", list(uuid(), 1, 500), true), ("next", default(boolean(), false), false)]), |api, args, _| {
                Box::pin(async move { edit_queue(&api, json!({"action": "append", "trackIds": args["trackIds"], "next": args["next"]})).await })
            }),
        custom("queue_remove", "Remove a song from the queue", "Remove one queue entry by entryId.", false, object(vec![("entryId", uuid(), true)]), |api, args, _| {
            Box::pin(async move { edit_queue(&api, json!({"action": "remove", "entryId": args["entryId"]})).await })
        }),
        custom("queue_move", "Reorder the queue", "Move a queue entry to sit before another entry.", false, object(vec![("entryId", uuid(), true), ("before", uuid(), true)]), |api, args, _| {
            Box::pin(async move { edit_queue(&api, json!({"action": "move", "entryId": args["entryId"], "before": args["before"]})).await })
        }),
        custom("queue_shuffle", "Shuffle the queue", "Turn queue shuffle on or off.", false, object(vec![("enabled", boolean(), true), ("mode", shuffle_mode(), false)]), |api, args, _| {
            Box::pin(async move {
                let mut edit = json!({"action": "shuffle", "enabled": args["enabled"]});
                if let Some(mode) = args.get("mode") {
                    edit["mode"] = mode.clone();
                }
                edit_queue(&api, edit).await
            })
        }),
        custom("queue_clear", "Clear the queue", "Empty the queue.", false, object(vec![]), |api, _args, _| {
            Box::pin(async move { edit_queue(&api, json!({"action": "clear"})).await })
        }).destructive(),
        read("devices_list", "Playback devices", "The member's devices with what is playing, volume and whether they are online. Exactly one device plays at a time.", object(vec![]), "/api/devices", &[]),
        write("device_control", "Control a device", "Remote-control a device: play, pause, next, previous, seek (seconds), volume (0-100), clear, or load a list of tracks. Poll with device_command_status.",
            object(vec![("deviceId", uuid(), true), ("command", command, true)]), Method::POST, "/api/devices/{deviceId}/commands", Body::Field("command")),
        read("device_command_status", "Device command status", "Whether a device command is pending, delivered, succeeded, failed or expired.", object(vec![("commandId", uuid(), true)]), "/api/devices/commands/{commandId}", &[]),
        write("device_rename", "Rename a device", "Rename a playback device.", object(vec![("deviceId", uuid(), true), ("name", text(1, 80), true)]), Method::POST, "/api/devices/{deviceId}/rename", Body::Rest),
        custom("device_remove", "Disconnect or revoke a device", "Disconnect a device, or revoke it so it must sign in again.", false, object(vec![("deviceId", uuid(), true), ("revoke", default(boolean(), false), false)]), |api, args, _| {
            Box::pin(async move {
                let action = if args["revoke"].as_bool().unwrap_or(false) { "revoke" } else { "disconnect" };
                api.post(&format!("/api/devices/{}/{action}", segment(str_arg(&args, "deviceId")?)), json!({})).await
            })
        }).destructive(),
    ]
}
