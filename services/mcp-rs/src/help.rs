//! The help: what `/support`, the admin portal and the assistant read.
//!
//! It stays true in three ways. The articles in `docs/help` ship with the release they describe and leave out what is
//! turned off here. Some pages are written by the code itself (what the assistant can do, the launcher's settings).
//! And this server adds its own: searches that found nothing are counted, and an administrator answers them, by hand
//! or with a draft from the assistant.

use crate::{agent, auth, error, json_response, Context};
use axum::{
    extract::{rejection::JsonRejection, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    routing::{get, put},
    Json, Router,
};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;

pub(crate) const SLUG: usize = 60;

const WRITTEN: &[(&str, &str)] = &include!("help_list.rs");
const SETTINGS: &str = include_str!("../../mint-launcher/src/tui/app.rs");

#[derive(Clone)]
pub(crate) struct Help {
    pub db: PgPool,
    pub origins: Vec<String>,
}

#[derive(Clone, Debug)]
struct Article {
    slug: String,
    title: String,
    summary: String,
    topic: String,
    body: String,
    /// Only for whoever runs this Mint.
    admin: bool,
    published: bool,
}

pub(crate) fn routes(help: Help) -> Router {
    Router::new()
        .route("/api/help", get(list))
        .route("/api/help/search", get(search))
        .route("/api/help/articles/{slug}", get(read).post(vote))
        .route("/api/admin/help", get(overview))
        .route("/api/admin/help/{slug}", put(write).delete(remove))
        .with_state(Arc::new(help))
}

fn on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| !value.trim().is_empty() && value != "false")
}

/// What plugins bring right now: `sing` for a voice control, `mix` for songs taken apart, `dj` for somebody who hosts the music.
static HERE: std::sync::RwLock<std::collections::BTreeSet<&'static str>> = std::sync::RwLock::new(std::collections::BTreeSet::new());

/// Says whether a plugin brings `what`, so that articles about it are there or not.
pub fn here(what: &'static str, yes: bool) {
    let mut known = HERE.write().unwrap_or_else(|e| e.into_inner());
    if yes { known.insert(what); } else { known.remove(what); }
}

/// What an article can ask for with `needs:` or `{{if name}}…{{end}}`. Whether plugins are on comes from
/// the database, so `plugins` is answered by [`shipped`].
pub(crate) fn has(feature: &str) -> bool {
    match feature {
        // A plugin with a whole catalog. `mintd` turns the catalog's music search off at start when none has one.
        "catalog" => on("MINT_CATALOG_URL") && std::env::var("CATALOG_RS_YTMUSIC_SEARCH_ENABLED").map_or(true, |value| !value.eq_ignore_ascii_case("false")),
        "imports" => on("MINT_ACQUISITION_AUTHORIZED"),
        "videos" => on("MINT_MUSIC_VIDEOS"),
        "mix" | "sing" | "dj" => HERE.read().unwrap_or_else(|e| e.into_inner()).contains(feature),
        "apps" => on("MINT_SUBSONIC"),
        "translate" => on("MINT_TRANSLATE_URL"),
        "game" => on("MINT_GAME_TEXTURES"),
        "assistant" => on("MINT_ASSISTANT_URL"),
        "billing" => on("MINT_BILLING"),
        _ => false,
    }
}

