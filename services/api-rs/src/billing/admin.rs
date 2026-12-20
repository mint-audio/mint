//! Everything an administrator decides about plans: what they cost, offers, gifts, and when sign-up opens.
use super::*;

const LIMIT: usize = 20_000;

pub(super) fn routes() -> Router<State> {
    use axum::routing::{post, put};
    Router::new()
        .route("/api/admin/billing", get(show))
        .route("/api/admin/billing/settings", put(change_settings))
        .route("/api/admin/billing/open", put(open))
        .route("/api/admin/billing/plans", post(save_plan))
        .route("/api/admin/billing/plans/{id}", put(save_plan).delete(remove_plan))
        .route("/api/admin/billing/offers", post(add_offer))
        .route("/api/admin/billing/offers/{id}", put(change_offer))
        .route("/api/admin/billing/gift", put(gift))
}

async fn answer(work: impl Future<Output = Result<Value, Response>>) -> Response {
    match timeout(Duration::from_secs(45), work).await { Ok(Ok(body)) => reply(StatusCode::OK, body), Ok(Err(response)) => response, Err(_) => oops(()) }
}

/// Songs nobody may sell: from the built-in downloads, or from a plugin without a license that allows selling. A file
/// that came from another source than the song's own counts as that source's (`origin.source`, see `supply::sent`). A
/// license is non-commercial when its name or address says "NC" as a word of its own, "noncommercial", "non-commercial"
/// or "/by-nc". Share-alike and no-derivatives licenses are fine.
const UNSOLD: &str = "WITH unsold AS (SELECT origin FROM tracks WHERE file_path IS NOT NULL AND ((source='cobalt' OR youtube_video_id IS NOT NULL) AND origin->>'source' IS NULL \
    OR (origin IS NOT NULL AND (btrim(concat(origin->'license'->>'name',' ',origin->'license'->>'url'))='' \
      OR concat(origin->'license'->>'name',' ',origin->'license'->>'url') ~ '\\mNC\\M' \
      OR concat(origin->'license'->>'name',' ',origin->'license'->>'url') ~* '(noncommercial|non-commercial|/by-nc)'))))";

