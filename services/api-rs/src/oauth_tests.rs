//! Sign in with Mint, from the app's first request to the member ending it, over HTTP and a database of its own.
use crate::analysis_read::tests::{isolated_database, serve, state, uuid};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

struct Web(u16);
impl Web {
    async fn send(&self, method: &str, path: &str, headers: &str, body: &str) -> Result<(u16, Value)> {
        let mut stream = TcpStream::connect(("127.0.0.1", self.0)).await?;
        stream.write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await?;
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await?;
        let (head, body) = raw.split_once("\r\n\r\n").context("a response")?;
        Ok((head.split(' ').nth(1).context("a status")?.parse()?, serde_json::from_str(body).unwrap_or(Value::Null)))
    }
    async fn member(&self, who: &str, method: &str, path: &str, body: Value) -> Result<(u16, Value)> {
        let headers = format!("Cookie: mint_session={who}\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n");
        self.send(method, path, &headers, &if body.is_null() { String::new() } else { body.to_string() }).await
    }
    async fn form(&self, path: &str, body: &str) -> Result<(u16, Value)> {
        self.send("POST", path, "Content-Type: application/x-www-form-urlencoded\r\n", body).await
    }
    async fn bearer(&self, method: &str, path: &str, token: &str) -> Result<(u16, Value)> {
        self.send(method, path, &format!("Authorization: Bearer {token}\r\nContent-Type: application/json\r\n"), "").await
    }
}

const VERIFIER: &str = "a-verifier-that-is-long-enough-to-be-allowed-here";

/// The member agrees; the code from the address they are sent to.
async fn agree(web: &Web, who: &str, query: &str) -> Result<String> {
    let (status, done) = web.member(who, "POST", "/api/oauth/answer", json!({"query": query, "allow": true})).await?;
    let to = done["redirect"].as_str().context(format!("{status} {done}"))?;
    ensure!(to.starts_with("https://app.example/back?code=") && to.contains("state=s1"), "{to}");
    Ok(to.split("code=").nth(1).and_then(|rest| rest.split('&').next()).context("a code")?.to_owned())
}