/// Leaves out `{{if name}}…{{end}}` when that isn't turned on here.
fn fitted(text: &str, has: impl Fn(&str) -> bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("{{if ") {
        out.push_str(before);
        let Some((name, after)) = after.split_once("}}") else { break };
        let Some((inside, after)) = after.split_once("{{end}}") else { break };
        if has(name.trim()) {
            out.push_str(inside);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `key: value` lines between two `---`, then Markdown.
fn parse(slug: &str, text: &str) -> Option<(Article, Option<String>)> {
    let (head, body) = text.strip_prefix("---\n")?.split_once("\n---\n")?;
    let head: BTreeMap<_, _> = head.lines().filter_map(|line| line.split_once(':')).map(|(key, value)| (key.trim(), value.trim().to_owned())).collect();
    let get = |key: &str| head.get(key).cloned();
    Some((
        Article { slug: slug.into(), title: get("title")?, summary: get("summary")?, topic: get("topic")?, body: body.trim().into(), admin: head.contains_key("admin"), published: true },
        get("needs"),
    ))
}

/// The launcher's settings as it describes them itself.
fn settings() -> String {
    let quoted = |line: &str, key: &str| Some(line.split_once(&format!("{key}: \""))?.1.split_once("\",")?.0.replace("\\\"", "\""));
    let mut out = String::from("Run `mint` on the computer Mint is on and open **Settings**, or use `mint config set NAME VALUE`. Then run `mint restart`.\n");
    let mut last = String::new();
    for line in SETTINGS.lines().filter(|line| line.trim_start().starts_with("Field { key: \"")) {
        let (Some(key), Some(label), Some(about)) = (quoted(line, "key"), quoted(line, "label"), quoted(line, "help")) else { continue };
        let section = key.split('.').next().unwrap_or("").to_owned();
        if section != last {
            let mut name = section.clone();
            if let Some(first) = name.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            out.push_str(&format!("\n## {name}\n\n"));
            last = section;
        }
        out.push_str(&format!("- **{label}** (`{key}`): {about}\n"));
    }
    out
}

/// Everything the assistant can do, read from its tools.
fn abilities(admin: bool) -> String {
    let mut out = String::from("Ask in your own words; these are the things it can do. It asks you first before it deletes anything.\n\n");
    for tool in crate::tools::catalog().iter().filter(|tool| tool.admin == admin) {
        out.push_str(&format!("- **{}**: {}\n", tool.title, tool.description.split(". ").next().unwrap_or("").trim_end_matches('.')));
    }
    out
}

/// Whether any plugin brings music here: one on the web, or a program next to Mint.
async fn plugins(db: &PgPool) -> bool {
    std::env::var("MINT_PLUGINS").map_or(true, |value| value != "false")
        && sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM plugins WHERE enabled)").fetch_one(db).await.unwrap_or(false)
}

fn shipped(plugins: bool) -> Vec<Article> {
    let has = |feature: &str| if feature == "plugins" { plugins } else { has(feature) };
    let generated = |slug: &str, title: &str, summary: &str, topic: &str, body: String, admin: bool| Article { slug: slug.into(), title: title.into(), summary: summary.into(), topic: topic.into(), body, admin, published: true };
    let mut all: Vec<_> = WRITTEN
        .iter()
        .filter_map(|(slug, text)| parse(slug, text))
        .filter(|(_, needs)| needs.as_deref().is_none_or(|needs| has(needs)))
        .map(|(mut article, _)| {
            for text in [&mut article.title, &mut article.summary, &mut article.body] { *text = fitted(text, &has); }
            article
        })
        .collect();
    if has("assistant") {
        all.push(generated("what-the-assistant-can-do", "Everything the assistant can do", "The full list, always up to date", "Assistant", abilities(false), false));
        all.push(generated("assistant-for-administrators", "What the assistant can do for administrators", "Stations, accounts, reports and downloads", "Running Mint", abilities(true), true));
    }
    all.push(generated("launcher-settings", "Every launcher setting", "What each one does, from the launcher itself", "Running Mint", settings(), true));
    all
}

/// Articles of this server come first and replace the ones Mint brings.
async fn articles(db: &PgPool, admin: bool) -> Result<Vec<Article>, sqlx::Error> {
    let rows = sqlx::query("SELECT slug,title,summary,topic,body,published FROM help_articles ORDER BY title").fetch_all(db).await?;
    let mut all: Vec<_> = rows
        .iter()
        .map(|row| Article { slug: row.get("slug"), title: row.get("title"), summary: row.get("summary"), topic: row.get("topic"), body: row.get("body"), admin: false, published: row.get("published") })
        .collect();
    for article in shipped(plugins(db).await) {
        match all.iter_mut().find(|own| own.slug == article.slug) {
            // What only administrators may read stays theirs when one of them rewrites it.
            Some(own) if own.published => own.admin = article.admin,
            _ => all.push(article),
        }
    }
    Ok(all.into_iter().filter(|article| article.published && (admin || !article.admin)).collect())
}

pub(crate) async fn index(db: &PgPool, admin: bool) -> String {
    let all = articles(db, admin).await.unwrap_or_default();
    all.iter().map(|article| format!("- {}: {}. {}", article.slug, article.title, article.summary)).collect::<Vec<_>>().join("\n")
}

struct Reader {
    id: Uuid,
    admin: bool,
}

/// Whoever is signed in. The help can be read without, so anything else is nobody.
async fn reader(help: &Help, headers: &HeaderMap) -> Option<Reader> {
    let cookie = headers.get(header::COOKIE).and_then(|value| value.to_str().ok()).and_then(|all| all.split(';').find_map(|pair| pair.trim().strip_prefix("mint_session=")));
    let (token, app) = match cookie {
        Some(token) => (percent_decode_str(token).decode_utf8().ok()?.into_owned(), false),
        None => (crate::bearer(headers)?.strip_prefix("ma_")?.to_owned(), true),
    };
    if token.is_empty() || token.len() > 4096 {
        return None;
    }
    let row = sqlx::query("SELECT u.id,u.role::text AS role FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=$1 AND s.expires_at>now() AND u.status='active'").bind(auth::sha256_hex(&token)).fetch_optional(&help.db).await.ok()??;
    Some(Reader { id: row.get("id"), admin: !app && row.get::<String, _>("role") == "admin" })
}

async fn keeper(help: &Help, headers: &HeaderMap, change: bool) -> Result<(), Response> {
    let here = headers.get(header::ORIGIN).and_then(|origin| origin.to_str().ok()).is_some_and(|origin| help.origins.iter().any(|allowed| allowed == origin));
    if change && !here {
        return Err(error(StatusCode::FORBIDDEN, "Same-origin requests only."));
    }
    match reader(help, headers).await {
        Some(reader) if reader.admin => Ok(()),
        Some(_) => Err(error(StatusCode::FORBIDDEN, "Only administrators can change the help.")),
        None => Err(error(StatusCode::UNAUTHORIZED, "Sign in to continue.")),
    }
}

fn down() -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, "The help is unavailable. Try again.")
}

