//! SQL predicate for the original-audio endpoint. Bind music root as $1 and tracks as t.

// The import item owns an upload even before the worker creates user_tracks.
/// Everyone else's songs pass, unless this member only gets clean ones.
pub(super) fn upload_access(user: &str) -> String {
    format!(
        r#"({clean} AND (t.source IS DISTINCT FROM 'upload' OR EXISTS (
            SELECT 1 FROM spotify_import_items i JOIN spotify_imports p ON p.id=i.import_id
            WHERE i.user_track_id=t.id AND p.user_id={user}
        ) OR EXISTS (
            SELECT 1 FROM user_tracks u WHERE u.track_id=t.id AND u.user_id={user} AND u.origin='upload'
        )))"#,
        clean = clean_access(&format!("={user}"))
    )
}

/// Keeps explicit songs from `users` who only get clean ones; `=$2` or `=ANY($3)` says who.
pub(super) fn clean_access(users: &str) -> String {
    format!("(t.explicit IS NOT TRUE OR NOT EXISTS (SELECT 1 FROM users c WHERE c.clean_only AND c.id{users}))")
}
