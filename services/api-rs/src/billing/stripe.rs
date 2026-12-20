//! Talks to Stripe. Cards never pass through Mint: paying, changing and cancelling happen on Stripe's pages.
use super::*;
use hmac::{Hmac, Mac};
use std::sync::OnceLock;

/// The shapes below belong to this version, whatever the account's default is.
pub const VERSION: &str = "2024-06-20";

fn key() -> Option<String> { std::env::var("MINT_STRIPE_KEY").ok().filter(|key| !key.is_empty()) }
pub fn connected() -> bool { key().is_some() }
/// Test keys take no real money.
pub fn testing() -> bool { key().is_some_and(|key| key.starts_with("sk_test_") || key.starts_with("rk_test_")) }
pub fn listening() -> bool { std::env::var("MINT_STRIPE_WEBHOOK").is_ok_and(|secret| !secret.is_empty()) }

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    // A kept connection belongs to the test that opened it and ends with it.
    CLIENT.get_or_init(|| reqwest::Client::builder().pool_max_idle_per_host(if cfg!(test) { 0 } else { 8 }).timeout(Duration::from_secs(20)).redirect(reqwest::redirect::Policy::none()).build().unwrap_or_default())
}

async fn call(method: reqwest::Method, path: &str, form: Option<&[(&str, String)]>) -> Result<Value, Response> {
    let Some(key) = key() else { return Err(fail(StatusCode::SERVICE_UNAVAILABLE, "Payments aren’t connected yet.")) };
    let base = std::env::var("MINT_STRIPE_API").unwrap_or_else(|_| "https://api.stripe.com".into());
    let mut request = client().request(method, format!("{base}{path}")).bearer_auth(key).header("Stripe-Version", VERSION);
    if let Some(form) = form {
        let mut body = url::form_urlencoded::Serializer::new(String::new());
        for (name, value) in form { body.append_pair(name, value); }
        request = request.header("Content-Type", "application/x-www-form-urlencoded").body(body.finish());
    }
    let down = |error: reqwest::Error| { eprintln!("stripe {path}: {error:?}"); fail(StatusCode::BAD_GATEWAY, "Stripe didn’t answer. Try again in a moment.") };
    let answer = request.send().await.map_err(down)?;
    let status = answer.status();
    let body: Value = serde_json::from_slice(&answer.bytes().await.map_err(down)?).unwrap_or(Value::Null);
    if status.is_success() {
        return Ok(body);
    }
    let said = body["error"]["message"].as_str().unwrap_or("no reason given").to_owned();
    eprintln!("stripe {path} {status}: {said}");
    Err(reply(StatusCode::BAD_GATEWAY, json!({"error": "Stripe couldn’t do that. Try again later.", "stripe": said})))
}
pub async fn post(path: &str, form: &[(&str, String)]) -> Result<Value, Response> { call(reqwest::Method::POST, path, Some(form)).await }
pub async fn get(path: &str) -> Result<Value, Response> { call(reqwest::Method::GET, path, None).await }

/// Stops charging at once, for an account that is being deleted.
pub async fn stop(subscription: &str) -> Result<(), Response> {
    match call(reqwest::Method::DELETE, &format!("/v1/subscriptions/{subscription}"), None).await {
        Ok(_) => Ok(()),
        // Cancelled before, so there is nothing left to stop.
        Err(error) => match get(&format!("/v1/subscriptions/{subscription}")).await {
            Ok(now) if now["status"] == "canceled" => Ok(()),
            _ => Err(error),
        },
    }
}