fn brief(article: &Article) -> Value {
    json!({"slug": article.slug, "title": article.title, "summary": article.summary, "topic": article.topic, "admin": article.admin})
}

async fn list(State(help): State<Arc<Help>>, headers: HeaderMap) -> Response {
    let reader = reader(&help, &headers).await;
    let Ok(all) = articles(&help.db, reader.as_ref().is_some_and(|reader| reader.admin)).await else { return down() };
    let contact = std::env::var("MINT_SUPPORT_EMAIL").ok().filter(|email| !email.trim().is_empty());
    json_response(StatusCode::OK, json!({"articles": all.iter().map(brief).collect::<Vec<_>>(), "contact": contact, "assistant": has("assistant"), "signedIn": reader.is_some()}))
}

#[derive(Deserialize)]
struct Asked {
    #[serde(default)]
    q: String,
    /// Still writing, so finding nothing means nothing yet.
    #[serde(default)]
    typing: Option<String>,
}

fn words(text: &str) -> Vec<String> {
    const SMALL: [&str; 24] = ["the", "and", "how", "can", "does", "what", "why", "for", "with", "you", "are", "not", "get", "use", "from", "this", "that", "mint", "when", "where", "doesnt", "dont", "have", "want"];
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|word| word.replace('\'', ""))
        .filter(|word| word.chars().count() > 2 && !SMALL.contains(&word.as_str()))
        .map(|word| word.strip_suffix("ing").filter(|stem| stem.len() > 3).or_else(|| word.strip_suffix('s')).unwrap_or(&word).to_owned())
        .collect()
}

