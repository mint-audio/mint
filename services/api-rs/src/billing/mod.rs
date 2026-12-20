//! Memberships: what each plan includes, who has which, and the way to paying for one.
//! Nothing here does anything unless the launcher's `[billing]` is on (`MINT_BILLING`), and nobody is asked for money
//! until an administrator opens the sign-up. Mint only sells music its owner may sell, so sign-up stays closed with a live
//! Stripe key while the library has songs that came from a plugin without a license for selling (`admin::UNSOLD`). With a
//! test key nothing is sold, so it can be tried with any library. Another key shuts sign-up until an administrator opens it again.
mod admin;
pub(crate) mod connection;
pub(crate) mod legal;
mod public;
pub(crate) mod stripe;
#[cfg(test)]
mod tests;

use super::{browser_utilities::bounded_json, *};
use browser_auth::{fail, reply};
use serde_json::{json, Value};
use sqlx::postgres::PgRow;

pub(super) const GRACE_DAYS: i32 = 7;

pub(super) fn on() -> bool {
    std::env::var("MINT_BILLING").is_ok_and(|value| value == "true")
}

pub(super) fn routes() -> Router<State> {
    let router = Router::new().merge(legal::routes()).merge(public::routes()).route("/api/billing", get(mine));
    if !on() {
        return router;
    }
    router
        .route("/api/billing/checkout", axum::routing::post(checkout))
        .route("/api/billing/portal", axum::routing::post(portal))
        .route("/api/billing/refresh", axum::routing::post(refresh))
        .route("/api/billing/step", axum::routing::post(step))
        .route("/api/billing/webhook", axum::routing::post(stripe::webhook))
        .merge(admin::routes())
}

pub(super) fn oops(_: impl std::fmt::Debug) -> Response {
    fail(StatusCode::SERVICE_UNAVAILABLE, "Plans are unavailable. Try again later.")
}

/// Who asks; a change has to come from Mint itself.
pub(super) async fn member(state: &State, headers: &HeaderMap, change: bool) -> Result<PlaybackSession, Response> {
    if !browser_utilities::same_origin(state, headers, change) {
        return Err(fail(StatusCode::FORBIDDEN, "Same-origin requests only."));
    }
    browser_session(state, headers, "Sign in again.").await
}