/// Makes the product and prices a plan needs. A price at Stripe never changes, so a new amount is a new price, and
/// whoever pays the old one keeps it.
pub async fn sync_plan(name: &str, blurb: &str, currency: &str, month: Option<i32>, year: Option<i32>, had: &Value) -> Result<Value, Response> {
    let mut ids = had.clone();
    let mut about = vec![("name", name.to_owned())];
    if !blurb.is_empty() { about.push(("description", blurb.to_owned())); }
    let path = had["product"].as_str().map_or("/v1/products".to_owned(), |id| format!("/v1/products/{id}"));
    ids["product"] = post(&path, &about).await?["id"].clone();
    for (every, cents) in [("month", month), ("year", year)] {
        let amount = format!("{every}_cents");
        let cents = cents.filter(|cents| *cents > 0);
        if cents.map(i64::from) == had[&amount].as_i64() && (cents.is_none() || had["currency"] == currency) { continue; }
        ids[every] = match cents {
            Some(cents) => post("/v1/prices", &[
                ("product", ids["product"].as_str().unwrap_or("").to_owned()), ("currency", currency.to_owned()), ("unit_amount", cents.to_string()),
                ("recurring[interval]", every.to_owned()),
            ]).await?["id"].clone(),
            None => Value::Null,
        };
        ids[&amount] = json!(cents);
        if let Some(old) = had[every].as_str() { let _ = post(&format!("/v1/prices/{old}"), &[("active", "false".into())]).await; }
    }
    ids["currency"] = json!(currency);
    Ok(ids)
}

pub async fn coupon(title: &str, percent: i32, months: Option<i32>) -> Result<String, Response> {
    let mut form = vec![("name", title.chars().take(40).collect()), ("percent_off", percent.to_string())];
    match months {
        Some(months) => { form.push(("duration", "repeating".into())); form.push(("duration_in_months", months.to_string())); }
        None => form.push(("duration", "once".into())),
    }
    post("/v1/coupons", &form).await?["id"].as_str().map(str::to_owned).ok_or_else(|| oops(()))
}

/// The rules of Stripe's account page: every open plan can be switched to, and cancelling always works.
/// It is made again whenever the plans or the words on it changed.
pub async fn portal(db: &PgPool, settings: &Settings, origin: &str) -> Result<String, Response> {
    let mut form = vec![
        ("business_profile[privacy_policy_url]".to_owned(), format!("{origin}/legal/privacy")), ("business_profile[terms_of_service_url]".into(), format!("{origin}/legal/terms")),
        ("features[invoice_history][enabled]".into(), "true".into()), ("features[payment_method_update][enabled]".into(), "true".into()),
        ("features[customer_update][enabled]".into(), "true".into()), ("features[customer_update][allowed_updates][0]".into(), "address".into()), ("features[customer_update][allowed_updates][1]".into(), "tax_id".into()),
        ("features[subscription_cancel][enabled]".into(), "true".into()), ("features[subscription_cancel][mode]".into(), "at_period_end".into()),
        ("features[subscription_cancel][cancellation_reason][enabled]".into(), "true".into()),
        ("features[subscription_update][enabled]".into(), "true".into()), ("features[subscription_update][default_allowed_updates][0]".into(), "price".into()),
        ("features[subscription_update][default_allowed_updates][1]".into(), "promotion_code".into()),
        ("features[subscription_update][proration_behavior]".into(), "always_invoice".into()),
    ];
    for (at, reason) in ["too_expensive", "missing_features", "switched_service", "unused", "other"].iter().enumerate() {
        form.push((format!("features[subscription_cancel][cancellation_reason][options][{at}]"), (*reason).into()));
    }
    let plans: Vec<Value> = sqlx::query_scalar("SELECT stripe FROM plans WHERE state='open' AND stripe->>'product' IS NOT NULL ORDER BY position,created_at").fetch_all(db).await.map_err(oops)?;
    for (at, ids) in plans.iter().filter(|ids| ids["month"].is_string() || ids["year"].is_string()).enumerate() {
        let product = format!("features[subscription_update][products][{at}]");
        form.push((format!("{product}[product]"), ids["product"].as_str().unwrap_or("").into()));
        for (n, price) in ["month", "year"].iter().filter_map(|every| ids[*every].as_str()).enumerate() { form.push((format!("{product}[prices][{n}]"), price.into())); }
    }
    let print = hash(&format!("{form:?}"));
    if settings.stripe["portal_print"] == print {
        if let Some(id) = settings.stripe["portal"].as_str() { return Ok(id.into()); }
    }
    let form: Vec<_> = form.iter().map(|(name, value)| (name.as_str(), value.clone())).collect();
    let id = post("/v1/billing_portal/configurations", &form).await?["id"].as_str().ok_or_else(|| oops(()))?.to_owned();
    sqlx::query("UPDATE billing_settings SET stripe=stripe||$1").bind(json!({"portal": id, "portal_print": print})).execute(db).await.map_err(oops)?;
    Ok(id)
}