/// What has to be true before anybody is asked for money.
async fn ready(db: &PgPool, settings: &Settings) -> Result<Vec<Value>, sqlx::Error> {
    let filled = ["business", "address", "country", "email"].iter().all(|name| settings.data[*name].as_str().is_some_and(|value| !value.trim().is_empty()));
    let row = sqlx::query(&format!(
        "{UNSOLD} SELECT (SELECT count(DISTINCT kind) FROM legal_documents WHERE kind IN ('terms','privacy','refunds')) AS pages,\
         (SELECT count(*) FROM plans WHERE state='open' AND (month_cents>0 OR year_cents>0)) AS plans,\
         (SELECT count(*) FROM unsold) AS songs,\
         (SELECT array_agg(name ORDER BY name) FROM (SELECT DISTINCT left(btrim(origin->>'from'),60) AS name FROM unsold \
           WHERE btrim(origin->>'from')<>'' ORDER BY 1 LIMIT 3) n) AS names",
    )).fetch_one(db).await?;
    let (pages, plans, songs): (i64, i64, i64) = (row.try_get("pages")?, row.try_get("plans")?, row.try_get("songs")?);
    let names = row.try_get::<Option<Vec<String>>, _>("names")?.unwrap_or_default();
    let names = match names.as_slice() {
        [] => "a plugin".to_owned(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    };
    let music = if songs == 0 {
        "No song here came from a source without a license for selling. You also need the rights to the files you added yourself.".to_owned()
    } else if stripe::testing() {
        format!("{songs} songs here came from {names} without a license for selling. That is fine while Stripe is in test mode. With a live key they have to go first.")
    } else {
        format!("{songs} songs here came from {names} without a license for selling. Nobody may sell music without permission, and Stripe closes accounts over it. Use a Mint with only your own or licensed music.")
    };
    let connected = stripe::connected() && stripe::listening();
    let step = |id: &str, done: bool, text: &str, help: String| json!({"id": id, "done": done, "text": text, "help": help});
    Ok(vec![
        step("stripe", connected && connection::ready(settings), "Connect Stripe", if connected && !connection::ready(settings) { connection::trouble() } else { "Run `mint billing login` on the server, then `mint restart`.".into() }),
        step("business", filled, "Say who runs this Mint", "The name, address, country and support address people buy from.".into()),
        step("legal", pages == 3, "Publish the terms, the privacy policy and the refund rules", "Read Mint’s drafts, change what isn’t true for you, and have them checked by someone who knows your law.".into()),
        step("plans", plans > 0, "Open a plan that costs something", "A draft isn’t shown to anyone.".into()),
        step("songs", songs == 0 || stripe::testing(), "Only music you may sell", music),
    ])
}

async fn show(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    answer(async {
        admin_only(&state, &headers, false).await?;
        let db = &state.db;
        let (settings, extra) = (settings(db).await.map_err(oops)?, extra(&state).await);
        let work = async {
            let plans = sqlx::query("SELECT p.*,(SELECT count(*) FROM memberships m WHERE m.plan_id=p.id AND m.status IN ('trialing','active','past_due')) AS members FROM plans p ORDER BY position,created_at").fetch_all(db).await?;
            let plans: Vec<Value> = plans.iter().map(|row| {
                let mut view = plan_view(row)?;
                view["state"] = json!(row.try_get::<String, _>("state")?);
                view["members"] = json!(row.try_get::<i64, _>("members")?);
                Ok(view)
            }).collect::<Result<_, sqlx::Error>>()?;
            let offers = sqlx::query("SELECT * FROM offers ORDER BY created_at DESC LIMIT 200").fetch_all(db).await?;
            let offers: Vec<Value> = offers.iter().map(|row| {
                let mut view = offer_view(row)?;
                view["id"] = json!(row.try_get::<Uuid, _>("id")?);
                view["live"] = json!(row.try_get::<bool, _>("live")?);
                view["uses"] = json!(row.try_get::<i32, _>("uses")?);
                view["maxUses"] = json!(row.try_get::<Option<i32>, _>("max_uses")?);
                Ok(view)
            }).collect::<Result<_, sqlx::Error>>()?;
            let numbers: Value = sqlx::query_scalar(
                "SELECT jsonb_build_object('monthly',coalesce(sum(CASE WHEN status IN ('active','past_due') AND kind='stripe' THEN CASE WHEN every='year' THEN cents/12 ELSE cents END END),0),\
                 'paying',count(*) FILTER (WHERE status='active' AND kind='stripe'),'trialing',count(*) FILTER (WHERE status='trialing'),'late',count(*) FILTER (WHERE status='past_due'),\
                 'leaving',count(*) FILTER (WHERE cancelling AND status IN ('trialing','active')),'gifts',count(*) FILTER (WHERE kind='gift' AND status='active')) FROM memberships",
            ).fetch_one(db).await?;
            let steps: Value = sqlx::query_scalar("SELECT coalesce(jsonb_object_agg(step,n),'{}') FROM (SELECT step,sum(n) AS n FROM billing_days WHERE day>current_date-30 GROUP BY step) s").fetch_one(db).await?;
            let members: Value = sqlx::query_scalar(
                "SELECT coalesce(jsonb_agg(jsonb_build_object('id',id,'name',name,'email',email,'plan',plan_id,'planName',plan,'status',coalesce(status,'none'),'gift',coalesce(kind='gift',false),'endsAt',ends_at,'cancelling',coalesce(cancelling,false),'every',every)),'[]') FROM \
                 (SELECT u.id,u.name,u.email,m.plan_id,p.name AS plan,m.status,m.kind,m.ends_at,m.cancelling,m.every FROM users u LEFT JOIN memberships m ON m.user_id=u.id LEFT JOIN plans p ON p.id=m.plan_id WHERE u.status='active' AND u.role<>'admin' ORDER BY m.created_at DESC NULLS LAST,u.created_at DESC LIMIT 500) x",
            ).fetch_one(db).await?;
            Ok::<_, sqlx::Error>(json!({"plans": plans, "offers": offers, "numbers": numbers, "steps": steps, "members": members, "ready": ready(db, &settings).await?, "extra": extra}))
        };
        let mut body = work.await.map_err(oops)?;
        body["settings"] = settings.data.clone();
        body["selling"] = json!(selling(&settings));
        body["openedAt"] = json!(settings.opened_at);
        body["test"] = json!(stripe::testing());
        Ok(body)
    }).await
}

async fn change_settings(AxumState(state): AxumState<State>, request: Request) -> Response {
    answer(async {
        let (_, body) = admin_body(&state, request, LIMIT).await?;
        let mut data = json!({});
        for (name, most) in [("business", 120), ("address", 400), ("country", 80), ("email", 254), ("headline", 120), ("text", 400)] {
            let value = body[name].as_str().unwrap_or("").trim();
            if value.chars().count() > most || value.contains('\0') { return Err(fail(StatusCode::BAD_REQUEST, "One of these texts is too long.")); }
            data[name] = json!(value);
        }
        let money = body["currency"].as_str().unwrap_or("usd").trim().to_ascii_lowercase();
        // Amounts are in hundredths everywhere in Mint, which isn't how currencies without any work at Stripe.
        if money.len() != 3 || !money.bytes().all(|byte| byte.is_ascii_lowercase()) || ["jpy", "krw", "vnd", "clp", "isk", "huf", "twd", "ugx", "xaf", "xof", "pyg", "bhd", "kwd", "jod", "omr", "tnd"].contains(&money.as_str()) {
            return Err(fail(StatusCode::BAD_REQUEST, "Choose a currency with cents, such as usd, eur or gbp."));
        }
        data["currency"] = json!(money);
        data["tax"] = json!(body["tax"] == true);
        data["age"] = json!(body["age"].as_i64().unwrap_or(16).clamp(13, 21));
        data["refundDays"] = json!(body["refundDays"].as_i64().unwrap_or(14).clamp(0, 90));
        let before = settings(&state.db).await.map_err(oops)?;
        if currency(&before.data) != money && sqlx::query_scalar::<_, i64>("SELECT count(*) FROM plans WHERE stripe->>'product' IS NOT NULL AND state='open'").fetch_one(&state.db).await.map_err(oops)? > 0 {
            return Err(fail(StatusCode::CONFLICT, "Close the open plans first. They are sold in the old currency."));
        }
        for name in ["paused"] { if !before.data[name].is_null() { data[name] = before.data[name].clone(); } }
        sqlx::query("INSERT INTO billing_settings(data) VALUES($1) ON CONFLICT (one) DO UPDATE SET data=excluded.data").bind(&data).execute(&state.db).await.map_err(oops)?;
        Ok(json!({"settings": data}))
    }).await
}

/// Opens sign-up once everything is in place. Closing it stops selling and changes nothing for whoever pays already.
async fn open(AxumState(state): AxumState<State>, request: Request) -> Response {
    answer(async {
        let (_, body) = admin_body(&state, request, 200).await?;
        let opening = body["open"] == true;
        if opening && ready(&state.db, &settings(&state.db).await.map_err(oops)?).await.map_err(oops)?.iter().any(|step| step["done"] != true) {
            return Err(fail(StatusCode::CONFLICT, "Finish the list first."));
        }
        sqlx::query("INSERT INTO billing_settings(data,opened_at) VALUES(jsonb_build_object('paused',NOT $1),CASE WHEN $1 THEN now() END) ON CONFLICT (one) DO UPDATE SET data=billing_settings.data||excluded.data,opened_at=coalesce(billing_settings.opened_at,excluded.opened_at)")
            .bind(opening).execute(&state.db).await.map_err(oops)?;
        Ok(json!({"selling": opening}))
    }).await
}

async fn save_plan(AxumState(state): AxumState<State>, id: Option<Path<String>>, request: Request) -> Response {
    answer(async {
        let (_, body) = admin_body(&state, request, LIMIT).await?;
        let db = &state.db;
        let bad = |why| Err(fail(StatusCode::BAD_REQUEST, why));
        let id = match id { Some(Path(id)) => Some(Uuid::parse_str(&id).map_err(|_| fail(StatusCode::NOT_FOUND, "That plan is gone."))?), None => None };
        let text = |name: &str, most: usize| body[name].as_str().map(str::trim).filter(|value| value.chars().count() <= most && !value.contains('\0')).map(str::to_owned);
        let (Some(name), Some(blurb), Some(badge)) = (text("name", 40).filter(|name| !name.is_empty()), text("blurb", 200), text("badge", 30)) else { return bad("Give the plan a name, and keep its texts short.") };
        let points: Vec<String> = body["points"].as_array().into_iter().flatten().filter_map(|point| point.as_str()).map(|point| point.trim().chars().take(90).collect::<String>()).filter(|point| !point.is_empty()).take(10).collect();
        let cents = |name: &str| match &body[name] { Value::Null => Ok(None), value => value.as_i64().filter(|cents| *cents == 0 || (50..=10_000_000).contains(cents)).map(|cents| Some(cents as i32)).ok_or(()) };
        let (Ok(month), Ok(year)) = (cents("month"), cents("year")) else { return bad("A price is at least 0.50.") };
        let year = year.filter(|year| *year > 0);
        if month.is_none() && year.is_none() { return bad("Give the plan a price, or 0 for a free plan."); }
        if month == Some(0) && year.is_some() { return bad("A free plan has no price for a year."); }
        let (quality, plan_state) = (body["quality"].as_str().unwrap_or("best"), body["state"].as_str().unwrap_or("draft"));
        if !["small", "standard", "best"].contains(&quality) || !["draft", "open", "closed"].contains(&plan_state) { return bad("Choose a sound quality."); }
        let trial = body["trialDays"].as_i64().unwrap_or(0).clamp(0, 90) as i32;
        let (had, mut perks): (Value, Value) = match id {
            Some(id) => sqlx::query_as("SELECT stripe,perks FROM plans WHERE id=$1").bind(id).fetch_optional(db).await.map_err(oops)?.ok_or_else(|| fail(StatusCode::NOT_FOUND, "That plan is gone."))?,
            None => (json!({}), json!({})),
        };
        // What a plugin brought that isn't here now stays in the plan, for when it comes back.
        let brought = extra(&state).await;
        let brought = brought.as_array().into_iter().flatten().filter_map(|perk| perk["id"].as_str());
        for perk in PERKS.iter().map(|(perk, _)| *perk).chain(brought) { perks[perk] = json!(body["perks"][perk] == true); }
        let money = settings(db).await.map_err(oops)?;
        // Stripe only hears of plans that are for sale.
        let sold = plan_state == "open" && (month.unwrap_or(0) > 0 || year.is_some());
        if sold && stripe::connected() && !connection::ready(&money) { return Err(reply(StatusCode::CONFLICT, json!({"error": connection::trouble()}))); }
        let ids = if sold { stripe::sync_plan(&name, &blurb, currency(&money.data), month, year, &had).await? } else { had };
        let saved = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO plans(id,name,blurb,badge,points,quality,perks,month_cents,year_cents,trial_days,position,highlighted,state,stripe) VALUES(coalesce($1,gen_random_uuid()),$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14) \
             ON CONFLICT (id) DO UPDATE SET name=excluded.name,blurb=excluded.blurb,badge=excluded.badge,points=excluded.points,quality=excluded.quality,perks=excluded.perks,month_cents=excluded.month_cents,year_cents=excluded.year_cents,\
             trial_days=excluded.trial_days,position=excluded.position,highlighted=excluded.highlighted,state=excluded.state,stripe=excluded.stripe RETURNING id",
        ).bind(id).bind(name).bind(blurb).bind(badge).bind(points).bind(quality).bind(perks).bind(month).bind(year).bind(trial)
            .bind(body["position"].as_i64().unwrap_or(0).clamp(0, 1000) as i32).bind(body["highlighted"] == true).bind(plan_state).bind(ids).fetch_one(db).await.map_err(oops)?;
        Ok(json!({"id": saved}))
    }).await
}

