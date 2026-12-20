use crate::analysis_read::tests::{isolated_database, serve, state, uuid};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

pub(crate) async fn ask(port: u16, who: Option<&str>, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value)> {
    let cookie = who.map(|who| format!("Cookie: mint_session={who}\r\n")).unwrap_or_default();
    let body = body.map(|body| body.to_string()).unwrap_or_default();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream
        .write_all(
            format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://allowed.example\r\n{cookie}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await?;
    let (head, body) = raw.split_once("\r\n\r\n").context("a response")?;
    let status = head.split(' ').nth(1).context("a status")?.parse()?;
    Ok((status, serde_json::from_str(body).unwrap_or(Value::Null)))
}

#[tokio::test]
async fn members_share_themes_and_only_an_admin_dresses_the_server() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    for (n, name, role) in [(1u128, "ada", "user"), (2, "ben", "user"), (3, "root", "admin")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,$3,'unused','active',$4::text::role)")
            .bind(uuid(n)).bind(format!("{name}@example.test")).bind(name).bind(role).execute(&db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')")
            .bind(hex::encode(Sha256::digest(name))).bind(uuid(n)).execute(&db).await?;
    }
    let (_server, port) = serve(state(db.clone(), &scratch.0)).await?;
    let theme = |name: &str| json!({"theme": {"name": name, "colors": {"bg": "#101010"}}});
    let (status, made) = ask(port, Some("ada"), "POST", "/api/themes", Some(theme("Mine"))).await?;
    ensure!(status == 201, "{status} {made}");
    let path = format!("/api/themes/{}", made["id"].as_str().context("an id")?);

    // Private until it is shared, and never anyone else's to change.
    let (_, seen) = ask(port, Some("ben"), "GET", "/api/themes", None).await?;
    ensure!(seen == json!({"themes": [], "server": null}), "{seen}");
    let mut shared = theme("Ours");
    shared["shared"] = json!(true);
    ensure!(ask(port, Some("ben"), "PUT", &path, Some(shared.clone())).await?.0 == 404);
    ensure!(ask(port, Some("ben"), "DELETE", &path, None).await?.0 == 404);
    ensure!(ask(port, Some("ada"), "PUT", &path, Some(shared)).await?.0 == 200);
    let (_, seen) = ask(port, Some("ben"), "GET", "/api/themes", None).await?;
    ensure!(seen["themes"][0]["theme"]["name"] == "Ours" && seen["themes"][0]["by"] == "ada", "{seen}");

    for bad in [json!({}), json!({"theme": {"name": "x", "colors": {"bg": "url(x)"}}}), json!({"theme": {"name": " ", "colors": {"bg": "#101010"}}})] {
        ensure!(ask(port, Some("ada"), "POST", "/api/themes", Some(bad)).await?.0 == 400);
    }

    ensure!(ask(port, Some("ada"), "PUT", "/api/admin/theme", Some(theme("Hers"))).await?.0 == 403);
    ensure!(ask(port, None, "GET", "/api/themes", None).await?.0 == 401);
    ensure!(ask(port, Some("root"), "PUT", "/api/admin/theme", Some(theme("House"))).await?.0 == 200);
    // The sign-in page wears it, so it needs no session.
    ensure!(ask(port, None, "GET", "/api/themes/server", None).await?.1["theme"]["name"] == "House");
    ensure!(ask(port, Some("root"), "PUT", "/api/admin/theme", Some(json!({"theme": null}))).await?.0 == 200);
    ensure!(ask(port, None, "GET", "/api/themes/server", None).await?.1["theme"].is_null());
    ensure!(ask(port, Some("ada"), "DELETE", &path, None).await?.0 == 200);
    db.close().await;
    Ok(())
}