pub(super) async fn member_body(state: &State, request: Request, limit: usize) -> Result<(PlaybackSession, Value), Response> {
    let session = member(state, request.headers(), true).await?;
    if !browser_auth::json_content_type(request.headers()) {
        return Err(fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Send JSON."));
    }
    Ok((session, bounded_json(request, limit, "That is too much text.", "Send valid JSON.").await?))
}

/// Counts that somebody got this far, never who.
pub(super) async fn count(db: &PgPool, step: &str) {
    let _ = sqlx::query("INSERT INTO billing_days(day,step,n) VALUES(current_date,$1,1) ON CONFLICT (day,step) DO UPDATE SET n=billing_days.n+1")
        .bind(step).execute(db).await;
}

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub(super) enum Quality { Small, Standard, Best }

impl Quality {
    pub fn read(name: &str) -> Self {
        match name { "small" => Self::Small, "standard" => Self::Standard, _ => Self::Best }
    }
}

/// What is in a plan besides listening, and the perks that plugins bring ([`extra`]). Everything else in Mint belongs to
/// every plan.
pub(super) const PERKS: [(&str, &str); 4] = [
    ("downloads", "Downloads are"), ("mix", "Mixes are"), ("videos", "Music videos are"), ("assistant", "Ask Mint is"),
];

#[derive(Clone, Debug)]
pub(super) struct Access {
    /// A paid or given plan, or the free one; null where nothing is sold and for whoever was here before.
    plan: Option<Uuid>,
    quality: Quality,
    perks: Value,
    /// Also what plugins bring.
    all: bool,
    /// Nothing plays: there is no free plan and no membership.
    locked: bool,
}

impl Access {
    fn everything() -> Self {
        Self { plan: None, quality: Quality::Best, perks: PERKS.iter().map(|(name, _)| (name.to_string(), json!(true))).collect::<serde_json::Map<_, _>>().into(), all: true, locked: false }
    }
    pub fn has(&self, perk: &str) -> bool { !self.locked && (self.all || self.perks[perk] == true) }
}

/// The perks of the plugins that are on, for the pages about plans.
pub(super) async fn extra(state: &State) -> Value {
    plugins::perks(state).await.iter().map(|perk| json!({"id": perk.id, "name": perk.name, "pitch": perk.pitch})).collect()
}

/// The plan somebody has, decided in one place for every part of Mint.
pub(super) async fn access(db: &PgPool, user: Uuid) -> Result<Access, sqlx::Error> {
    if !on() {
        return Ok(Access::everything());
    }
    let row = sqlx::query(
        "SELECT s.opened_at IS NULL OR u.role='admin' OR u.created_at<s.opened_at AS free_pass, p.id, p.quality, p.perks \
         FROM users u LEFT JOIN billing_settings s ON true \
         LEFT JOIN memberships m ON m.user_id=u.id AND ((m.status IN ('trialing','active') AND (m.ends_at IS NULL OR m.ends_at>now()-interval '3 days')) \
           OR (m.status='past_due' AND coalesce(m.late_since,now())>now()-make_interval(days=>$2))) \
         LEFT JOIN LATERAL (SELECT * FROM plans WHERE id=m.plan_id OR (m.plan_id IS NULL AND state='open' AND month_cents=0) ORDER BY position LIMIT 1) p ON true \
         WHERE u.id=$1",
    ).bind(user).bind(GRACE_DAYS).fetch_optional(db).await?;
    let Some(row) = row else { return Err(sqlx::Error::RowNotFound) };
    if row.try_get("free_pass")? {
        return Ok(Access::everything());
    }
    Ok(match row.try_get::<Option<Uuid>, _>("id")? {
        Some(plan) => Access { plan: Some(plan), quality: Quality::read(row.try_get("quality")?), perks: row.try_get("perks")?, all: false, locked: false },
        None => Access { plan: None, quality: Quality::Small, perks: json!({}), all: false, locked: true },
    })
}

pub(super) fn upgrade(perk: &str, message: String) -> Response {
    reply(StatusCode::PAYMENT_REQUIRED, json!({"error": message, "upgrade": perk}))
}

/// What a request needs beyond being signed in.
fn needs(path: &str, query: Option<&str>) -> Option<&'static str> {
    if path.starts_with("/api/player/audio/") {
        return Some(if query.is_some_and(|query| query.split('&').any(|part| part == "download=1")) { "downloads" } else { "listen" });
    }
    if path.starts_with("/api/player/video/") { return Some("videos"); }
    if path == "/api/assistant/messages" { return Some("assistant"); }
    None
}

/// Where Stripe's pages lead back to. Somebody who came from the app isn't signed in to the browser, so they get a page that only says it is done.
fn back(body: &Value, origin: &str) -> String { format!("{origin}{}", if body["app"] == true { "/plans/done" } else { "/app/plan" }) }

/// Stands in front of everything a plan can leave out, so no page and no app has to be trusted with it.
pub(super) async fn guard(AxumState(state): AxumState<State>, request: Request, next: Next) -> Response {
    let Some(need) = needs(request.uri().path(), request.uri().query()) else { return next.run(request).await };
    let hash = app_auth::session_hash(request.headers()).or_else(|| web_cookie_hash(request.headers()));
    let Some(hash) = hash else { return next.run(request).await };
    let user = sqlx::query_scalar::<_, Uuid>("SELECT user_id FROM sessions WHERE id=$1 AND expires_at>now()").bind(hash).fetch_optional(&state.db);
    let user = match timeout(IO_TIMEOUT, user).await {
        Ok(Ok(Some(user))) => user,
        // The route says what is wrong with the session.
        Ok(Ok(None)) => return next.run(request).await,
        _ => return oops(()),
    };
    match timeout(IO_TIMEOUT, access(&state.db, user)).await {
        Ok(Ok(access)) if access.locked => upgrade("listen", "Choose a plan to start listening.".into()),
        Ok(Ok(access)) if need == "listen" || access.has(need) => next.run(request).await,
        Ok(Ok(_)) => {
            let what = PERKS.iter().find(|(name, _)| *name == need).map_or("This is", |(_, what)| what);
            upgrade(need, format!("{what} not part of your plan."))
        }
        _ => oops(()),
    }
}