async fn remove_plan(AxumState(state): AxumState<State>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    answer(async {
        admin_only(&state, &headers, true).await?;
        let id = Uuid::parse_str(&id).map_err(|_| fail(StatusCode::NOT_FOUND, "That plan is gone."))?;
        // Somebody had it, so their record has to keep pointing somewhere: closing is as far as it goes.
        let gone = sqlx::query("DELETE FROM plans WHERE id=$1 AND NOT EXISTS (SELECT 1 FROM memberships WHERE plan_id=$1)").bind(id).execute(&state.db).await.map_err(oops)?;
        if gone.rows_affected() == 0 { return Err(fail(StatusCode::CONFLICT, "People are or were on this plan. Close it instead: they keep it, and nobody new can choose it.")); }
        Ok(json!({"ok": true}))
    }).await
}

async fn add_offer(AxumState(state): AxumState<State>, request: Request) -> Response {
    answer(async {
        let (_, body) = admin_body(&state, request, LIMIT).await?;
        let bad = |why| Err(fail(StatusCode::BAD_REQUEST, why));
        let code = body["code"].as_str().unwrap_or("").trim().to_ascii_uppercase();
        if !(3..=24).contains(&code.len()) || !code.bytes().all(|byte| byte.is_ascii_alphanumeric()) { return bad("A code is 3 to 24 letters and numbers."); }
        let title = body["title"].as_str().unwrap_or("").trim().to_owned();
        if title.is_empty() || title.chars().count() > 80 { return bad("Give the offer a title of at most 80 characters."); }
        let Some(percent) = body["percent"].as_i64().filter(|percent| (1..=100).contains(percent)).map(|percent| percent as i32) else { return bad("Choose a discount from 1 to 100 percent.") };
        let months = body["months"].as_i64().filter(|months| (1..=36).contains(months)).map(|months| months as i32);
        let plans: Vec<Uuid> = body["plans"].as_array().into_iter().flatten().filter_map(|id| Uuid::parse_str(id.as_str()?).ok()).collect();
        let audience = body["audience"].as_str().unwrap_or("all");
        if !["all", "back", "stay", "code"].contains(&audience) { return bad("Choose who the offer is for."); }
        let ends = body["endsAt"].as_str().and_then(|at| DateTime::parse_from_rfc3339(at).ok()).map(|at| at.with_timezone(&Utc));
        if ends.is_some_and(|ends| ends <= Utc::now()) { return bad("The last day has to be in the future."); }
        if sqlx::query_scalar::<_, bool>("SELECT exists(SELECT 1 FROM offers WHERE upper(code)=$1)").bind(&code).fetch_one(&state.db).await.map_err(oops)? { return bad("There is an offer with that code already."); }
        if stripe::connected() && !connection::ready(&settings(&state.db).await.map_err(oops)?) { return Err(reply(StatusCode::CONFLICT, json!({"error": connection::trouble()}))); }
        let coupon = stripe::coupon(&title, percent, months).await?;
        let id: Uuid = sqlx::query_scalar("INSERT INTO offers(code,title,percent,months,plan_ids,audience,ends_at,max_uses,coupon) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id")
            .bind(code).bind(title).bind(percent).bind(months).bind(plans).bind(audience).bind(ends).bind(body["maxUses"].as_i64().filter(|uses| (1..=1_000_000).contains(uses)).map(|uses| uses as i32)).bind(coupon)
            .fetch_one(&state.db).await.map_err(oops)?;
        Ok(json!({"id": id}))
    }).await
}

