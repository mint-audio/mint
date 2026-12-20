use super::*;
use crate::analysis_read::tests::{isolated_database, state, uuid};
use anyhow::{ensure, Result};
use axum::body::Body;
use serde_json::Value;
use tower::ServiceExt;

async fn request(
    app: Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
    body: &str,
) -> Result<(StatusCode, Value)> {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    if !body.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let response = app
        .oneshot(builder.body(Body::from(body.to_owned()))?)
        .await?;
    let status = response.status();
    ensure!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            == Some("private, no-store")
    );
    let bytes = to_bytes(response.into_body(), 100_000).await?;
    Ok((status, serde_json::from_slice(&bytes)?))
}

#[tokio::test]
async fn jobs_admin_postgres_authorization_retry_and_conflicts() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let app = router(state(pool.clone(), &scratch.0));
    for (id, role, token) in [(1, "admin", "admin-token"), (2, "user", "member-token")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Fixture','unused','active',$3::text::role)")
            .bind(uuid(id)).bind(format!("{id}@example.test")).bind(role).execute(&pool).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser')")
            .bind(hash(token)).bind(uuid(id)).execute(&pool).await?;
    }
    let admin = Some("mint_session=admin-token");
    let member = Some("mint_session=member-token");
    let path = "/api/admin/acquisition-jobs";
    ensure!(
        request(app.clone(), Method::GET, path, None, None, "")
            .await?
            .0
            == StatusCode::UNAUTHORIZED
    );
    ensure!(
        request(app.clone(), Method::GET, path, member, None, "")
            .await?
            .0
            == StatusCode::FORBIDDEN
    );
    ensure!(
        request(
            app.clone(),
            Method::GET,
            path,
            admin,
            Some("https://evil.example"),
            ""
        )
        .await?
        .0 == StatusCode::FORBIDDEN
    );
    ensure!(
        request(
            app.clone(),
            Method::GET,
            "/api/admin/acquisition-jobs?state=unknown",
            admin,
            None,
            ""
        )
        .await?
        .0 == StatusCode::BAD_REQUEST
    );
    for id in 100..153 {
        sqlx::query("INSERT INTO tracks(id,title,artist,stage,error,detail) VALUES($1,$2,'Artist','failed','Demo could not be reached.','private detail')")
            .bind(uuid(id)).bind(format!("Track {id}")).execute(&pool).await?;
        sqlx::query("INSERT INTO user_tracks(user_id,track_id) VALUES($1,$2)")
            .bind(uuid(2))
            .bind(uuid(id))
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO acquisition_jobs(track_id,requested_by,state,attempts,updated_at) VALUES($1,$2,'failed',2,now()+$3::bigint*interval '1 second')")
            .bind(uuid(id)).bind(uuid(2)).bind(id as i64).execute(&pool).await?;
    }
    let (status, page) = request(app.clone(), Method::GET, path, admin, None, "").await?;
    ensure!(status == StatusCode::OK && page["jobs"].as_array().unwrap().len() == 50);
    ensure!(
        page["jobs"][0]["reason"] == "Demo could not be reached."
            && page["jobs"][0]["retryAt"].is_null()
            && !page.to_string().contains("private detail")
            && !page.to_string().contains("requested_by")
    );
    let cursor = page["nextCursor"].as_str().unwrap();
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("state", "failed")
        .append_pair("cursor", cursor)
        .finish();
    let (_, second) = request(
        app.clone(),
        Method::GET,
        &format!("{path}?{query}"),
        admin,
        None,
        "",
    )
    .await?;
    ensure!(second["jobs"].as_array().unwrap().len() == 3 && second["nextCursor"].is_null());
    let first = &page["jobs"][0];
    let track = first["trackId"].as_str().unwrap();
    let retry_path = format!("{path}/{track}/retry");
    let body = json!({"updatedAt":first["updatedAt"]}).to_string();
    ensure!(
        request(
            app.clone(),
            Method::POST,
            &retry_path,
            member,
            Some("https://allowed.example"),
            &body
        )
        .await?
        .0 == StatusCode::FORBIDDEN
    );
    ensure!(
        request(
            app.clone(),
            Method::POST,
            &retry_path,
            admin,
            Some("https://evil.example"),
            &body
        )
        .await?
        .0 == StatusCode::FORBIDDEN
    );
    ensure!(
        request(app.clone(), Method::POST, &retry_path, admin, None, &body)
            .await?
            .0
            == StatusCode::FORBIDDEN
    );
    ensure!(
        request(
            app.clone(),
            Method::POST,
            &retry_path,
            admin,
            Some("https://allowed.example"),
            &body
        )
        .await?
        .0 == StatusCode::OK
    );
    ensure!(
        request(
            app.clone(),
            Method::POST,
            &retry_path,
            admin,
            Some("https://allowed.example"),
            &body
        )
        .await?
        .0 == StatusCode::CONFLICT
    );
    let (stage, state, attempts): (String, String, i32) = sqlx::query_as("SELECT t.stage::text,j.state,j.attempts FROM tracks t JOIN acquisition_jobs j ON j.track_id=t.id WHERE t.id=$1::uuid")
        .bind(track).fetch_one(&pool).await?;
    ensure!(stage == "queued" && state == "queued" && attempts == 0);

    let second_job = &page["jobs"][1];
    let concurrent_job = &page["jobs"][2];
    let concurrent_path = format!(
        "{path}/{}/retry",
        concurrent_job["trackId"].as_str().unwrap()
    );
    let concurrent_body = json!({"updatedAt":concurrent_job["updatedAt"]}).to_string();
    let (a, b) = tokio::join!(
        request(
            app.clone(),
            Method::POST,
            &concurrent_path,
            admin,
            Some("https://allowed.example"),
            &concurrent_body
        ),
        request(
            app.clone(),
            Method::POST,
            &concurrent_path,
            admin,
            Some("https://allowed.example"),
            &concurrent_body
        )
    );
    let statuses = [a?.0, b?.0];
    ensure!(statuses.contains(&StatusCode::OK) && statuses.contains(&StatusCode::CONFLICT));

    let running_job = &page["jobs"][3];
    let running_id = running_job["trackId"].as_str().unwrap();
    sqlx::query("UPDATE acquisition_jobs SET state='running',lease_token=$2,lease_expires_at=now()+interval '1 minute',updated_at=clock_timestamp() WHERE track_id=$1::uuid")
        .bind(running_id).bind(uuid(900)).execute(&pool).await?;
    let running_path = format!("{path}/{running_id}/retry");
    let running_body = json!({"updatedAt":running_job["updatedAt"]}).to_string();
    ensure!(
        request(
            app.clone(),
            Method::POST,
            &running_path,
            admin,
            Some("https://allowed.example"),
            &running_body
        )
        .await?
        .0 == StatusCode::CONFLICT
    );
    let lease: Option<Uuid> =
        sqlx::query_scalar("SELECT lease_token FROM acquisition_jobs WHERE track_id=$1::uuid")
            .bind(running_id)
            .fetch_one(&pool)
            .await?;
    ensure!(lease == Some(uuid(900)));

    let retry_path = format!("{path}/{}/retry", second_job["trackId"].as_str().unwrap());
    let body = json!({"updatedAt":second_job["updatedAt"]}).to_string();
    sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
        .bind(uuid(2))
        .execute(&pool)
        .await?;
    ensure!(
        request(
            app.clone(),
            Method::POST,
            &retry_path,
            admin,
            Some("https://allowed.example"),
            &body
        )
        .await?
        .0 == StatusCode::CONFLICT
    );
    let stage: String = sqlx::query_scalar("SELECT stage::text FROM tracks WHERE id=$1::uuid")
        .bind(second_job["trackId"].as_str().unwrap())
        .fetch_one(&pool)
        .await?;
    ensure!(stage == "failed");

    // Retrying all takes only failed songs whose member can still have them.
    let all = format!("{path}/retry-failed");
    let origin = Some("https://allowed.example");
    ensure!(
        request(app.clone(), Method::POST, &all, member, origin, "")
            .await?
            .0
            == StatusCode::UNAUTHORIZED
    );
    let (status, none) = request(app.clone(), Method::POST, &all, admin, origin, "").await?;
    ensure!(status == StatusCode::OK && none["queued"] == 0);
    sqlx::query("UPDATE users SET status='active' WHERE id=$1")
        .bind(uuid(2))
        .execute(&pool)
        .await?;
    ensure!(
        request(app.clone(), Method::POST, &all, member, origin, "")
            .await?
            .0
            == StatusCode::FORBIDDEN
    );
    let failed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM acquisition_jobs j JOIN tracks t ON t.id=j.track_id
         WHERE j.state='failed' AND t.stage='failed'",
    )
    .fetch_one(&pool)
    .await?;
    let (_, done) = request(app.clone(), Method::POST, &all, admin, origin, "").await?;
    ensure!(failed > 40 && done["queued"] == failed);
    let (left, fresh): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE j.state='failed'),
                count(*) FILTER (WHERE j.state='queued' AND j.bulk AND j.attempts=0 AND t.stage='queued' AND t.error IS NULL)
         FROM acquisition_jobs j JOIN tracks t ON t.id=j.track_id",
    )
    .fetch_one(&pool)
    .await?;
    ensure!(left == 0 && fresh == failed);
    sqlx::query("UPDATE users SET role='user' WHERE id=$1")
        .bind(uuid(1))
        .execute(&pool)
        .await?;
    ensure!(request(app, Method::GET, path, admin, None, "").await?.0 == StatusCode::FORBIDDEN);
    Ok(())
}