/// The best copy this member's plan plays, when the one asked for is better. `None` is the original.
pub(super) async fn allowed(state: &State, user: Uuid, asked: Option<proto::ConvertedFormat>, headers: &HeaderMap) -> Result<Option<proto::ConvertedFormat>, Response> {
    use proto::ConvertedFormat::*;
    if !on() {
        return Ok(asked);
    }
    let access = timeout(IO_TIMEOUT, access(&state.db, user)).await.map_err(oops)?.map_err(oops)?;
    if access.locked {
        return Err(upgrade("listen", "Choose a plan to start listening.".into()));
    }
    let agent = headers.get(header::USER_AGENT).and_then(|value| value.to_str().ok()).unwrap_or("");
    // Apple's players can't be counted on for Ogg.
    let mp3 = matches!(asked, Some(Mp3 | Mp3Small)) || ["iPhone", "iPad", "Macintosh", "AppleCoreMedia"].iter().any(|name| agent.contains(name)) && !agent.contains("Chrome/") && !agent.contains("Firefox/");
    Ok(match (access.quality, asked) {
        (Quality::Best, _) | (_, Some(OpusSmall | Mp3Small)) => asked,
        (Quality::Standard, _) => Some(if mp3 { Mp3 } else { OpusStandard }),
        (Quality::Small, _) => Some(if mp3 { Mp3Small } else { OpusSmall }),
    })
}

pub(super) struct Settings {
    pub data: Value,
    pub stripe: Value,
    pub opened_at: Option<DateTime<Utc>>,
}

pub(super) async fn settings(db: &PgPool) -> Result<Settings, sqlx::Error> {
    Ok(match sqlx::query("SELECT data,stripe,opened_at FROM billing_settings").fetch_optional(db).await? {
        Some(row) => Settings { data: row.try_get("data")?, stripe: row.try_get("stripe")?, opened_at: row.try_get("opened_at")? },
        None => Settings { data: json!({}), stripe: json!({}), opened_at: None },
    })
}

/// What somebody who makes an account meets: terms to agree to, and whether an account opens by itself.
pub(super) struct Joining { pub terms: bool, pub open: bool }

pub(super) async fn joining(db: &PgPool) -> Result<Joining, sqlx::Error> {
    let terms = sqlx::query_scalar("SELECT exists(SELECT 1 FROM legal_documents WHERE kind IN ('terms','privacy'))").fetch_one(db).await?;
    // Anybody can pay with a test card, so while testing an administrator still lets people in.
    Ok(Joining { terms, open: !stripe::testing() && selling(&settings(db).await?) })
}

/// Ends what an account pays, before the account goes or is shut.
pub(super) async fn stop_paying(db: &PgPool, user: Uuid) -> Result<(), Response> {
    if !on() { return Ok(()); }
    let subscription: Option<String> = sqlx::query_scalar("SELECT subscription FROM memberships WHERE user_id=$1 AND kind='stripe' AND status IN ('trialing','active','past_due')").bind(user).fetch_optional(db).await.map_err(oops)?.flatten();
    match subscription { Some(subscription) => stripe::stop(&subscription).await, None => Ok(()) }
}

/// Whether new memberships are sold. Whoever has one keeps it either way.
pub(super) fn selling(settings: &Settings) -> bool {
    on() && settings.opened_at.is_some() && settings.data["paused"] != true && connection::ready(settings)
}

pub(super) async fn admin_only(state: &State, headers: &HeaderMap, change: bool) -> Result<PlaybackSession, Response> {
    let session = member(state, headers, change).await?;
    let admin = sqlx::query_scalar::<_, bool>("SELECT role='admin' FROM users WHERE id=$1").bind(session.user_id).fetch_optional(&state.db).await.map_err(oops)?;
    if admin == Some(true) { Ok(session) } else { Err(fail(StatusCode::FORBIDDEN, "Admin access required.")) }
}

