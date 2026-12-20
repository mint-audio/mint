//! Which Stripe account Mint sells through, and whether that is for real. Products, prices, coupons and customers exist
//! in one account and one mode only, so with another key they are made again and what was bought in a test is forgotten.
use super::*;
use std::sync::Mutex;

#[derive(Clone, PartialEq)]
enum State { Waiting, Failed, /** So many members pay through the account from before. */ Blocked(i64), Ready(String) }
static STATE: Mutex<State> = Mutex::new(State::Waiting);

fn state() -> State { STATE.lock().unwrap_or_else(|broken| broken.into_inner()).clone() }
fn now_is(state: State) { *STATE.lock().unwrap_or_else(|broken| broken.into_inner()) = state; }

/// Whether everything Mint keeps about Stripe belongs to the key it has now.
pub(super) fn ready(settings: &Settings) -> bool { matches!(state(), State::Ready(account) if settings.stripe["account"] == account) }

/// What is in the way, for the administrator.
pub(super) fn trouble() -> String {
    match state() {
        State::Blocked(1) => "One member still pays through the Stripe account Mint used before. Connect that one again, or end the membership there first.".into(),
        State::Blocked(members) => format!("{members} members still pay through the Stripe account Mint used before. Connect that one again, or end their memberships there first."),
        State::Failed => "Stripe didn’t take the plans and offers. Mint tries again by itself; the server’s log says why.".into(),
        _ => "Mint is getting your plans and offers ready at Stripe. Look again in a minute.".into(),
    }
}

pub(crate) fn spawn(db: PgPool) {
    if !on() || !stripe::connected() { return; }
    tokio::spawn(async move {
        let mut wait = 15;
        while settle(&db).await.is_err() {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            wait = (wait * 2).min(3600);
        }
    });
}

pub(super) async fn settle(db: &PgPool) -> Result<(), Response> {
    let work = async {
        let id = stripe::get("/v1/account").await?["id"].as_str().ok_or_else(|| oops(()))?.to_owned();
        let account = format!("{id}:{}", if stripe::testing() { "test" } else { "live" });
        if let Some(members) = change(db, &account).await.map_err(oops)? { return Ok(State::Blocked(members)); }
        fill(db).await?;
        Ok(State::Ready(account))
    };
    let done: Result<State, Response> = work.await;
    now_is(done.as_ref().map_or(State::Failed, State::clone));
    done.map(|_| ())
}

/// Forgets what belongs to another account, all at once. Says how many pay there, if that keeps it from happening.
async fn change(db: &PgPool, account: &str) -> Result<Option<i64>, sqlx::Error> {
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO billing_settings(data) VALUES('{}') ON CONFLICT DO NOTHING").execute(&mut *tx).await?;
    let before: Option<String> = sqlx::query_scalar("SELECT stripe->>'account' FROM billing_settings FOR UPDATE").fetch_one(&mut *tx).await?;
    match before {
        Some(before) if before == account => return Ok(None),
        None => { sqlx::query("UPDATE billing_settings SET stripe=stripe||jsonb_build_object('account',$1::text)").bind(account).execute(&mut *tx).await?; }
        Some(before) => {
            if before.ends_with(":test") {
                // Nobody paid. Whoever joined for the test is asked nothing until sign-up opens again.
                sqlx::query("DELETE FROM memberships WHERE kind='stripe'").execute(&mut *tx).await?;
                sqlx::query("UPDATE offers SET uses=0").execute(&mut *tx).await?;
                sqlx::query("UPDATE billing_settings SET opened_at=(stripe->>'opened')::timestamptz").execute(&mut *tx).await?;
            } else {
                let paying: i64 = sqlx::query_scalar("SELECT count(*) FROM memberships WHERE kind='stripe' AND status IN ('trialing','active','past_due')").fetch_one(&mut *tx).await?;
                if paying > 0 { return Ok(Some(paying)); }
            }
            sqlx::query("UPDATE memberships SET customer=NULL,subscription=NULL,item=NULL").execute(&mut *tx).await?;
            sqlx::query("UPDATE plans SET stripe='{}'").execute(&mut *tx).await?;
            sqlx::query("UPDATE offers SET coupon=NULL").execute(&mut *tx).await?;
            // Since when the real sign-up is open is kept through a test: that decides who has everything for free.
            sqlx::query("UPDATE billing_settings SET data=data||'{\"paused\":true}',stripe=jsonb_build_object('account',$1::text,'opened',opened_at)").bind(account).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(None)
}

/// Makes what is for sale and not at Stripe yet. Each is kept at once, so a second try goes on where the first stopped.
async fn fill(db: &PgPool) -> Result<(), Response> {
    let settings = settings(db).await.map_err(oops)?;
    let plans = sqlx::query("SELECT id,name,blurb,month_cents,year_cents FROM plans WHERE state='open' AND (month_cents>0 OR year_cents>0) AND stripe->>'product' IS NULL ORDER BY position,created_at").fetch_all(db).await.map_err(oops)?;
    for plan in plans {
        let read = |name: &str| plan.try_get::<String, _>(name).map_err(oops);
        let ids = stripe::sync_plan(&read("name")?, &read("blurb")?, currency(&settings.data), plan.try_get("month_cents").map_err(oops)?, plan.try_get("year_cents").map_err(oops)?, &json!({})).await?;
        sqlx::query("UPDATE plans SET stripe=$2 WHERE id=$1").bind(plan.try_get::<Uuid, _>("id").map_err(oops)?).bind(ids).execute(db).await.map_err(oops)?;
    }
    let offers = sqlx::query("SELECT id,title,percent,months FROM offers WHERE coupon IS NULL AND (ends_at IS NULL OR ends_at>now())").fetch_all(db).await.map_err(oops)?;
    for offer in offers {
        let coupon = stripe::coupon(&offer.try_get::<String, _>("title").map_err(oops)?, offer.try_get("percent").map_err(oops)?, offer.try_get("months").map_err(oops)?).await?;
        sqlx::query("UPDATE offers SET coupon=$2 WHERE id=$1").bind(offer.try_get::<Uuid, _>("id").map_err(oops)?).bind(coupon).execute(db).await.map_err(oops)?;
    }
    Ok(())
}