async fn change_offer(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    answer(async {
        let (_, body) = admin_body(&state, request, 200).await?;
        let id = Uuid::parse_str(&id).map_err(|_| fail(StatusCode::NOT_FOUND, "That offer is gone."))?;
        // What an offer says never changes after it was shown to people; it can only stop.
        sqlx::query("UPDATE offers SET live=$2 WHERE id=$1").bind(id).bind(body["live"] == true).execute(&state.db).await.map_err(oops)?;
        Ok(json!({"ok": true}))
    }).await
}

/// Gives somebody a plan for free, or takes such a gift back.
async fn gift(AxumState(state): AxumState<State>, request: Request) -> Response {
    answer(async {
        let (_, body) = admin_body(&state, request, 500).await?;
        let Some(user) = body["user"].as_str().and_then(|id| Uuid::parse_str(id).ok()) else { return Err(fail(StatusCode::BAD_REQUEST, "Choose a member.")) };
        let plan = body["plan"].as_str().and_then(|id| Uuid::parse_str(id).ok());
        let until = body["until"].as_str().and_then(|at| DateTime::parse_from_rfc3339(at).ok()).map(|at| at.with_timezone(&Utc));
        let done = if let Some(plan) = plan {
            sqlx::query("INSERT INTO memberships(user_id,plan_id,kind,status,ends_at) SELECT u.id,p.id,'gift','active',$3 FROM users u,plans p WHERE u.id=$1 AND p.id=$2 \
                ON CONFLICT (user_id) DO UPDATE SET plan_id=excluded.plan_id,kind='gift',status='active',ends_at=excluded.ends_at,cancelling=false,subscription=NULL,item=NULL,every=NULL,cents=NULL,late_since=NULL \
                WHERE memberships.kind='gift' OR memberships.status IN ('none','ended')").bind(user).bind(plan).bind(until).execute(&state.db).await
        } else {
            sqlx::query("UPDATE memberships SET status='ended',ends_at=now() WHERE user_id=$1 AND kind='gift'").bind(user).execute(&state.db).await
        }.map_err(oops)?;
        if done.rows_affected() == 0 { return Err(fail(StatusCode::CONFLICT, "This member pays for a plan. They can cancel it first.")); }
        Ok(json!({"ok": true}))
    }).await
}
