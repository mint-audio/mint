//! The assistant from the first message to the answer, with a stand-in for the AI service.

use crate::{
    analysis_read::tests::{isolated_database, serve, state, uuid},
    themes::tests::ask,
};
use anyhow::{ensure, Context, Result};
use axum::{routing::post, Json, Router};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

/// Waits until a turn is over, as a page does.
async fn settled(port: u16, who: &str, chat: &str) -> Result<Value> {
    let mut seen = 0;
    for _ in 0..40 {
        let (status, body) = ask(port, Some(who), "GET", &format!("/api/assistant/chats/{chat}?seen={seen}"), None).await?;
        ensure!(status == 200, "{status} {body}");
        if body["live"].is_null() {
            return Ok(body);
        }
        seen = body["live"]["revision"].as_u64().unwrap_or(0);
    }
    anyhow::bail!("the turn never ended")
}

#[tokio::test]
async fn the_assistant_acts_as_the_member_and_waits_for_a_yes() -> Result<()> {
    let heard: Arc<Mutex<Vec<Value>>> = Arc::default();
    let script = heard.clone();
    let service = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: axum::http::HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(headers["authorization"], "Bearer test-key");
            let last = body["messages"].as_array().unwrap().last().unwrap().clone();
            script.lock().unwrap().push(body);
            let call = |name: &str, args: Value| json!({"choices": [{"message": {"role": "assistant", "content": "One moment.", "tool_calls": [{"id": format!("{name}-1"), "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}}]});
            let text = last["content"].as_str().unwrap_or("").to_owned();
            Json(match (last["role"].as_str().unwrap(), last["tool_call_id"].as_str().unwrap_or("")) {
                ("user", _) if text.starts_with("make") => call("collection_create", json!({"title": "Road trip"})),
                ("user", _) => call("history_delete", json!({})),
                (_, "collection_create-1") => json!({"choices": [{"message": {"role": "assistant", "content": "Done: **Road trip**."}}]}),
                _ => json!({"choices": [{"message": {"role": "assistant", "content": format!("It said: {text}")}}]}),
            })
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    for (key, value) in [("MINT_ASSISTANT_URL", format!("http://{}/v1", listener.local_addr()?)), ("MINT_ASSISTANT_MODEL", "stand-in".into()), ("MINT_ASSISTANT_KEY", "test-key".into()), ("MINT_ASSISTANT_DAILY", "3".into())] {
        std::env::set_var(key, value);
    }
    let service = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });

    let (scratch, _postgres, db) = isolated_database().await?;
    for (n, name) in [(1u128, "ada"), (2, "ben")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,$2,$3,'unused','active')").bind(uuid(n)).bind(format!("{name}@example.test")).bind(name).execute(&db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')").bind(hex::encode(Sha256::digest(name))).bind(uuid(n)).execute(&db).await?;
    }
    let mut mint = state(db.clone(), &scratch.0);
    mint.browser_auth = true;
    let (_server, port) = serve(mint).await?;

    ensure!(ask(port, None, "GET", "/api/assistant", None).await?.0 == 401);
    ensure!(ask(port, Some("ada"), "GET", "/api/assistant", None).await?.1 == json!({"enabled": true, "left": 3, "daily": 3}));

    let (status, said) = ask(port, Some("ada"), "POST", "/api/assistant/messages", Some(json!({"text": "make a playlist", "page": "/app"}))).await?;
    ensure!(status == 202, "{status} {said}");
    let chat = said["chat"].as_str().context("a chat")?;
    let seen = settled(port, "ada", chat).await?;
    ensure!(seen["messages"].as_array().unwrap().last().unwrap()["text"] == "Done: **Road trip**.", "{seen}");
    let made: String = sqlx::query_scalar("SELECT title FROM music_collections WHERE owner_id=$1 AND title='Road trip'").bind(uuid(1)).fetch_one(&db).await.context("the playlist")?;
    ensure!(made == "Road trip");
    let first = heard.lock().unwrap()[0].clone();
    ensure!(first["messages"][0]["content"].as_str().unwrap().contains("first-steps"), "it knows the help");
    ensure!(!first["tools"].to_string().contains("account_set_role"), "a member's assistant has no admin tools");

    // Nobody else's business.
    ensure!(ask(port, Some("ben"), "GET", &format!("/api/assistant/chats/{chat}"), None).await?.0 == 404);

    // Deleting waits for a yes; a no does nothing.
    let delete = json!({"text": "clear my history", "chat": chat});
    ensure!(ask(port, Some("ada"), "POST", "/api/assistant/messages", Some(delete.clone())).await?.0 == 202);
    let asked = settled(port, "ada", chat).await?;
    ensure!(asked["ask"]["id"] == "history_delete-1", "{asked}");
    let answer = format!("/api/assistant/chats/{chat}/answer");
    ensure!(ask(port, Some("ada"), "POST", &answer, Some(json!({"id": "something else", "allow": true}))).await?.0 == 409);
    ensure!(ask(port, Some("ada"), "POST", &answer, Some(json!({"id": "history_delete-1", "allow": false}))).await?.0 == 202);
    let refused = settled(port, "ada", chat).await?;
    ensure!(refused["ask"].is_null() && refused["messages"].to_string().contains("The member said no"), "{refused}");

    ensure!(ask(port, Some("ada"), "POST", "/api/assistant/messages", Some(delete)).await?.0 == 202);
    settled(port, "ada", chat).await?;
    ensure!(ask(port, Some("ada"), "POST", &answer, Some(json!({"id": "history_delete-1", "allow": true}))).await?.0 == 202);
    ensure!(!settled(port, "ada", chat).await?["messages"].as_array().unwrap().last().unwrap()["text"].as_str().unwrap().contains("Failed"));
    ensure!(ask(port, Some("ada"), "POST", "/api/assistant/messages", Some(json!({"text": "one more"}))).await?.0 == 429, "three a day");
    ensure!(ask(port, Some("ada"), "DELETE", &format!("/api/assistant/chats/{chat}"), None).await?.0 == 200);
    ensure!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM assistant_messages").fetch_one(&db).await? == 0);

    // The help: anybody reads it, a question nobody answered is counted, and only administrators write.
    ensure!(ask(port, None, "GET", "/api/help", None).await?.1["articles"].as_array().unwrap().len() > 15);
    ensure!(ask(port, None, "GET", "/api/help/articles/self-hosting", None).await?.0 == 404, "not for members");
    ensure!(ask(port, Some("ben"), "GET", "/api/help/search?q=quantum%20flux", None).await?.1 == json!({"articles": []}));
    ensure!(sqlx::query_scalar::<_, i32>("SELECT times FROM help_gaps WHERE question='quantum flux'").fetch_one(&db).await? == 1);
    let article = json!({"title": "Quantum flux", "summary": "It's a song", "topic": "Start here", "body": "Search for it.", "published": true, "answers": "quantum flux"});
    ensure!(ask(port, Some("ben"), "PUT", "/api/admin/help/quantum-flux", Some(article.clone())).await?.0 == 403);
    sqlx::query("UPDATE users SET role='admin' WHERE id=$1").bind(uuid(2)).execute(&db).await?;
    ensure!(ask(port, Some("ben"), "PUT", "/api/admin/help/quantum-flux", Some(article)).await?.0 == 200);
    ensure!(ask(port, None, "GET", "/api/help/search?q=quantum%20flux", None).await?.1["articles"][0]["slug"] == "quantum-flux");
    let overview = ask(port, Some("ben"), "GET", "/api/admin/help", None).await?.1;
    ensure!(overview["gaps"] == json!([]) && overview["own"][0]["published"] == true, "{overview}");
    ensure!(ask(port, Some("ben"), "GET", "/api/help/articles/self-hosting", None).await?.0 == 200);
    service.abort();
    db.close().await;
    Ok(())
}