#[tokio::test]
async fn an_app_signs_members_in_and_never_gets_more_than_they_agreed_to() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    for (n, name, role) in [(1u128, "ada", "user"), (3, "root", "admin")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,$3,'unused','active',$4::text::role)")
            .bind(uuid(n)).bind(format!("{name}@example.test")).bind(name).bind(role).execute(&db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')")
            .bind(hex::encode(Sha256::digest(name))).bind(uuid(n)).execute(&db).await?;
    }
    let mut state = state(db.clone(), &scratch.0);
    state.browser_auth = true;
    let (_server, port) = serve(state).await?;
    let web = Web(port);

    let (status, app) = web.member("ada", "POST", "/api/oauth/apps", json!({"name": "Scrobbler", "redirectUris": ["https://app.example/back"], "secret": true})).await?;
    ensure!(status == 201, "{status} {app}");
    let (id, secret) = (app["id"].as_str().context("id")?, app["secret"].as_str().context("secret")?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER));
    let query = |scope: &str| format!("response_type=code&client_id={id}&redirect_uri=https%3A%2F%2Fapp.example%2Fback&state=s1&nonce=n1&scope={scope}&code_challenge={challenge}&code_challenge_method=S256");

    // What the member reads first. Nobody is sent to an address the app didn't register.
    let (_, shown) = web.member("root", "GET", &format!("/api/oauth/request?{}", query("openid+email+library.read")), Value::Null).await?;
    ensure!(shown["app"]["name"] == "Scrobbler" && shown["app"]["by"] == "ada" && shown["scopes"].as_array().map(Vec::len) == Some(3) && shown["known"] == false, "{shown}");
    let (status, refused) = web.member("root", "GET", &format!("/api/oauth/request?{}", query("openid").replace("app.example", "evil.example")), Value::Null).await?;
    ensure!(status == 400 && refused["redirect"].is_null(), "{refused}");
    let (_, no) = web.member("root", "POST", "/api/oauth/answer", json!({"query": query("openid"), "allow": false})).await?;
    ensure!(no["redirect"].as_str().is_some_and(|to| to.contains("error=access_denied") && !to.contains("code=")), "{no}");
    // Another website can't agree for a member, and neither can a request without a session.
    ensure!(web.send("POST", "/api/oauth/answer", "Cookie: mint_session=root\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\n", &json!({"query": query("openid"), "allow": true}).to_string()).await?.0 == 403);
    ensure!(web.member("nobody", "POST", "/api/oauth/answer", json!({"query": query("openid"), "allow": true})).await?.0 == 401);

    // A wrong verifier or secret gets nothing, and a code that failed is spent.
    let trade = |code: &str, secret: &str, verifier: &str| format!("grant_type=authorization_code&code={code}&client_id={id}&client_secret={secret}&redirect_uri=https%3A%2F%2Fapp.example%2Fback&code_verifier={verifier}");
    let code = agree(&web, "root", &query("openid+email+library.read")).await?;
    ensure!(web.form("/oauth/token", &trade(&code, "wrong", VERIFIER)).await?.0 == 401);
    ensure!(web.form("/oauth/token", &trade(&code, secret, "wrong")).await?.0 == 400);
    ensure!(web.form("/oauth/token", &trade(&code, secret, VERIFIER)).await?.0 == 400);

    let code = agree(&web, "root", &query("openid+email+library.read")).await?;
    let (status, tokens) = web.form("/oauth/token", &trade(&code, secret, VERIFIER)).await?;
    ensure!(status == 200, "{status} {tokens}");
    let access = tokens["access_token"].as_str().context("access")?;
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(tokens["id_token"].as_str().and_then(|token| token.split('.').nth(1)).context("claims")?)?)?;
    ensure!(claims["aud"] == id && claims["nonce"] == "n1" && claims["sub"] == json!(uuid(3)) && claims["email"] == "root@example.test" && claims["email_verified"] == false && claims["name"].is_null(), "{claims}");

    // The signature is real: it fits the published key and nothing else.
    let (_, keys) = web.send("GET", "/oauth/jwks", "", "").await?;
    let number = |name: &str| anyhow::Ok(rsa::BigUint::from_bytes_be(&URL_SAFE_NO_PAD.decode(keys["keys"][0][name].as_str().context("a key")?)?));
    let public = rsa::RsaPublicKey::new(number("n")?, number("e")?)?;
    let (signed, signature) = tokens["id_token"].as_str().and_then(|token| token.rsplit_once('.')).context("signature")?;
    let check = |text: &str| anyhow::Ok(public.verify(rsa::Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(text), &URL_SAFE_NO_PAD.decode(signature)?).is_ok());
    ensure!(check(signed)? && !check(&format!("{signed}x"))?);

    // An administrator's app sees their music, can't change it, and is no administrator.
    ensure!(web.bearer("GET", "/oauth/userinfo", access).await?.1["email"] == "root@example.test");
    let (status, me) = web.bearer("GET", "/api/v1/me", access).await?;
    ensure!(status == 200 && me["data"].get("role").or(me.get("role")) == Some(&json!("user")), "{status} {me}");
    ensure!(web.bearer("PUT", &format!("/api/v1/me/likes/{}", uuid(9)), access).await?.0 == 403);
    for path in ["/api/admin/accounts", "/api/oauth/connections", "/api/mcp/tokens"] {
        let (status, _) = web.bearer("GET", path, access).await?;
        ensure!((400..500).contains(&status), "{path} {status}");
    }

    // Refreshing works once for each token. Using a spent one later ends them all.
    let renew = |token: &Value| format!("grant_type=refresh_token&refresh_token={}&client_id={id}&client_secret={secret}", token.as_str().unwrap_or_default());
    let (status, next) = web.form("/oauth/token", &renew(&tokens["refresh_token"])).await?;
    ensure!(status == 200 && next["refresh_token"] != tokens["refresh_token"], "{next}");
    sqlx::query("UPDATE oauth_tokens SET used_at=now()-interval '5 minutes' WHERE used_at IS NOT NULL").execute(&db).await?;
    ensure!(web.form("/oauth/token", &renew(&tokens["refresh_token"])).await?.0 == 400);
    ensure!(web.form("/oauth/token", &renew(&next["refresh_token"])).await?.0 == 400);
    ensure!(web.bearer("GET", "/api/v1/me", access).await?.0 == 401);

    // Without a library scope there is no way into the API at all, and a member can end it any time.
    let code = agree(&web, "root", &query("openid+profile")).await?;
    let (_, tokens) = web.form("/oauth/token", &trade(&code, secret, VERIFIER)).await?;
    let access = tokens["access_token"].as_str().context("access")?;
    ensure!(web.bearer("GET", "/api/v1/me", access).await?.0 == 401);
    ensure!(web.bearer("GET", "/oauth/userinfo", access).await?.1["name"] == "root");
    let (_, list) = web.member("root", "GET", "/api/oauth/connections", Value::Null).await?;
    let path = format!("/api/oauth/connections/{}", list["connections"][0]["id"].as_str().context("a connection")?);
    ensure!(web.member("ada", "DELETE", &path, Value::Null).await?.0 == 404);
    ensure!(web.member("root", "DELETE", &path, Value::Null).await?.0 == 200);
    ensure!(web.bearer("GET", "/oauth/userinfo", access).await?.0 == 401);

    // Apps may introduce themselves, but one without a secret has to use PKCE.
    let (status, own) = web.send("POST", "/oauth/register", "Content-Type: application/json\r\n", &json!({"client_name": "Agent", "redirect_uris": ["http://127.0.0.1/cb"], "token_endpoint_auth_method": "none"}).to_string()).await?;
    ensure!(status == 201 && own["client_secret"].is_null(), "{own}");
    let bare = format!("response_type=code&client_id={}&redirect_uri=http%3A%2F%2F127.0.0.1%3A5555%2Fcb", own["client_id"].as_str().context("id")?);
    let (_, told) = web.member("ada", "GET", &format!("/api/oauth/request?{bare}"), Value::Null).await?;
    ensure!(told["redirect"].as_str().is_some_and(|to| to.starts_with("http://127.0.0.1:5555/cb?error=invalid_request")), "{told}");
    db.close().await;
    Ok(())
}
