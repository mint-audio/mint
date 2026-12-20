use super::*;
use crate::schema::*;

/// Playlist edits need the current revision; fetch it unless the caller supplied one.
async fn edit(api: &Api, args: &Value, body: Value) -> Result<Value, ApiError> {
    let path = format!("/api/music/collections/{}", segment(str_arg(args, "id")?));
    let revision = match args.get("revision").and_then(Value::as_i64) {
        Some(revision) => revision,
        None => api
            .get(&path, &[])
            .await?
            .get("revision")
            .and_then(Value::as_i64)
            .ok_or_else(|| ApiError::local("The playlist has no revision."))?,
    };
    let mut body = body;
    body["revision"] = revision.into();
    api.send(Method::PATCH, &path, &[], Some(body)).await
}

fn revision() -> (&'static str, Value, bool) {
    ("revision", described(int(1, i64::MAX), "Collection revision; fetched automatically when omitted"), false)
}

fn title() -> Value {
    text(1, 100)
}

pub fn tools() -> Vec<Tool> {
    vec![
        read("collections_list", "Playlists and folders", "The member's playlists (owned and shared), folders and pending collaboration invitations.", object(vec![]), "/api/music/collections", &[]),
        read("collection_get", "Playlist contents", "A playlist with its tracks (entries carry the entryId needed to remove or reorder), collaborators and revision.", object(vec![("id", uuid(), true), ("page", page(), false)]), "/api/music/collections/{id}", &[("page", "page")]),
        write("collection_create", "Create a playlist", "Create a playlist, optionally seeded with up to 1000 tracks.", object(vec![("title", title(), true), ("description", text(0, 500), false), ("trackIds", list(uuid(), 0, 1000), false)]), Method::POST, "/api/music/collections", Body::Rest),
        custom("collection_add_tracks", "Add songs to a playlist", "Append tracks to a playlist.", false, object(vec![("id", uuid(), true), ("trackIds", list(uuid(), 1, 1000), true), revision()]), |api, args, _| {
            Box::pin(async move { edit(&api, &args, json!({"action": "append", "trackIds": args["trackIds"]})).await })
        }),
        custom("collection_remove_entry", "Remove a song from a playlist", "Remove one playlist entry (use the entryId from collection_get).", false, object(vec![("id", uuid(), true), ("entryId", uuid(), true), revision()]), |api, args, _| {
            Box::pin(async move { edit(&api, &args, json!({"action": "remove", "entryId": args["entryId"]})).await })
        }).destructive(),
        custom("collection_reorder", "Reorder a playlist", "Set the full playlist order by listing every entryId in the new order.", false, object(vec![("id", uuid(), true), ("entryIds", list(uuid(), 1, 5000), true), revision()]), |api, args, _| {
            Box::pin(async move { edit(&api, &args, json!({"action": "reorder", "entryIds": args["entryIds"]})).await })
        }),
        custom("collection_update", "Edit playlist details", "Change a playlist's title, description or artwork URL (null clears the artwork).", false,
            object(vec![("id", uuid(), true), ("title", title(), false), ("description", text(0, 500), false), ("artworkUrl", nullable(text(0, 2048)), false), revision()]), |api, args, _| {
                Box::pin(async move {
                    let mut body = json!({"action": "update"});
                    for key in ["title", "description", "artworkUrl"] {
                        if let Some(value) = args.get(key) {
                            body[key] = value.clone();
                        }
                    }
                    edit(&api, &args, body).await
                })
            }),
        custom("collection_delete", "Delete a playlist", "Permanently delete a playlist the member owns.", false, object(vec![("id", uuid(), true), revision()]), |api, args, _| {
            Box::pin(async move { edit(&api, &args, json!({"action": "delete"})).await })
        }).destructive(),
        custom("collection_invite", "Invite a collaborator", "Invite a member by email to edit a playlist.", false, object(vec![("id", uuid(), true), ("email", text(3, 254), true), revision()]), |api, args, _| {
            Box::pin(async move { edit(&api, &args, json!({"action": "invite", "email": args["email"]})).await })
        }),
        custom("collection_revoke", "Remove a collaborator", "Revoke a collaborator's access to a playlist.", false, object(vec![("id", uuid(), true), ("userId", uuid(), true), revision()]), |api, args, _| {
            Box::pin(async move { edit(&api, &args, json!({"action": "revoke", "userId": args["userId"]})).await })
        }).destructive(),
        write("invitation_respond", "Accept or decline an invitation", "Respond to a playlist collaboration invitation.", object(vec![("id", uuid(), true), ("accept", boolean(), true)]), Method::POST, "/api/music/collections/{id}/invitation", Body::Rest),
        write("collection_organize", "Pin or file a playlist", "Pin a playlist and/or move it into a folder (folderId null removes it from folders).", object(vec![("id", uuid(), true), ("pinned", boolean(), true), ("folderId", nullable(uuid()), true)]), Method::PATCH, "/api/music/collections/{id}/organization", Body::Rest),
        write("folder_create", "Create a folder", "Create a playlist folder.", object(vec![("title", title(), true)]), Method::POST, "/api/music/folders", Body::Rest),
        write("folder_rename", "Rename a folder", "Rename a playlist folder.", object(vec![("id", uuid(), true), ("title", title(), true)]), Method::PATCH, "/api/music/folders/{id}", Body::Rest),
        write("folder_delete", "Delete a folder", "Delete a folder; its playlists are kept.", object(vec![("id", uuid(), true)]), Method::DELETE, "/api/music/folders/{id}", Body::None).destructive(),
    ]
}
