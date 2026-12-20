//! From an empty shop to a paying member, with a stand-in for Stripe that keeps what it is told.
use super::*;
use crate::{analysis_read::tests::{isolated_database, serve, state, uuid}, themes::tests::ask};
use anyhow::{ensure, Context, Result};
use axum::extract::Path as At;
use std::{collections::HashMap, sync::Mutex};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream};

type Told = Arc<Mutex<Vec<(String, HashMap<String, String>)>>>;

#[derive(Clone, Default)]
struct Stand { told: Told, subscription: Arc<Mutex<Value>> }

/// Answers like Stripe: what was made gets an id, and the one subscription is whatever the test says it is.
async fn stripe_stand(AxumState(stand): AxumState<Stand>, At(path): At<String>, method: Method, body: String) -> Response {
    if method == Method::POST {
        let form: HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
        let mut told = stand.told.lock().unwrap();
        let id = format!("{}_{}", match path.as_str() { "products" => "prod", "prices" => "price", "coupons" => "co", "checkout/sessions" => "cs", "billing_portal/configurations" => "bpc", _ => "x" }, told.len());
        told.push((path.clone(), form));
        return Json(json!({"id": id, "url": format!("https://pay.example/{id}")})).into_response();
    }
    if method == Method::DELETE { stand.told.lock().unwrap().push((format!("stop {path}"), HashMap::new())); }
    if path.starts_with("checkout/sessions/") { return Json(json!({"client_reference_id": uuid(2).to_string(), "subscription": "sub_1"})).into_response(); }
    if path == "account" { return Json(json!({"id": "acct_1"})).into_response(); }
    Json(stand.subscription.lock().unwrap().clone()).into_response()
}