pub(super) async fn admin_body(state: &State, request: Request, limit: usize) -> Result<(PlaybackSession, Value), Response> {
    let session = admin_only(state, request.headers(), true).await?;
    let (_, body) = member_body(state, request, limit).await?;
    Ok((session, body))
}

pub(super) fn currency(data: &Value) -> &str { data["currency"].as_str().unwrap_or("usd") }

/// A plan as anybody may see it.
fn plan_view(row: &PgRow) -> Result<Value, sqlx::Error> {
    Ok(json!({
        "id": row.try_get::<Uuid, _>("id")?, "name": row.try_get::<String, _>("name")?, "blurb": row.try_get::<String, _>("blurb")?,
        "badge": row.try_get::<String, _>("badge")?, "points": row.try_get::<Vec<String>, _>("points")?,
        "quality": row.try_get::<String, _>("quality")?, "perks": row.try_get::<Value, _>("perks")?,
        "month": row.try_get::<Option<i32>, _>("month_cents")?, "year": row.try_get::<Option<i32>, _>("year_cents")?,
        "trialDays": row.try_get::<i32, _>("trial_days")?, "highlighted": row.try_get::<bool, _>("highlighted")?,
    }))
}

pub(super) async fn open_plans(db: &PgPool) -> Result<Vec<Value>, sqlx::Error> {
    sqlx::query("SELECT * FROM plans WHERE state='open' ORDER BY position,created_at").fetch_all(db).await?.iter().map(plan_view).collect()
}

fn offer_view(row: &PgRow) -> Result<Value, sqlx::Error> {
    Ok(json!({
        "code": row.try_get::<String, _>("code")?, "title": row.try_get::<String, _>("title")?, "percent": row.try_get::<i32, _>("percent")?,
        "months": row.try_get::<Option<i32>, _>("months")?, "plans": row.try_get::<Vec<Uuid>, _>("plan_ids")?,
        "audience": row.try_get::<String, _>("audience")?, "endsAt": row.try_get::<Option<DateTime<Utc>>, _>("ends_at")?,
    }))
}

const RUNNING: &str = "live AND coupon IS NOT NULL AND (ends_at IS NULL OR ends_at>now()) AND (max_uses IS NULL OR uses<max_uses)";

pub(super) async fn offers(db: &PgPool, audience: &[&str]) -> Result<Vec<Value>, sqlx::Error> {
    sqlx::query(&format!("SELECT * FROM offers WHERE {RUNNING} AND audience=ANY($1) ORDER BY percent DESC")).bind(audience).fetch_all(db).await?.iter().map(offer_view).collect()
}

pub(super) async fn membership(db: &PgPool, user: Uuid) -> Result<Option<PgRow>, sqlx::Error> {
    sqlx::query("SELECT m.*,p.name AS plan_name FROM memberships m LEFT JOIN plans p ON p.id=m.plan_id WHERE m.user_id=$1").bind(user).fetch_optional(db).await
}