fn found<'a>(all: &'a [Article], question: &str) -> Vec<&'a Article> {
    let words = words(question);
    let mut scored: Vec<_> = all
        .iter()
        .filter_map(|article| {
            let (title, about, body) = (article.title.to_lowercase(), format!("{} {}", article.summary, article.topic).to_lowercase(), article.body.to_lowercase());
            let each: Vec<_> = words.iter().map(|word| usize::from(title.contains(word.as_str())) * 6 + usize::from(about.contains(word.as_str())) * 3 + body.matches(word.as_str()).count().min(4)).collect();
            let hits = each.iter().filter(|score| **score > 0).count();
            (hits * 2 >= words.len().max(1) && hits > 0).then(|| (hits * 10 + each.iter().sum::<usize>(), article))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    scored.into_iter().take(8).map(|(_, article)| article).collect()
}

async fn search(State(help): State<Arc<Help>>, Query(asked): Query<Asked>, headers: HeaderMap) -> Response {
    let question: String = asked.q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().chars().filter(|c| !c.is_control()).take(100).collect();
    let reader = reader(&help, &headers).await;
    let Ok(all) = articles(&help.db, reader.as_ref().is_some_and(|reader| reader.admin)).await else { return down() };
    let found = found(&all, &question);
    if found.is_empty() && reader.is_some() && asked.typing.is_none() && question.chars().count() > 2 {
        // Bounded, so that nobody can fill the database with nonsense.
        let _ = sqlx::query("INSERT INTO help_gaps(question) SELECT $1 WHERE (SELECT count(*) FROM help_gaps)<500 OR EXISTS(SELECT 1 FROM help_gaps WHERE question=$1) ON CONFLICT(question) DO UPDATE SET times=help_gaps.times+1,last_at=now()").bind(&question).execute(&help.db).await;
    }
    json_response(StatusCode::OK, json!({"articles": found.into_iter().map(brief).collect::<Vec<_>>()}))
}

async fn read(State(help): State<Arc<Help>>, Path(slug): Path<String>, headers: HeaderMap) -> Response {
    let reader = reader(&help, &headers).await;
    let Ok(all) = articles(&help.db, reader.as_ref().is_some_and(|reader| reader.admin)).await else { return down() };
    let Some(article) = all.iter().find(|article| article.slug == slug) else { return error(StatusCode::NOT_FOUND, "There is no such article.") };
    let voted: Option<bool> = match &reader {
        Some(reader) => sqlx::query_scalar("SELECT helpful FROM help_votes WHERE slug=$1 AND user_id=$2").bind(&slug).bind(reader.id).fetch_optional(&help.db).await.unwrap_or(None),
        None => None,
    };
    let mut body = brief(article);
    body["body"] = json!(article.body);
    body["voted"] = json!(voted);
    body["more"] = all.iter().filter(|other| other.topic == article.topic && other.slug != article.slug).take(4).map(brief).collect();
    json_response(StatusCode::OK, body)
}

#[derive(Deserialize)]
struct Vote {
    helpful: bool,
}

async fn vote(State(help): State<Arc<Help>>, Path(slug): Path<String>, headers: HeaderMap, body: Result<Json<Vote>, JsonRejection>) -> Response {
    let Some(reader) = reader(&help, &headers).await else { return error(StatusCode::UNAUTHORIZED, "Sign in to continue.") };
    let Ok(Json(vote)) = body else { return error(StatusCode::BAD_REQUEST, "Say whether it helped.") };
    let Ok(all) = articles(&help.db, reader.admin).await else { return down() };
    if !all.iter().any(|article| article.slug == slug) {
        return error(StatusCode::NOT_FOUND, "There is no such article.");
    }
    match sqlx::query("INSERT INTO help_votes(slug,user_id,helpful) VALUES($1,$2,$3) ON CONFLICT(slug,user_id) DO UPDATE SET helpful=$3,created_at=now()").bind(&slug).bind(reader.id).bind(vote.helpful).execute(&help.db).await {
        Ok(_) => json_response(StatusCode::OK, json!({"ok": true})),
        Err(_) => down(),
    }
}

async fn overview(State(help): State<Arc<Help>>, headers: HeaderMap) -> Response {
    if let Err(response) = keeper(&help, &headers, false).await {
        return response;
    }
    let read = async {
        let own = sqlx::query("SELECT slug,title,summary,topic,body,published FROM help_articles ORDER BY updated_at DESC").fetch_all(&help.db).await?;
        let gaps = sqlx::query("SELECT question,times FROM help_gaps ORDER BY times DESC,last_at DESC LIMIT 50").fetch_all(&help.db).await?;
        let votes = sqlx::query("SELECT slug,count(*) FILTER(WHERE helpful) AS up,count(*) FILTER(WHERE NOT helpful) AS down FROM help_votes GROUP BY slug").fetch_all(&help.db).await?;
        Ok::<_, sqlx::Error>((own, gaps, votes))
    };
    let Ok((own, gaps, votes)) = read.await else { return down() };
    let votes: BTreeMap<String, (i64, i64)> = votes.iter().map(|row| (row.get("slug"), (row.get("up"), row.get("down")))).collect();
    let scored = |mut article: Value| {
        let (up, down) = article["slug"].as_str().and_then(|slug| votes.get(slug)).copied().unwrap_or_default();
        article["up"] = json!(up);
        article["down"] = json!(down);
        article
    };
    json_response(StatusCode::OK, json!({
        "own": own.iter().map(|row| scored(json!({"slug": row.get::<String, _>("slug"), "title": row.get::<String, _>("title"), "summary": row.get::<String, _>("summary"), "topic": row.get::<String, _>("topic"), "body": row.get::<String, _>("body"), "published": row.get::<bool, _>("published")}))).collect::<Vec<_>>(),
        "shipped": shipped(plugins(&help.db).await).iter().map(|article| scored(brief(article))).collect::<Vec<_>>(),
        "gaps": gaps.iter().map(|row| json!({"question": row.get::<String, _>("question"), "times": row.get::<i32, _>("times")})).collect::<Vec<_>>(),
        "assistant": has("assistant"),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    title: String,
    summary: String,
    topic: String,
    body: String,
    #[serde(default)]
    published: bool,
    /// The unanswered question this answers; it is crossed off the list.
    #[serde(default)]
    answers: Option<String>,
}

fn named(slug: &str) -> bool {
    !slug.is_empty() && slug.len() <= SLUG && slug.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

async fn write(State(help): State<Arc<Help>>, Path(slug): Path<String>, headers: HeaderMap, body: Result<Json<Written>, JsonRejection>) -> Response {
    if let Err(response) = keeper(&help, &headers, true).await {
        return response;
    }
    let Ok(Json(article)) = body else { return error(StatusCode::BAD_REQUEST, "Mint could not read that article.") };
    let size = |text: &str, most: usize| (1..=most).contains(&text.trim().chars().count());
    if !named(&slug) || !size(&article.title, 100) || article.summary.chars().count() > 200 || !size(&article.topic, 40) || !size(&article.body, 20_000) {
        return error(StatusCode::BAD_REQUEST, "An article needs a title, a topic, some text and a short address like my-article.");
    }
    let saved = async {
        sqlx::query("INSERT INTO help_articles(slug,title,summary,topic,body,published) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(slug) DO UPDATE SET title=$2,summary=$3,topic=$4,body=$5,published=$6,updated_at=now()")
            .bind(&slug).bind(article.title.trim()).bind(article.summary.trim()).bind(article.topic.trim()).bind(article.body.trim()).bind(article.published)
            .execute(&help.db).await?;
        if let (Some(question), true) = (&article.answers, article.published) {
            sqlx::query("DELETE FROM help_gaps WHERE question=$1").bind(question).execute(&help.db).await?;
        }
        Ok::<_, sqlx::Error>(())
    };
    match saved.await {
        Ok(()) => json_response(StatusCode::OK, json!({"slug": slug})),
        Err(_) => down(),
    }
}

/// Deletes an article of this server, or with `?question=` one unanswered question.
async fn remove(State(help): State<Arc<Help>>, Path(slug): Path<String>, Query(query): Query<BTreeMap<String, String>>, headers: HeaderMap) -> Response {
    if let Err(response) = keeper(&help, &headers, true).await {
        return response;
    }
    let done = match query.get("question") {
        Some(question) => sqlx::query("DELETE FROM help_gaps WHERE question=$1").bind(question).execute(&help.db).await,
        None => sqlx::query("DELETE FROM help_articles WHERE slug=$1").bind(&slug).execute(&help.db).await,
    };
    match done {
        Ok(_) => json_response(StatusCode::OK, json!({"ok": true})),
        Err(_) => down(),
    }
}

#[derive(Deserialize)]
pub(crate) struct Wish {
    question: String,
}

/// A first version of an article, written by the assistant from what the help already says and from what Mint can do.
pub(crate) async fn draft(State(ctx): State<Arc<Context>>, headers: HeaderMap, body: Result<Json<Wish>, JsonRejection>) -> Response {
    let who = match agent::principal(&ctx, &headers, true).await {
        Ok(who) => who,
        Err(response) => return response,
    };
    if who.role != "admin" {
        return error(StatusCode::FORBIDDEN, "Only administrators can change the help.");
    }
    let Ok(Json(wish)) = body else { return error(StatusCode::BAD_REQUEST, "What is the article about?") };
    let question: String = wish.question.chars().filter(|c| !c.is_control()).take(300).collect();
    let Ok(all) = articles(&ctx.db, true).await else { return down() };
    let mut known = String::new();
    for article in found(&all, &question).into_iter().take(5) {
        known.push_str(&format!("## {} ({})\n{}\n\n", article.title, article.slug, article.body.chars().take(6000).collect::<String>()));
    }
    let topics: std::collections::BTreeSet<_> = all.iter().filter(|article| !article.admin).map(|article| article.topic.as_str()).collect();
    let system = format!(
        "You write help articles for Mint, a music service. Plain words, short steps, Markdown with ## headings and lists, no heading at the top. \
        Say only what the material supports. If it doesn't answer the question, write what is known and put [CHECK: …] where an administrator has to fill something in.\n\
        Answer with JSON only: {{\"slug\":\"lowercase-words\",\"title\":\"…\",\"summary\":\"one line\",\"topic\":\"one of: {}\",\"body\":\"…\"}}\n\n# Material\n{known}\n# What Mint can do\n{}",
        topics.into_iter().collect::<Vec<_>>().join(", "),
        abilities(false),
    );
    let text = match agent::once(&ctx, &system, &format!("Members ask: {question}")).await {
        Ok(text) => text,
        Err(why) => return error(StatusCode::BAD_GATEWAY, &why),
    };
    let article = text.find('{').zip(text.rfind('}')).filter(|(start, end)| start < end).and_then(|(start, end)| serde_json::from_str::<Value>(&text[start..=end]).ok());
    match article {
        Some(article) if article["body"].is_string() && article["title"].is_string() => json_response(StatusCode::OK, article),
        _ => error(StatusCode::BAD_GATEWAY, "The assistant didn’t write an article. Try again."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_article_is_whole_and_every_link_in_it_leads_somewhere() {
        let all: Vec<_> = WRITTEN.iter().map(|(slug, text)| parse(slug, text).unwrap_or_else(|| panic!("{slug}")).0).collect();
        assert!(all.len() > 15);
        for article in &all {
            assert!(named(&article.slug) && article.title.len() <= 100 && article.summary.len() <= 200 && article.body.len() > 100, "{}", article.slug);
            assert_eq!(article.body.matches("{{if ").count(), article.body.matches("{{end}}").count(), "{}", article.slug);
            for link in article.body.split("(/support/").skip(1).filter_map(|rest| rest.split(')').next()) {
                assert!(all.iter().any(|other| other.slug == link) || ["what-the-assistant-can-do", "launcher-settings"].contains(&link), "{} links to {link}", article.slug);
            }
        }
        let files = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/help")).unwrap().count();
        assert_eq!(files, all.iter().filter(|article| !article.admin).count(), "docs/help and help_list.rs differ");
    }

    #[test]
    fn what_is_turned_off_is_left_out() {
        let text = "One{{if a}} two{{end}}{{if b}} three{{end}} four";
        assert_eq!(fitted(text, |name| name == "b"), "One three four");
    }

    #[test]
    fn the_code_writes_its_own_pages() {
        let settings = settings();
        assert!(settings.contains("## Features") && settings.contains("`features.music_videos`") && !settings.contains("`features.sing`"), "{settings}");
        assert!(abilities(false).contains("Make a mix") && !abilities(false).contains("Retry failed"));
    }

    #[test]
    fn questions_find_their_article() {
        let all = shipped(true);
        for (question, slug) in [("how do i start a jam", "jams"), ("crossfade", "sound"), ("my song won't play", "a-song-wont-play"), ("forgot password", "sign-in")] {
            assert!(found(&all, question).iter().take(2).any(|article| article.slug == slug), "{question}: {:?}", found(&all, question).iter().map(|a| &a.slug).collect::<Vec<_>>());
        }
        assert!(found(&all, "zzzz").is_empty() && found(&all, "").is_empty());
    }
}
