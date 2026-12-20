use crate::{model::Row, status::Status};
use anyhow::{bail, Result};
use sqlx::{PgPool, Postgres, QueryBuilder, Row as _};
use std::collections::{HashMap, HashSet};

pub async fn upsert(pool: &PgPool, rows: &[Row], status: &mut Status) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut keys = HashSet::new();
    let mut paths = HashSet::new();
    for row in rows {
        if !keys.insert(&row.key) || !paths.insert(&row.path) {
            bail!("Duplicate library identity in batch");
        }
    }
    let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
    let keys: Vec<&str> = rows.iter().map(|r| r.key.as_str()).collect();
    let mut tx = pool.begin().await?;
    sqlx::query("set local lock_timeout = '5s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("set local statement_timeout = '30s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('mint-fs-library-index', 783))")
        .execute(&mut *tx)
        .await?;
    status.verify_owner().await?;
    let existing = sqlx::query("select id::text, existing_file_path, existing_library_key from tracks where existing_file_path = any($1) or existing_library_key = any($2) for update")
        .bind(&paths).bind(&keys).fetch_all(&mut *tx).await?;
    let mut by_path: HashMap<String, Vec<(String, Option<String>)>> = HashMap::new();
    let mut by_key: HashMap<String, String> = HashMap::new();
    for item in existing {
        let id: String = item.try_get("id")?;
        let path: Option<String> = item.try_get("existing_file_path")?;
        let key: Option<String> = item.try_get("existing_library_key")?;
        if let Some(key) = &key {
            by_key.insert(key.clone(), id.clone());
        }
        if let Some(path) = path {
            by_path.entry(path).or_default().push((id, key));
        }
    }
    for row in rows {
        let matches = by_path.get(&row.path).map(Vec::as_slice).unwrap_or(&[]);
        let owner = by_key.get(&row.key);
        if matches.len() > 1
            || (matches.len() == 1 && owner.is_some_and(|id| id != &matches[0].0))
            || (matches.len() == 1
                && matches[0]
                    .1
                    .as_deref()
                    .is_some_and(|key| key.starts_with("mint-fs:") && key != row.key))
        {
            bail!("Ambiguous existing library identity; manual review required");
        }
        if let [(id, key)] = matches {
            if key.as_deref() != Some(&row.key) {
                sqlx::query("update tracks set existing_library_key=$1 where id=$2::uuid")
                    .bind(&row.key)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
    }
    let mut query = QueryBuilder::<Postgres>::new(
        "insert into tracks (title,artist,album,year,duration_sec,existing_library_key,existing_file_path,existing_codec,existing_duration_sec,library_match_key,file_path,bytes,codec,stage,progress,ready_at,detail) ",
    );
    query.push_values(rows, |mut values, row| {
        values
            .push_bind(&row.title)
            .push_bind(&row.artist)
            .push_bind(&row.album)
            .push_bind(row.year)
            .push_bind(row.duration)
            .push_bind(&row.key)
            .push_bind(&row.path)
            .push_bind(&row.codec)
            .push_bind(row.duration)
            .push_bind(&row.match_key)
            .push_bind(&row.path)
            .push_bind(row.bytes)
            .push_bind(&row.codec)
            .push("'ready'")
            .push("1")
            .push("'1970-01-01 00:00:00+00'")
            .push("'Existing library (read-only)'");
    });
    query.push(r#" on conflict (existing_library_key) do update set
        existing_file_path=excluded.existing_file_path, existing_codec=excluded.existing_codec,
        existing_duration_sec=excluded.existing_duration_sec, library_match_key=excluded.library_match_key,
        title=case when tracks.file_path=tracks.existing_file_path then excluded.title else tracks.title end,
        artist=case when tracks.file_path=tracks.existing_file_path then excluded.artist else tracks.artist end,
        album=case when tracks.file_path=tracks.existing_file_path then excluded.album else tracks.album end,
        year=case when tracks.file_path=tracks.existing_file_path then excluded.year else tracks.year end,
        duration_sec=case when tracks.file_path=tracks.existing_file_path then excluded.duration_sec else tracks.duration_sec end,
        file_path=case when tracks.file_path=tracks.existing_file_path then excluded.existing_file_path else tracks.file_path end,
        codec=case when tracks.file_path=tracks.existing_file_path then excluded.codec else tracks.codec end,
        bytes=case when tracks.file_path=tracks.existing_file_path then excluded.bytes else tracks.bytes end"#);
    query.build().execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