pub(super) async fn view(state: &State, user: Uuid) -> Result<Value, sqlx::Error> {
    let db = &state.db;
    let (settings, access, mut row) = (settings(db).await?, access(db, user).await?, membership(db, user).await?);
    // Stripe says when something changes. If that got lost, asking once after the paid time ran out settles it.
    if let Some(stale) = row.as_ref().filter(|row| row.try_get::<Option<DateTime<Utc>>, _>("ends_at").ok().flatten().is_some_and(|end| end < Utc::now())
        && row.try_get::<DateTime<Utc>, _>("checked_at").is_ok_and(|at| at < Utc::now() - chrono::Duration::minutes(10))
        && row.try_get::<String, _>("status").is_ok_and(|status| status != "ended")) {
        if let Ok(Some(subscription)) = stale.try_get::<Option<String>, _>("subscription") {
            let _ = stripe::sync(db, &subscription).await;
            row = membership(db, user).await?;
        }
    }
    let status: String = row.as_ref().map_or(Ok("none".into()), |row| row.try_get("status"))?;
    let paying = row.as_ref().is_some_and(|row| row.try_get::<String, _>("kind").is_ok_and(|kind| kind == "stripe")) && matches!(status.as_str(), "trialing" | "active" | "past_due");
    let trialed = row.as_ref().is_some_and(|row| row.try_get("trialed").unwrap_or(false));
    let audience: &[&str] = if paying { &[] } else if status == "ended" { &["all", "back"] } else { &["all"] };
    let membership = match &row {
        Some(row) if status != "none" => json!({
            "plan": row.try_get::<Option<Uuid>, _>("plan_id")?, "name": row.try_get::<Option<String>, _>("plan_name")?, "status": status,
            "gift": row.try_get::<String, _>("kind")? == "gift", "every": row.try_get::<Option<String>, _>("every")?, "cents": row.try_get::<Option<i32>, _>("cents")?,
            "endsAt": row.try_get::<Option<DateTime<Utc>>, _>("ends_at")?, "cancelling": row.try_get::<bool, _>("cancelling")?,
        }),
        _ => Value::Null,
    };
    let (selling, extra, mut perks) = (selling(&settings), extra(state).await, access.perks.clone());
    if access.all { for perk in extra.as_array().into_iter().flatten().filter_map(|perk| perk["id"].as_str()) { perks[perk] = json!(true); } }
    Ok(json!({
        "available": on(), "selling": selling, "test": stripe::testing(), "currency": currency(&settings.data),
        // Nobody sells anything to people who have everything already.
        "everything": on() && settings.opened_at.is_some() && access.plan.is_none() && !access.locked,
        "plan": access.plan, "locked": access.locked, "quality": match access.quality { Quality::Small => "small", Quality::Standard => "standard", Quality::Best => "best" }, "perks": perks, "extra": extra,
        "membership": membership, "paying": paying, "trial": !trialed && !paying,
        "plans": if selling { open_plans(db).await? } else { vec![] }, "offers": if selling { offers(db, audience).await? } else { vec![] },
    }))
}

async fn mine(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    let session = match member(&state, &headers, false).await { Ok(session) => session, Err(response) => return response };
    match timeout(READ_TIMEOUT, view(&state, session.user_id)).await {
        Ok(Ok(body)) => reply(StatusCode::OK, body),
        _ => oops(()),
    }
}

/// Steps only a page can see. Everything else is counted where it happens.
async fn step(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (_, body) = match member_body(&state, request, 200).await { Ok(read) => read, Err(response) => return response };
    if body["step"] == "upgrade" { count(&state.db, "upgrade").await; }
    reply(StatusCode::OK, json!({"ok": true}))
}

/// Why an offer can't be used, or the offer.
async fn offer(db: &PgPool, code: &str, plan: Uuid, ended: bool) -> Result<Result<(Uuid, String), &'static str>, sqlx::Error> {
    let row = sqlx::query(&format!("SELECT id,coupon,plan_ids,audience,{RUNNING} AS running FROM offers WHERE upper(code)=upper($1)")).bind(code.trim()).fetch_optional(db).await?;
    let Some(row) = row else { return Ok(Err("There is no offer with that code.")) };
    if !row.try_get::<Option<bool>, _>("running")?.unwrap_or(false) { return Ok(Err("That offer is over.")); }
    let (plans, audience): (Vec<Uuid>, String) = (row.try_get("plan_ids")?, row.try_get("audience")?);
    if !plans.is_empty() && !plans.contains(&plan) { return Ok(Err("That offer is for another plan.")); }
    if audience == "stay" || (audience == "back" && !ended) { return Ok(Err("That offer isn’t for this account.")); }
    Ok(Ok((row.try_get("id")?, row.try_get("coupon")?)))
}

