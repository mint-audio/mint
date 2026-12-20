use super::*;
use crate::schema::*;

const BASE: &str = "/api/admin/issue-reports";
const CATEGORIES: [&str; 5] = ["playback", "lyrics", "music-info", "app", "other"];

fn report_path(args: &Value) -> Result<String, ApiError> {
    Ok(format!("{BASE}/{}", segment(str_arg(args, "id")?)))
}

async fn append_note(api: &Api, args: &Value, prefix: &str, note: &str) -> Result<Value, ApiError> {
    api.post(&format!("{}/notes", report_path(args)?), json!({"body": format!("{prefix}{note}")})).await
}

/// Resolve or reopen, recording the reason as a note first so the history explains the change.
async fn change_status(api: &Api, args: &Value, action: &str, prefix: &str) -> Result<Value, ApiError> {
    if let Some(note) = args.get("note").and_then(Value::as_str) {
        append_note(api, args, prefix, note).await?;
    }
    let path = report_path(args)?;
    api.post(&format!("{path}/{action}"), json!({})).await?;
    api.get(&path, &[]).await
}

/// The song title of a report's "Song — Artist" context.
fn song_title(context: &str) -> &str {
    context.split(['—', '–']).next().unwrap_or("").trim()
}

/// Library records matching the title in the report's context.
async fn likely_tracks(api: &Api, context: Option<&str>) -> Vec<Value> {
    let title = context.map(song_title).filter(|title| !title.is_empty());
    let Some(title) = title else { return Vec::new() };
    match api.get("/api/music/library", &[("q", title.into())]).await {
        Ok(found) => found["tracks"].as_array().map(|tracks| tracks.iter().take(5).cloned().collect()).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

fn failure(error: ApiError) -> Value {
    json!({"error": error.message})
}

async fn investigate(api: Api, args: Value) -> Result<Value, ApiError> {
    let report = api.get(&report_path(&args)?, &[]).await?;
    let candidates = likely_tracks(&api, report["context"].as_str()).await;
    let mut evidence = Map::new();
    if let Some(track) = candidates.first().and_then(|track| track["id"].as_str()) {
        let track = segment(track);
        evidence.insert("info".into(), api.get(&format!("/api/player/info/{track}"), &[]).await.unwrap_or_else(failure));
        if report["category"] == "lyrics" {
            evidence.insert("lyrics".into(), api.get(&format!("/api/player/lyrics/{track}"), &[]).await.unwrap_or_else(failure));
        }
    }
    if matches!(report["category"].as_str(), Some("playback" | "music-info")) {
        evidence.insert("failedAcquisitions".into(), api.get("/api/admin/acquisition-jobs", &[("state", "failed".into())]).await.unwrap_or_else(failure));
    }
    Ok(json!({"report": report, "candidateTracks": candidates, "evidence": evidence}))
}

async fn summary(api: Api) -> Result<Value, ApiError> {
    let search = format!("{BASE}/search");
    let mut open = Map::new();
    let mut total = 0;
    for category in CATEGORIES {
        let found = api.get(&search, &[("status", "open".into()), ("category", category.into()), ("limit", 1.into())]).await?;
        let count = found["total"].as_i64().unwrap_or(0);
        total += count;
        open.insert(category.into(), count.into());
    }
    let oldest = if total > 0 {
        api.get(&search, &[("status", "open".into()), ("limit", 1.into()), ("offset", (total - 1).into())]).await?["reports"][0].clone()
    } else {
        Value::Null
    };
    Ok(json!({"open": open, "openTotal": total, "oldestOpen": oldest}))
}

pub fn tools() -> Vec<Tool> {
    let note = |description: &str| described(text(1, 2000), description);
    vec![
        read("reports_list", "Search issue reports", "List member-submitted issue reports (newest first). Filter by status, category or free text over the message, context and reporter. Use `total` and `offset` to page.",
            object(vec![("status", default(choice(&["open", "resolved", "all"]), "open"), false), ("category", choice(&CATEGORIES), false), ("query", described(text(1, 200), "Text to find in the message, context, or reporter name/email"), false), ("limit", default(int(1, 100), 25), false), ("offset", default(int(0, 1_000_000), 0), false)]),
            "/api/admin/issue-reports/search", &[("status", "status"), ("category", "category"), ("query", "q"), ("limit", "limit"), ("offset", "offset")]).admin(),
        custom("reports_summary", "Summarize open reports", "Counts of open reports per category plus the oldest open report, to decide what to investigate first.", true, object(vec![]), |api, _args, _| Box::pin(summary(api))).admin(),
        read("report_get", "Read an issue report", "One report with its full message, context, reporter and every triage note.", object(vec![("id", uuid(), true)]), "/api/admin/issue-reports/{id}", &[]).admin(),
        custom("report_investigate", "Gather evidence for a report", "Read a report and collect evidence: its notes, the library tracks matching the reported song, and for the first match the track details, lyrics availability and acquisition failures. Start here, then add a note with what you found.", true,
            object(vec![("id", uuid(), true)]), |api, args, _| Box::pin(investigate(api, args))).admin(),
        custom("report_add_note", "Add a triage note", "Record findings, hypotheses or next steps on a report without changing its status. Notes are visible to other administrators.", false,
            object(vec![("id", uuid(), true), ("note", text(1, 2000), true)]), |api, args, _| {
                Box::pin(async move { append_note(&api, &args, "", str_arg(&args, "note")?).await })
            }).admin(),
        custom("report_resolve", "Mark a report resolved", "Mark a report resolved, recording an optional resolution note first. Only resolve once the problem is fixed or confirmed not to be a bug.", false,
            object(vec![("id", uuid(), true), ("note", note("What was found or done"), false)]), |api, args, _| {
                Box::pin(async move { change_status(&api, &args, "resolve", "Resolved: ").await })
            }).admin(),
        custom("report_reopen", "Reopen a report", "Reopen a resolved report, recording why as a note.", false,
            object(vec![("id", uuid(), true), ("note", note("Why it is being reopened"), false)]), |api, args, _| {
                Box::pin(async move { change_status(&api, &args, "reopen", "Reopened: ").await })
            }).admin(),
    ]
}

#[cfg(test)]
mod tests {
    use super::song_title;

    #[test]
    fn title_is_the_part_before_the_artist() {
        assert_eq!(song_title("2005 (interlude) — $NOT"), "2005 (interlude)");
        assert_eq!(song_title("Plain title"), "Plain title");
    }
}
