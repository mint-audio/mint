use super::*;
use crate::schema::*;

pub fn tools() -> Vec<Tool> {
    // `ytmusic` is what the server calls its own search; older agents still send it.
    let source = || described(default(choice(&["catalog", "ytmusic", "musicbrainz", "spotify"]), "catalog"), "`catalog` is this server's own music search.");
    vec![
        custom("whoami", "Current member", "The signed-in member (id, name, role) and the Mint server the agent is acting on.", true, object(vec![]), |_api, _args, who| {
            Box::pin(async move { Ok(json!({"id": who.id, "name": who.name, "email": who.email, "role": who.role, "server": who.server})) })
        }),
        read("home", "Home recommendations", "The member's Home: recommendation shelves and recent additions.", object(vec![]), "/api/music/home", &[]),
        read("discover", "Discovery shelves", "Discovery shelves and mixes tailored to the member's taste.", object(vec![]), "/api/music/discover", &[]),
        read("library_search", "Search the library", "Search songs, albums, artists and playlists that are in the Mint library or the member's collections.",
            object(vec![("query", default(text(0, 100), ""), false), ("page", page(), false)]), "/api/music/library", &[("query", "q"), ("page", "page")]),
        custom("catalog_search", "Search the music catalog", "Search outside music catalogs for songs, albums or artists that may not be in the library yet. Use `request_recording` to add a result.", true,
            object(vec![("query", text(1, 256), true), ("source", source(), false), ("kind", default(choice(&["song", "album", "artist"]), "song"), false), ("country", described(text(2, 2), "Two-letter lowercase market, Spotify only"), false)]),
            |api, args, _| {
                Box::pin(async move {
                    let source = match args["source"].as_str() { None | Some("catalog") => "ytmusic", Some(other) => other };
                    let mut query = vec![("q", args["query"].clone()), ("source", json!(source))];
                    query.extend(["kind", "country"].into_iter().filter_map(|name| Some((name, args.get(name)?.clone()))));
                    api.get("/api/music/catalog/search", &query).await
                })
            }),
        custom("catalog_artist", "Artist page", "An artist’s page by the id from catalog_search, optionally with their songs.", true,
            object(vec![("id", text(1, 200), true), ("songs", default(boolean(), false), false)]), |api, args, _| {
                Box::pin(async move {
                    let id = segment(str_arg(&args, "id")?);
                    let songs = args["songs"].as_bool().unwrap_or(false);
                    api.get(&format!("/api/music/catalog/ytmusic/artist/{id}{}", if songs { "/songs" } else { "" }), &[]).await
                })
            }),
        read("catalog_album", "Album page", "An album or playlist by the id from catalog_search.", object(vec![("id", text(1, 200), true)]), "/api/music/catalog/ytmusic/album/{id}", &[]),
        read("catalog_chart", "Chart", "A provider chart by slug with the availability of each entry in Mint.", object(vec![("slug", text(1, 200), true)]), "/api/music/catalog/ytmusic/chart/{slug}", &[]),
        {
            let mut tool = write("tracks_get", "Track details by id", "Title, artist, album, artwork and duration for up to 100 track ids.", object(vec![("ids", list(uuid(), 1, 100), true)]), Method::POST, "/api/player/items", Body::Rest);
            tool.read_only = true;
            tool
        },
        read("track_info", "Technical track info", "Codec, duration, size, where the song came from (`origin`) and MusicBrainz identifiers for one track.", object(vec![("id", uuid(), true)]), "/api/player/info/{id}", &[]),
        read("track_lyrics", "Track lyrics", "Synced or plain lyrics for a track, with timing offset and correction alternatives.", object(vec![("id", uuid(), true)]), "/api/player/lyrics/{id}", &[]),
        read("track_lyrics_matches", "Find lyric matches", "Search for alternative lyrics for a track.", object(vec![("id", uuid(), true), ("query", text(2, 150), true)]), "/api/player/lyrics/{id}/matches", &[("query", "q")]),
        write("track_lyrics_correct", "Correct a track's lyrics", "Choose a lyrics match, shift the timing offset (-30000..30000 ms), or reset to the default.",
            object(vec![("id", uuid(), true), ("lyricsId", int(1, i64::MAX), false), ("offsetMs", int(-30_000, 30_000), false), ("reset", boolean(), false)]), Method::POST, "/api/player/lyrics/{id}/matches", Body::Rest),
        write("request_recording", "Request a recording", "Ask Mint to acquire a catalog result (use the signed `token` from catalog_search). Optionally like it once it arrives.",
            object(vec![("token", text(1, 10_000), true), ("youtubeUrl", described(text(1, 2048), "A link to the exact version of the song, for servers that can use one. Usually left out."), false), ("like", boolean(), false)]), Method::POST, "/api/music/acquisition/requests", Body::Rest),
        read("search_requests", "Recording search requests", "The member's pending and past music requests with their progress.", object(vec![]), "/api/music/search/requests", &[]),
        write("search_request_create", "Request music by name", "Ask Mint to find and add a song or album by free-text name.", object(vec![("query", text(1, 100), true)]), Method::POST, "/api/music/search/requests", Body::Rest),
        write("search_request_action", "Retry or cancel a music request", "Retry or cancel one of the member's music requests.", object(vec![("id", uuid(), true), ("action", choice(&["retry", "cancel"]), true)]), Method::POST, "/api/music/search/requests", Body::Rest),
        read("acquisition_status", "Acquisition status", "Progress of an album or song acquisition started with request_recording.", object(vec![("id", text(1, 200), true)]), "/api/music/acquisition/cobalt/{id}", &[]),
        read("likes_list", "Liked songs", "The member's liked songs.", object(vec![("page", page(), false)]), "/api/music/likes", &[("page", "page")]),
        switch("like_set", "Like or unlike a song", "Like or remove the like from a track.", object(vec![("trackId", uuid(), true), ("liked", boolean(), true)]), "liked", "/api/music/likes/{trackId}"),
        switch("exclusion_set", "Exclude a song from recommendations", "Stop (or resume) recommending a track.", object(vec![("trackId", uuid(), true), ("excluded", boolean(), true)]), "excluded", "/api/music/exclusions/{trackId}"),
        switch("artist_exclusion_set", "Exclude an artist from recommendations", "Stop (or resume) recommending everything by a track's artist.", object(vec![("trackId", uuid(), true), ("excluded", boolean(), true)]), "excluded", "/api/music/exclusions/{trackId}/artist"),
        read("history_list", "Listening history", "Recently played tracks.", object(vec![("page", page(), false)]), "/api/music/history", &[("page", "page")]),
        custom("history_delete", "Delete listening history", "Remove one history entry by id, or clear all history when no id is given.", false, object(vec![("id", uuid(), false)]), |api, args, _| {
            Box::pin(async move {
                let path = match args.get("id").and_then(Value::as_str) {
                    Some(id) => format!("/api/music/history/{}", segment(id)),
                    None => "/api/music/history".into(),
                };
                api.send(Method::DELETE, &path, &[], None).await
            })
        }).destructive(),
        read("followed_artists", "Followed artists", "Artists the member follows.", object(vec![]), "/api/music/artist-follows", &[]),
        custom("artist_follow", "Follow or unfollow an artist", "Follow or unfollow an artist by id. New releases of a followed artist are added to the member's library.", false,
            object(vec![("artistId", text(1, 200), true), ("follow", boolean(), true)]), |api, args, _| {
                Box::pin(async move {
                    let id = segment(str_arg(&args, "artistId")?);
                    let path = format!("/api/music/artist-follows/{id}");
                    if !args["follow"].as_bool().unwrap_or(false) {
                        return api.send(Method::DELETE, &path, &[], None).await;
                    }
                    let artist = api.get(&format!("/api/music/catalog/ytmusic/artist/{id}"), &[]).await?;
                    let mut body = json!({"name": artist["name"]});
                    if artist["thumbnail_url"].is_string() {
                        body["thumbnailUrl"] = artist["thumbnail_url"].clone();
                    }
                    api.send(Method::PUT, &path, &[], Some(body)).await
                })
            }),
        read("saved_albums", "Saved albums", "Albums the member saved.", object(vec![]), "/api/music/albums", &[]),
        switch("album_save", "Save or remove an album", "Save an album to the library or remove it.", object(vec![("albumId", text(1, 200), true), ("saved", boolean(), true)]), "saved", "/api/music/albums/{albumId}"),
        switch("library_pin", "Pin or unpin a library item", "Keep a saved album, followed artist, saved station or joined Blend at the top of the library. Playlists are pinned with collection_organize.", object(vec![("kind", choice(&["album", "artist", "station", "blend"]), true), ("id", text(1, 200), true), ("pinned", boolean(), true)]), "pinned", "/api/music/pins/{kind}/{id}"),
        read("preferences_get", "Listening preferences", "Private-session state plus liked and excluded track ids and excluded artists.", object(vec![]), "/api/music/preferences", &[]),
        custom("private_session_set", "Toggle private session", "Turn private session on or off. Private sessions are not added to listening history.", false, object(vec![("enabled", boolean(), true)]), |api, args, _| {
            Box::pin(async move { api.send(Method::PATCH, "/api/music/preferences", &[], Some(json!({"privateSession": args["enabled"]}))).await })
        }),
        read("users_search", "Find members", "Search active members by name, for inviting collaborators.", object(vec![("query", text(2, 100), true)]), "/api/music/users/search", &[("query", "q")]),
        read("djx_config", "DJX configuration", "Whether the DJX voice DJ is enabled and its voices and personas.", object(vec![]), "/api/player/djx", &[]),
        read("import_overview", "Music imports", "Which one-time imports are available, and the member’s past import runs.", object(vec![]), "/api/spotify-import", &[]),
        write("report_submit", "Submit an issue report", "File an issue report as the signed-in member, for example when you notice a broken song, wrong lyrics or an app problem.",
            object(vec![("category", choice(&["playback", "lyrics", "music-info", "app", "other"]), true), ("message", text(1, 2000), true), ("context", described(text(0, 300), "Short human-readable context such as 'Song title — Artist'"), false)]), Method::POST, "/api/issue-reports", Body::Rest),
    ]
}