/// Leads to a page of Stripe: to pay for a first plan, or to confirm a change of plan with its exact price.
async fn checkout(AxumState(state): AxumState<State>, request: Request) -> Response {
    let origin = state.browser_origins.last().cloned().unwrap_or_default();
    let (session, body) = match member_body(&state, request, 2000).await { Ok(read) => read, Err(response) => return response };
    let work = async {
        let db = &state.db;
        let settings = settings(db).await.map_err(oops)?;
        if !selling(&settings) { return Err(fail(StatusCode::CONFLICT, "This Mint doesn’t sell plans right now.")); }
        if !legal::missing(db, session.user_id).await.map_err(oops)?.is_empty() {
            return Err(reply(StatusCode::CONFLICT, json!({"error": "Read and accept the terms first.", "accept": true})));
        }
        let every = if body["every"] == "year" { "year" } else { "month" };
        let plan = body["plan"].as_str().and_then(|id| Uuid::parse_str(id).ok());
        let row = sqlx::query("SELECT stripe,trial_days FROM plans WHERE id=$1 AND state='open'").bind(plan).fetch_optional(db).await.map_err(oops)?;
        let (Some(plan), Some(row)) = (plan, row) else { return Err(fail(StatusCode::NOT_FOUND, "That plan isn’t offered any more.")) };
        let ids: Value = row.try_get("stripe").map_err(oops)?;
        let Some(price) = ids[every].as_str().map(str::to_owned) else { return Err(fail(StatusCode::BAD_REQUEST, "That plan isn’t sold this way.")) };
        let had = membership(db, session.user_id).await.map_err(oops)?;
        let read = |name: &str| had.as_ref().and_then(|row| row.try_get::<Option<String>, _>(name).ok().flatten());
        let status = read("status").unwrap_or_default();
        let (customer, subscription, item) = (read("customer"), read("subscription"), read("item"));
        let back = back(&body, &origin);

        if let (Some(customer), Some(subscription), Some(item), true) = (&customer, &subscription, &item, matches!(status.as_str(), "trialing" | "active" | "past_due")) {
            let configuration = stripe::portal(db, &settings, &origin).await?;
            let mut form = vec![
                ("customer", customer.clone()), ("configuration", configuration), ("return_url", back.clone()),
                ("flow_data[type]", "subscription_update_confirm".into()),
                ("flow_data[subscription_update_confirm][subscription]", subscription.clone()),
                ("flow_data[subscription_update_confirm][items][0][id]", item.clone()),
                ("flow_data[subscription_update_confirm][items][0][price]", price),
                ("flow_data[subscription_update_confirm][items][0][quantity]", "1".into()),
                ("flow_data[after_completion][type]", "redirect".into()),
                ("flow_data[after_completion][redirect][return_url]", format!("{back}?changed=1")),
            ];
            if let Some(code) = body["code"].as_str().filter(|code| !code.trim().is_empty()) {
                let (_, coupon) = offer(db, code, plan, false).await.map_err(oops)?.map_err(|why| fail(StatusCode::BAD_REQUEST, why))?;
                form.push(("flow_data[subscription_update_confirm][discounts][0][coupon]", coupon));
            }
            let made = stripe::post("/v1/billing_portal/sessions", &form).await?;
            return Ok(reply(StatusCode::OK, json!({"url": made["url"]})));
        }

        let trialed = had.as_ref().is_some_and(|row| row.try_get("trialed").unwrap_or(false));
        let trial: i32 = row.try_get("trial_days").map_err(oops)?;
        let user = session.user_id.to_string();
        let mut form = vec![
            ("mode", "subscription".into()), ("line_items[0][price]", price), ("line_items[0][quantity]", "1".into()),
            ("client_reference_id", user.clone()), ("subscription_data[metadata][member]", user), ("subscription_data[metadata][plan]", plan.to_string()),
            ("success_url", format!("{back}?session={{CHECKOUT_SESSION_ID}}")), ("cancel_url", back),
        ];
        match &customer {
            Some(customer) => form.push(("customer", customer.clone())),
            None => form.push(("customer_email", sqlx::query_scalar("SELECT email FROM users WHERE id=$1").bind(session.user_id).fetch_one(db).await.map_err(oops)?)),
        }
        if settings.data["tax"] == true {
            form.push(("automatic_tax[enabled]", "true".into()));
            form.push(("tax_id_collection[enabled]", "true".into()));
            if customer.is_some() { form.push(("customer_update[address]", "auto".into())); form.push(("customer_update[name]", "auto".into())); }
        }
        if trial > 0 && !trialed { form.push(("subscription_data[trial_period_days]", trial.to_string())); }
        if let Some(code) = body["code"].as_str().filter(|code| !code.trim().is_empty()) {
            let (id, coupon) = offer(db, code, plan, status == "ended").await.map_err(oops)?.map_err(|why| fail(StatusCode::BAD_REQUEST, why))?;
            form.push(("discounts[0][coupon]", coupon));
            form.push(("subscription_data[metadata][offer]", id.to_string()));
        }
        let made = stripe::post("/v1/checkout/sessions", &form).await?;
        count(db, "checkout").await;
        Ok(reply(StatusCode::OK, json!({"url": made["url"], "session": made["id"]})))
    };
    match timeout(Duration::from_secs(30), work).await { Ok(Ok(response)) | Ok(Err(response)) => response, Err(_) => oops(()) }
}