async fn message(port: u16, secret: &str, body: &Value) -> Result<u16> {
    let (at, body) = (Utc::now().timestamp(), body.to_string());
    let mut mac = <hmac::Hmac<Sha256> as hmac::Mac>::new_from_slice(secret.as_bytes())?;
    hmac::Mac::update(&mut mac, format!("{at}.{body}").as_bytes());
    let signature = hex::encode(hmac::Mac::finalize(mac).into_bytes());
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream.write_all(format!("POST /api/billing/webhook HTTP/1.1\r\nHost: x\r\nStripe-Signature: t={at},v1={signature}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await?;
    Ok(raw.split(' ').nth(1).context("a status")?.parse()?)
}

#[test]
fn only_fresh_messages_with_the_right_signature_count() {
    let sign = |at: i64| { let mut mac = <hmac::Hmac<Sha256> as hmac::Mac>::new_from_slice(b"whsec").unwrap(); hmac::Mac::update(&mut mac, format!("{at}.{{}}").as_bytes()); format!("t={at},v1=00,v1={}", hex::encode(hmac::Mac::finalize(mac).into_bytes())) };
    assert!(stripe::signed("whsec", &sign(1000), b"{}", 1200));
    assert!(!stripe::signed("whsec", &sign(1000), b"{}", 1400), "too old");
    assert!(!stripe::signed("whsec", &sign(1000), b"{ }", 1000), "changed");
    assert!(!stripe::signed("other", &sign(1000), b"{}", 1000));
    assert!(!stripe::signed("whsec", "", b"{}", 1000));
}

#[test]
fn every_part_a_plan_can_leave_out_is_guarded() {
    assert_eq!(needs("/api/player/audio/1", None), Some("listen"));
    assert_eq!(needs("/api/player/audio/1", Some("format=opus&download=1")), Some("downloads"));
    assert_eq!(needs("/api/player/mixes", None), None);
    // A feature says itself which of its perks this needs.
    assert_eq!(needs("/api/player/sing/1/file", None), None);
    assert_eq!(needs("/api/assistant/messages", None), Some("assistant"));
    assert_eq!(needs("/api/music/likes", None), None);
}

#[tokio::test]
async fn a_shop_opens_sells_and_lets_go() -> Result<()> {
    let stand = Stand::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    for (key, value) in [("MINT_BILLING", "true".to_owned()), ("MINT_STRIPE_KEY", "sk_test_x".into()), ("MINT_STRIPE_WEBHOOK", "whsec_x".into()), ("MINT_STRIPE_API", format!("http://{}", listener.local_addr()?))] { std::env::set_var(key, value); }
    let service = Router::new().route("/v1/{*path}", any(stripe_stand)).with_state(stand.clone());
    let service = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let told = |path: &str| stand.told.lock().unwrap().iter().rev().find(|(at, _)| at == path).map(|(_, form)| form.clone()).unwrap_or_default();

    let (scratch, _postgres, db) = isolated_database().await?;
    for (n, name, role) in [(1u128, "root", "admin"), (2, "new", "user"), (3, "old", "user")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role,created_at) VALUES($1,$2,$3,'unused','active',$4::text::role,CASE WHEN $3='new' THEN now()+interval '1 hour' ELSE now() END)").bind(uuid(n)).bind(format!("{name}@example.test")).bind(name).bind(role).execute(&db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')").bind(hex::encode(Sha256::digest(name))).bind(uuid(n)).execute(&db).await?;
    }
    let mut mint = state(db.clone(), &scratch.0);
    mint.browser_auth = true;
    let (_server, port) = serve(mint).await?;
    let root = Some("root");
    let new = Some("new");

    // Nothing is sold, so nothing is missing and nobody can pay.
    ensure!(ask(port, new, "GET", "/api/admin/billing", None).await?.0 == 403);
    let (_, plain) = ask(port, new, "GET", "/api/billing", None).await?;
    ensure!(plain["selling"] == false && plain["quality"] == "best" && plain["locked"] == false, "{plain}");
    ensure!(ask(port, root, "PUT", "/api/admin/billing/open", Some(json!({"open": true}))).await?.0 == 409);

    let settled = || async { connection::settle(&db).await.map_err(|_| anyhow::anyhow!("settle")) };
    settled().await?;

    // Getting ready.
    let about = json!({"business": "Example Records", "address": "1 Test Street", "country": "Ireland", "email": "help@example.test", "currency": "EUR", "headline": "Hear it first"});
    ensure!(ask(port, root, "PUT", "/api/admin/billing/settings", Some(about)).await?.0 == 200);
    let (_, pages) = ask(port, root, "GET", "/api/admin/legal", None).await?;
    for kind in ["terms", "privacy", "refunds"] {
        let draft = pages["documents"].as_array().context("pages")?.iter().find(|page| page["kind"] == kind).context(kind)?["draft"].as_str().context("a draft")?.to_owned();
        ensure!(draft.contains("help@example.test") && !draft.contains("{{"), "{draft}");
        let (status, body) = ask(port, root, "POST", &format!("/api/admin/legal/{kind}"), Some(json!({"body": draft}))).await?;
        ensure!(status == 200 && body["version"] == 1, "{status} {body}");
    }
    ensure!(ask(port, root, "POST", "/api/admin/legal/copyright", Some(json!({"body": "Write to [support address]"}))).await?.0 == 400);
    let free = json!({"name": "Free", "blurb": "", "badge": "", "month": 0, "year": null, "quality": "small", "perks": {}, "state": "open"});
    let (status, made) = ask(port, root, "POST", "/api/admin/billing/plans", Some(free)).await?;
    ensure!(status == 200, "{made}");
    ensure!(stand.told.lock().unwrap().is_empty(), "Stripe has nothing to do with a free plan");
    let mut plus = json!({"name": "Plus", "blurb": "Everything", "badge": "Popular", "month": 999, "year": 9900, "trialDays": 14, "quality": "best", "perks": {"mix": true, "downloads": true}, "state": "open", "position": 1, "highlighted": true});
    let (status, made) = ask(port, root, "POST", "/api/admin/billing/plans", Some(plus.clone())).await?;
    ensure!(status == 200, "{made}");
    let plan = made["id"].as_str().context("a plan")?.to_owned();
    ensure!(told("prices")["unit_amount"] == "9900" && told("prices")["currency"] == "eur");
    let prices = || stand.told.lock().unwrap().iter().filter(|(path, _)| path == "prices").count();
    let before = prices();
    plus["blurb"] = json!("Everything in Mint");
    ensure!(ask(port, root, "PUT", &format!("/api/admin/billing/plans/{plan}"), Some(plus.clone())).await?.0 == 200 && prices() == before, "the same amount is the same price");
    plus["month"] = json!(1199);
    ensure!(ask(port, root, "PUT", &format!("/api/admin/billing/plans/{plan}"), Some(plus)).await?.0 == 200 && prices() == before + 1);

    // A downloaded song keeps it shut, unless Stripe only plays along.
    sqlx::query("INSERT INTO tracks(id,youtube_video_id,title,artist,source,file_path,stage) VALUES($1,'abcdefghijk','Song','Artist','cobalt','a.m4a','ready')").bind(uuid(50)).execute(&db).await?;
    ensure!(ask(port, root, "PUT", "/api/admin/billing/open", Some(json!({"open": true}))).await?.0 == 200);
    ensure!(selling(&settings(&db).await?) && !joining(&db).await?.open, "a test card lets nobody in by itself");
    let (status, body) = ask(port, root, "POST", "/api/admin/billing/offers", Some(json!({"code": "early", "title": "Early", "percent": 10, "months": null, "audience": "code"}))).await?;
    ensure!(status == 200, "{body}");
    sqlx::query("INSERT INTO memberships(user_id,plan_id,kind,status,customer,subscription) VALUES($1,$2::uuid,'stripe','active','cus_test','sub_test')").bind(uuid(2)).bind(&plan).execute(&db).await?;

    // With a live key everything is made again, what was bought in the test is gone, and sign-up is shut.
    let product = || sqlx::query_scalar::<_, String>("SELECT stripe->>'product' FROM plans WHERE id=$1::uuid").bind(&plan).fetch_one(&db);
    let coupon = || sqlx::query_scalar::<_, String>("SELECT coupon FROM offers WHERE code='EARLY'").fetch_one(&db);
    let (tried, made) = ((product().await?, coupon().await?), prices());
    std::env::set_var("MINT_STRIPE_KEY", "sk_live_x");
    settled().await?;
    let real = (product().await?, coupon().await?);
    ensure!(tried.0 != real.0 && tried.1 != real.1 && prices() == made + 2, "{tried:?} {real:?}");
    ensure!(told("prices")["product"] == real.0);
    ensure!(membership(&db, uuid(2)).await?.is_none() && access(&db, uuid(2)).await?.quality == Quality::Best);
    let shop = settings(&db).await?;
    ensure!(!selling(&shop) && shop.opened_at.is_none() && shop.data["business"] == "Example Records");
    settled().await?;
    ensure!(prices() == made + 2 && product().await? == real.0, "starting again changes nothing");
    ensure!(ask(port, root, "PUT", "/api/admin/billing/open", Some(json!({"open": true}))).await?.0 == 409);
    // So do songs of plugins without a license for selling: none at all, or a non-commercial one.
    sqlx::query("DELETE FROM tracks").execute(&db).await?;
    let song = |id: u128, origin: Value| sqlx::query("INSERT INTO tracks(id,title,artist,file_path,stage,origin) VALUES($1,'Song','Artist','a.mp3','ready',$2)").bind(uuid(id)).bind(origin).execute(&db);
    song(50, json!({"from": "Free music", "license": {"name": "CC BY-NC-SA 3.0", "url": "https://creativecommons.org/licenses/by-nc-sa/3.0/"}})).await?;
    song(51, json!({"from": "CloudBox", "link": null, "license": null, "credit": null})).await?;
    song(52, json!({"from": "Free music", "license": {"name": "CC BY-NC 4.0", "url": null}})).await?;
    song(53, json!({"from": "Free music", "license": {"name": "CC BY 4.0", "url": "https://creativecommons.org/licenses/by/4.0/"}})).await?;
    song(54, json!({"from": "Free music", "license": {"name": "CC BY-SA 4.0", "url": "https://creativecommons.org/licenses/by-sa/4.0/"}})).await?;
    let music = || async {
        let (_, money) = ask(port, root, "GET", "/api/admin/billing", None).await?;
        money["ready"].as_array().into_iter().flatten().find(|step| step["id"] == "songs").cloned().context("a step")
    };
    let step = music().await?;
    ensure!(step["done"] == false && step["help"] == "3 songs here came from CloudBox and Free music without a license for selling. Nobody may sell music without permission, and Stripe closes accounts over it. Use a Mint with only your own or licensed music.", "{step}");
    ensure!(ask(port, root, "PUT", "/api/admin/billing/open", Some(json!({"open": true}))).await?.0 == 409);
    sqlx::query("UPDATE tracks SET origin=jsonb_set(origin,'{license}','{\"name\":\"CC BY 4.0\",\"url\":\"https://creativecommons.org/licenses/by/4.0/\"}') WHERE origin->>'from'='Free music'").execute(&db).await?;
    let step = music().await?;
    ensure!(step["help"].as_str().is_some_and(|help| help.starts_with("1 songs here came from CloudBox without a license for selling.")), "{step}");
    ensure!(ask(port, root, "PUT", "/api/admin/billing/open", Some(json!({"open": true}))).await?.0 == 409);
    sqlx::query("DELETE FROM tracks WHERE origin->>'from'='CloudBox'").execute(&db).await?;
    ensure!(music().await?["help"].as_str().is_some_and(|help| help.starts_with("No song here came from a source without a license for selling.")));
    // A song of the catalog whose file came from a plugin through a link counts as that plugin's: by its license.
    let linked = |id: u128, origin: Value| sqlx::query("INSERT INTO tracks(id,youtube_video_id,title,artist,source,file_path,stage,origin) VALUES($1,$2,'Song','Artist','cobalt','b.mp3','ready',$3)")
        .bind(uuid(id)).bind(format!("linkedsong{}", id % 10)).bind(origin).execute(&db);
    linked(60, json!({"from": "Free music", "source": "program:free-music", "license": {"name": "CC BY 4.0", "url": null}})).await?;
    ensure!(music().await?["done"] == true, "a licensed file sells, whoever describes its song");
    linked(61, json!({"from": "CloudBox", "source": "program:cloudbox", "license": null})).await?;
    linked(62, json!({"from": "Music"})).await?;
    let step = music().await?;
    ensure!(step["help"].as_str().is_some_and(|help| help.starts_with("2 songs here came from CloudBox and Music without a license for selling.")), "{step}");
    sqlx::query("DELETE FROM tracks WHERE id IN ($1,$2)").bind(uuid(61)).bind(uuid(62)).execute(&db).await?;
    let (status, body) = ask(port, root, "PUT", "/api/admin/billing/open", Some(json!({"open": true}))).await?;
    ensure!(status == 200, "{body}");
    sqlx::query("DELETE FROM tracks").execute(&db).await?;
    ensure!(joining(&db).await?.open);

    // Whoever was here before keeps everything; a new member has the free plan.
    let (_, old) = ask(port, Some("old"), "GET", "/api/billing", None).await?;
    ensure!(old["everything"] == true && old["quality"] == "best", "{old}");
    let (_, view) = ask(port, new, "GET", "/api/billing", None).await?;
    ensure!(view["selling"] == true && view["quality"] == "small" && view["trial"] == true && view["plans"].as_array().context("plans")?.len() == 2, "{view}");
    let (status, body) = ask(port, new, "POST", "/api/assistant/messages", Some(json!({"text": "hi"}))).await?;
    ensure!(status == 402 && body["upgrade"] == "assistant", "{status} {body}");
    let (_, home) = ask(port, None, "GET", "/api/public/home?seen=plans", None).await?;
    ensure!(home["selling"] == true && home["headline"] == "Hear it first" && home["plans"][1]["month"] == 1199 && !home.to_string().contains("prod_"), "{home}");
    ensure!(home["can"]["free"] == false && home["can"]["stations"] == false && ["mix", "android", "windows"].iter().all(|can| home["can"][can].is_boolean()), "{home}");

    // Paying needs the terms, the newest ones.
    let buy = json!({"plan": plan, "every": "year"});
    let (status, body) = ask(port, new, "POST", "/api/billing/checkout", Some(buy.clone())).await?;
    ensure!(status == 409 && body["accept"] == true, "{status} {body}");
    let (_, legal) = ask(port, new, "GET", "/api/legal", None).await?;
    ensure!(legal["missing"].as_array().context("missing")?.len() == 2, "{legal}");
    ensure!(ask(port, new, "POST", "/api/legal/accept", Some(json!({"documents": [{"kind": "terms", "version": 7}]}))).await?.1["missing"].as_array().context("missing")?.len() == 2);
    ensure!(ask(port, new, "POST", "/api/legal/accept", Some(json!({"documents": legal["missing"]}))).await?.1["missing"] == json!([]));
    let (status, body) = ask(port, new, "POST", "/api/billing/checkout", Some(buy.clone())).await?;
    ensure!(status == 200 && body["url"].as_str().is_some_and(|url| url.starts_with("https://pay.example/")), "{status} {body}");
    let session = told("checkout/sessions");
    ensure!(session["subscription_data[trial_period_days]"] == "14" && session["customer_email"] == "new@example.test" && session["client_reference_id"] == uuid(2).to_string(), "{session:?}");

    // Offers apply to whom they are for.
    for (code, audience) in [("spring", "all"), ("STAY50", "stay")] {
        let (status, body) = ask(port, root, "POST", "/api/admin/billing/offers", Some(json!({"code": code, "title": "Half off", "percent": 50, "months": 3, "audience": audience}))).await?;
        ensure!(status == 200, "{body}");
    }
    let mut with = buy.clone();
    with["code"] = json!("stay50");
    ensure!(ask(port, new, "POST", "/api/billing/checkout", Some(with.clone())).await?.0 == 400);
    with["code"] = json!("SPRING");
    let (status, body) = ask(port, new, "POST", "/api/billing/checkout", Some(with)).await?;
    ensure!(status == 200 && told("checkout/sessions").contains_key("discounts[0][coupon]"), "{status} {body} {:?}", told("checkout/sessions"));

    // Stripe says it is paid; the same message twice changes nothing.
    let product: String = sqlx::query_scalar("SELECT stripe->>'product' FROM plans WHERE id=$1::uuid").bind(&plan).fetch_one(&db).await?;
    let offer: Uuid = sqlx::query_scalar("SELECT id FROM offers WHERE code='SPRING'").fetch_one(&db).await?;
    let end = Utc::now().timestamp() + 86_400 * 14;
    let subscription = json!({"id": "sub_1", "status": "trialing", "customer": "cus_1", "current_period_end": end, "cancel_at_period_end": false, "trial_start": 1, "metadata": {"member": uuid(2), "offer": offer}, "items": {"data": [{"id": "si_1", "price": {"id": "price_1", "product": product, "unit_amount": 9900, "recurring": {"interval": "year"}}}]}});
    *stand.subscription.lock().unwrap() = subscription.clone();
    let event = json!({"id": "evt_1", "type": "customer.subscription.created", "data": {"object": {"id": "sub_1"}}});
    ensure!(message(port, "wrong", &event).await? == 400);
    ensure!(message(port, "whsec_x", &event).await? == 200 && message(port, "whsec_x", &event).await? == 200);
    let (_, view) = ask(port, new, "POST", "/api/billing/refresh", Some(json!({"session": "cs_1"}))).await?;
    ensure!(view["quality"] == "best" && view["membership"]["status"] == "trialing" && view["paying"] == true && view["perks"]["mix"] == true, "{view}");
    ensure!(sqlx::query_scalar::<_, i32>("SELECT uses FROM offers WHERE code='SPRING'").fetch_one(&db).await? == 1);
    ensure!(ask(port, Some("old"), "POST", "/api/billing/refresh", Some(json!({"session": "cs_1"}))).await?.0 == 403, "somebody else's payment");

    // Another plan, and cancelling with something to think about.
    ensure!(ask(port, new, "POST", "/api/billing/checkout", Some(json!({"plan": plan, "every": "month"}))).await?.0 == 200);
    ensure!(told("billing_portal/sessions")["flow_data[type]"] == "subscription_update_confirm");
    ensure!(ask(port, new, "POST", "/api/billing/portal", Some(json!({"cancel": true}))).await?.0 == 200);
    ensure!(told("billing_portal/sessions")["flow_data[type]"] == "subscription_cancel" && told("billing_portal/sessions").contains_key("flow_data[subscription_cancel][retention][coupon_offer][coupon]"));
    ensure!(stand.told.lock().unwrap().iter().filter(|(path, _)| path == "billing_portal/configurations").count() == 1, "the rules are kept");

    // A late payment has some days; an ended plan falls back to the free one, with no second trial.
    let mut now = subscription.clone();
    now["status"] = json!("past_due");
    *stand.subscription.lock().unwrap() = now.clone();
    ensure!(message(port, "whsec_x", &json!({"id": "evt_2", "type": "invoice.payment_failed", "data": {"object": {"subscription": "sub_1"}}})).await? == 200);
    ensure!(access(&db, uuid(2)).await?.quality == Quality::Best);
    sqlx::query("UPDATE memberships SET late_since=now()-interval '8 days'").execute(&db).await?;
    ensure!(access(&db, uuid(2)).await?.quality == Quality::Small);
    now["status"] = json!("canceled");
    now["ended_at"] = json!(Utc::now().timestamp());
    *stand.subscription.lock().unwrap() = now;
    ensure!(message(port, "whsec_x", &json!({"id": "evt_3", "type": "customer.subscription.deleted", "data": {"object": {"id": "sub_1"}}})).await? == 200);
    let (_, view) = ask(port, new, "GET", "/api/billing", None).await?;
    ensure!(view["membership"]["status"] == "ended" && view["trial"] == false && view["quality"] == "small", "{view}");

    // A gift works without Stripe, and is refused to somebody who pays.
    ensure!(ask(port, root, "PUT", "/api/admin/billing/gift", Some(json!({"user": uuid(2), "plan": plan}))).await?.0 == 200);
    ensure!(access(&db, uuid(2)).await?.has("downloads"));
    let (_, shop) = ask(port, root, "GET", "/api/admin/billing", None).await?;
    ensure!(shop["numbers"]["gifts"] == 1 && shop["steps"]["trial"] == 1 && shop["steps"]["ended"] == 1, "{shop}");
    ensure!(ask(port, root, "DELETE", &format!("/api/admin/billing/plans/{plan}"), None).await?.0 == 409);

    // New words that matter are asked again.
    ensure!(ask(port, root, "POST", "/api/admin/legal/terms", Some(json!({"body": "Other terms", "ask": true}))).await?.0 == 200);
    let (_, legal) = ask(port, new, "GET", "/api/legal", None).await?;
    ensure!(legal["missing"][0]["kind"] == "terms" && legal["missing"][0]["changed"] == true, "{legal}");

    // Whoever is shut out stops paying.
    sqlx::query("UPDATE memberships SET kind='stripe',status='active',subscription='sub_1'").execute(&db).await?;
    stop_paying(&db, uuid(2)).await.map_err(|_| anyhow::anyhow!("stop"))?;
    ensure!(stand.told.lock().unwrap().iter().any(|(path, _)| path == "stop subscriptions/sub_1"));

    // Nobody who pays is left behind by another key. Once nobody does, a test and the way back keep the day it opened.
    let opened = settings(&db).await?.opened_at;
    std::env::set_var("MINT_STRIPE_KEY", "sk_test_x");
    settled().await?;
    ensure!(!selling(&settings(&db).await?) && connection::trouble().starts_with("One member"));
    ensure!(membership(&db, uuid(2)).await?.context("a membership")?.try_get::<Option<String>, _>("subscription")?.as_deref() == Some("sub_1"));
    let (_, shop) = ask(port, root, "GET", "/api/admin/billing", None).await?;
    ensure!(shop["ready"][0]["done"] == false && shop["ready"][0]["help"] == connection::trouble(), "{shop}");
    sqlx::query("UPDATE memberships SET status='ended'").execute(&db).await?;
    settled().await?;
    ensure!(membership(&db, uuid(2)).await?.context("a membership")?.try_get::<Option<String>, _>("customer")?.is_none(), "customers are another account's");
    ensure!(ask(port, root, "PUT", "/api/admin/billing/open", Some(json!({"open": true}))).await?.0 == 200 && settings(&db).await?.opened_at == opened);
    std::env::set_var("MINT_STRIPE_KEY", "sk_live_x");
    settled().await?;
    let shop = settings(&db).await?;
    ensure!(!selling(&shop) && shop.opened_at == opened);
    service.abort();
    Ok(())
}