/// Brings one membership up to what Stripe says now. The order in which messages arrive doesn't matter that way.
pub async fn sync(db: &PgPool, subscription: &str) -> Result<(), Response> {
    if !subscription.starts_with("sub_") || !subscription.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') { return Err(fail(StatusCode::BAD_REQUEST, "Invalid subscription.")); }
    let now = get(&format!("/v1/subscriptions/{subscription}")).await?;
    let item = &now["items"]["data"][0];
    let (Some(member), Some(price)) = (now["metadata"]["member"].as_str().and_then(|id| Uuid::parse_str(id).ok()), item["price"]["id"].as_str()) else {
        // The account may sell other things as well.
        return Ok(());
    };
    let status = match now["status"].as_str().unwrap_or("") {
        "trialing" => "trialing",
        "active" => "active",
        "past_due" => "past_due",
        // Not paid yet, or never: that isn't a membership.
        "incomplete" | "incomplete_expired" => return Ok(()),
        _ => "ended",
    };
    let at = |value: &Value| value.as_i64().and_then(|at| DateTime::from_timestamp(at, 0));
    let ends = if status == "ended" { at(&now["ended_at"]) } else { at(&now["current_period_end"]).or_else(|| at(&item["current_period_end"])) };
    // A plan is found by its product, which stays the same when its price changes.
    let plan: Option<Uuid> = sqlx::query_scalar("SELECT id FROM plans WHERE stripe->>'product'=$1").bind(item["price"]["product"].as_str()).fetch_optional(db).await.map_err(oops)?;
    let mut tx = db.begin().await.map_err(oops)?;
    // One after another for each member.
    if sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE id=$1 FOR UPDATE").bind(member).fetch_optional(&mut *tx).await.map_err(oops)?.is_none() { return Ok(()); }
    let had = sqlx::query("SELECT status,subscription,kind FROM memberships WHERE user_id=$1").bind(member).fetch_optional(&mut *tx).await.map_err(oops)?;
    let before: String = had.as_ref().map_or(Ok("none".into()), |row| row.try_get("status")).map_err(oops)?;
    // An older subscription that ended says nothing about the one that replaced it, or about a plan that was given.
    if status == "ended" && had.as_ref().is_some_and(|row| row.try_get::<Option<String>, _>("subscription").ok().flatten().is_some_and(|known| known != subscription) || row.try_get::<String, _>("kind").is_ok_and(|kind| kind == "gift")) { return Ok(()); }
    let offer = now["metadata"]["offer"].as_str().and_then(|id| Uuid::parse_str(id).ok());
    sqlx::query(
        "INSERT INTO memberships(user_id,plan_id,kind,status,every,cents,customer,subscription,item,ends_at,cancelling,trialed,late_since,offer_id) \
         VALUES($1,$2,'stripe',$3,$4,$5,$6,$7,$8,$9,$10,$11,CASE WHEN $3='past_due' THEN now() END,(SELECT id FROM offers WHERE id=$12)) \
         ON CONFLICT (user_id) DO UPDATE SET plan_id=coalesce(excluded.plan_id,memberships.plan_id),kind='stripe',status=excluded.status,every=excluded.every,cents=excluded.cents,customer=excluded.customer,\
         subscription=excluded.subscription,item=excluded.item,ends_at=excluded.ends_at,cancelling=excluded.cancelling,trialed=memberships.trialed OR excluded.trialed,\
         late_since=CASE WHEN excluded.status='past_due' THEN coalesce(memberships.late_since,now()) END,offer_id=coalesce(excluded.offer_id,memberships.offer_id),checked_at=now()",
    )
    .bind(member).bind(plan).bind(status).bind(item["price"]["recurring"]["interval"].as_str().filter(|every| matches!(*every, "month" | "year")))
    .bind(item["price"]["unit_amount"].as_i64().and_then(|cents| i32::try_from(cents).ok())).bind(now["customer"].as_str()).bind(subscription).bind(item["id"].as_str())
    .bind(ends).bind(now["cancel_at_period_end"] == true).bind(now["trial_start"].is_i64()).bind(offer)
    .execute(&mut *tx).await.map_err(oops)?;
    // An offer is used up when somebody joins with it, once.
    let joined = matches!(before.as_str(), "none" | "ended") && status != "ended";
    if joined { if let Some(offer) = offer { sqlx::query("UPDATE offers SET uses=uses+1 WHERE id=$1").bind(offer).execute(&mut *tx).await.map_err(oops)?; } }
    tx.commit().await.map_err(oops)?;
    let _ = price;
    match (before.as_str(), status) {
        ("none" | "ended", "trialing") => count(db, "trial").await,
        ("none" | "ended" | "trialing", "active") => count(db, "paid").await,
        ("trialing" | "active" | "past_due", "ended") => count(db, "ended").await,
        _ => {}
    }
    Ok(())
}