/// Stripe's own page for cards, invoices and cancelling. Cancelling is one press away from Mint and never needs a message.
async fn portal(AxumState(state): AxumState<State>, request: Request) -> Response {
    let origin = state.browser_origins.last().cloned().unwrap_or_default();
    let (session, body) = match member_body(&state, request, 200).await { Ok(read) => read, Err(response) => return response };
    let work = async {
        let db = &state.db;
        let row = membership(db, session.user_id).await.map_err(oops)?;
        let read = |name: &str| row.as_ref().and_then(|row| row.try_get::<Option<String>, _>(name).ok().flatten());
        let Some(customer) = read("customer") else { return Err(fail(StatusCode::NOT_FOUND, "There are no payments on this account.")) };
        let configuration = stripe::portal(db, &settings(db).await.map_err(oops)?, &origin).await?;
        let mut form = vec![("customer", customer), ("configuration", configuration), ("return_url", back(&body, &origin))];
        if body["cancel"] == true {
            let Some(subscription) = read("subscription") else { return Err(fail(StatusCode::NOT_FOUND, "There is nothing to cancel.")) };
            form.push(("flow_data[type]", "subscription_cancel".into()));
            form.push(("flow_data[subscription_cancel][subscription]", subscription));
            form.push(("flow_data[after_completion][type]", "redirect".into()));
            form.push(("flow_data[after_completion][redirect][return_url]", format!("{}?changed=1", back(&body, &origin))));
            let stay: Option<String> = sqlx::query_scalar(&format!("SELECT coupon FROM offers WHERE {RUNNING} AND audience='stay' ORDER BY percent DESC LIMIT 1")).fetch_optional(db).await.map_err(oops)?;
            if let Some(coupon) = stay {
                form.push(("flow_data[subscription_cancel][retention][type]", "coupon_offer".into()));
                form.push(("flow_data[subscription_cancel][retention][coupon_offer][coupon]", coupon));
            }
        }
        let made = stripe::post("/v1/billing_portal/sessions", &form).await?;
        Ok(reply(StatusCode::OK, json!({"url": made["url"]})))
    };
    match timeout(Duration::from_secs(30), work).await { Ok(Ok(response)) | Ok(Err(response)) => response, Err(_) => oops(()) }
}

/// Back from Stripe: looks at once instead of waiting for its message.
async fn refresh(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (session, body) = match member_body(&state, request, 500).await { Ok(read) => read, Err(response) => return response };
    let work = async {
        let db = &state.db;
        let subscription = match body["session"].as_str().filter(|id| id.starts_with("cs_") && id.len() < 200 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')) {
            Some(id) => {
                let paid = stripe::get(&format!("/v1/checkout/sessions/{id}")).await?;
                if paid["client_reference_id"] != session.user_id.to_string() { return Err(fail(StatusCode::FORBIDDEN, "That payment belongs to another account.")); }
                paid["subscription"].as_str().map(str::to_owned)
            }
            None => membership(db, session.user_id).await.map_err(oops)?.and_then(|row| row.try_get("subscription").ok().flatten()),
        };
        if let Some(subscription) = subscription { stripe::sync(db, &subscription).await?; }
        Ok(reply(StatusCode::OK, view(&state, session.user_id).await.map_err(oops)?))
    };
    match timeout(Duration::from_secs(30), work).await { Ok(Ok(response)) | Ok(Err(response)) => response, Err(_) => oops(()) }
}