/// Only Stripe knows the secret its messages are signed with; one that is older than five minutes may be a repeat.
pub(super) fn signed(secret: &str, header: &str, body: &[u8], now: i64) -> bool {
    let part = |name: &'static str| header.split(',').filter_map(move |part| part.trim().strip_prefix(name)?.strip_prefix('='));
    let Some(at) = part("t").next().filter(|at| at.parse::<i64>().is_ok_and(|at| (now - at).abs() <= 300)) else { return false };
    part("v1").any(|given| {
        let (Ok(given), Ok(mut mac)) = (hex::decode(given), Hmac::<Sha256>::new_from_slice(secret.as_bytes())) else { return false };
        mac.update(at.as_bytes());
        mac.update(b".");
        mac.update(body);
        mac.verify_slice(&given).is_ok()
    })
}

pub(super) async fn webhook(AxumState(state): AxumState<State>, request: Request) -> Response {
    let Some(secret) = std::env::var("MINT_STRIPE_WEBHOOK").ok().filter(|secret| !secret.is_empty()) else { return fail(StatusCode::NOT_FOUND, "Not connected.") };
    let signature = request.headers().get("stripe-signature").and_then(|value| value.to_str().ok()).unwrap_or("").to_owned();
    let Ok(Ok(body)) = timeout(IO_TIMEOUT, to_bytes(request.into_body(), 512 * 1024)).await else { return fail(StatusCode::BAD_REQUEST, "Unreadable.") };
    if !signed(&secret, &signature, &body, Utc::now().timestamp()) { return fail(StatusCode::BAD_REQUEST, "Wrong signature."); }
    let Ok(event) = serde_json::from_slice::<Value>(&body) else { return fail(StatusCode::BAD_REQUEST, "Unreadable.") };
    let (id, kind, object) = (event["id"].as_str().unwrap_or(""), event["type"].as_str().unwrap_or(""), &event["data"]["object"]);
    let subscription = if kind.starts_with("customer.subscription.") { object["id"].as_str() } else { object["subscription"].as_str() };
    let known = sqlx::query_scalar::<_, bool>("SELECT exists(SELECT 1 FROM billing_events WHERE id=$1)").bind(id).fetch_one(&state.db).await;
    match known { Ok(true) => return reply(StatusCode::OK, json!({"ok": true})), Ok(false) => {} Err(_) => return oops(()) }
    if let Some(subscription) = subscription {
        // Stripe sends it again when this fails, so nothing is marked as done before it is.
        if let Err(response) = sync(&state.db, subscription).await { return response; }
    }
    let _ = sqlx::query("INSERT INTO billing_events(id,kind) VALUES($1,$2) ON CONFLICT DO NOTHING").bind(id).bind(kind).execute(&state.db).await;
    let _ = sqlx::query("DELETE FROM billing_events WHERE at<now()-interval '60 days'").execute(&state.db).await;
    reply(StatusCode::OK, json!({"ok": true}))
}
