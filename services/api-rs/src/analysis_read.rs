//! Consumer-only reads of stored, measured track analysis.
use super::*;
use mint_analysis_lease::{ValidatedAnalysis, ANALYSIS_VERSION};
use serde_json::{json, Map, Value};

const MAX_RESULT_BYTES: i32 = 1_048_576;
const SESSION_EXPIRED: &str = "Playback access has expired. Sign in again.";
const ANALYSIS_UNAVAILABLE: &str = "Track analysis is unavailable.";

fn analysis_error(status: StatusCode) -> Response {
    error(status, ANALYSIS_UNAVAILABLE)
}

fn fields(value: &Value, required: &[&str], optional: &[&str]) -> Option<Map<String, Value>> {
    let source = value.as_object()?;
    let mut result = Map::new();
    for key in required {
        result.insert((*key).to_owned(), source.get(*key)?.clone());
    }
    for key in optional {
        if let Some(value) = source.get(*key) {
            result.insert((*key).to_owned(), value.clone());
        }
    }
    Some(result)
}

const SECTION: &[&str] = &["startSec", "endSec", "label", "energy", "loudnessDb"];
const ATTRIBUTES: &[&str] = &[
    "energy",
    "valence",
    "danceability",
    "acousticness",
    "instrumentalness",
    "speechiness",
    "liveness",
    "source",
];

fn objects(value: &Value, keys: &[&str]) -> Option<Value> {
    value
        .as_array()?
        .iter()
        .map(|item| fields(item, keys, &[]).map(Value::Object))
        .collect::<Option<Vec<_>>>()
        .map(Value::Array)
}

fn nullable(value: &Value, keys: &[&str]) -> Option<Value> {
    if value.is_null() {
        Some(Value::Null)
    } else {
        fields(value, keys, &[]).map(Value::Object)
    }
}

/// v3 extras for members: musical structure only, never embeddings or fingerprints.
fn insert_v3(result: &mut Map<String, Value>, value: &Value, keys: &[&str]) -> Option<()> {
    if value.get("version").and_then(Value::as_i64) != Some(3) {
        return Some(());
    }
    for key in keys {
        let field = value.get(*key)?;
        let projected = match *key {
            "rhythm" => fields(
                field,
                &["beats", "downbeats", "beatsPerBar", "confidence"],
                &[],
            )
            .map(Value::Object)?,
            "sections" => objects(field, SECTION)?,
            "hook" => nullable(field, &["startSec", "endSec", "confidence"])?,
            "timeline" => nullable(field, &["hopSec", "loudness", "low", "mid", "high"])?,
            "attributes" => fields(field, ATTRIBUTES, &[]).map(Value::Object)?,
            "tags" => objects(field, &["name", "kind", "score", "source"])?,
            _ => return None,
        };
        result.insert((*key).to_owned(), projected);
    }
    Some(())
}

fn playback_result(analysis: &ValidatedAnalysis) -> Option<Value> {
    let value = analysis.as_json();
    let mut result = fields(
        value,
        &[
            "version",
            "algorithm",
            "measuredAt",
            "durationSec",
            "integratedLufs",
            "truePeakDbtp",
            "leadingSilenceSec",
            "trailingSilenceSec",
            "waveform",
        ],
        &["lraLu", "crestFactorDb"],
    )?;
    result.insert(
        "tempo".into(),
        Value::Object(fields(
            value.get("tempo")?,
            &["bpm", "confidence"],
            &[
                "firstDownbeatSec",
                "beatIntervalSec",
                "tempoStability",
                "timeSignature",
            ],
        )?),
    );
    result.insert(
        "key".into(),
        Value::Object(fields(
            value.get("key")?,
            &["name", "confidence"],
            &["camelot", "openKey", "scale"],
        )?),
    );
    if analysis.version() >= 2 {
        result.insert(
            "structure".into(),
            Value::Object(fields(
                value.get("structure")?,
                &[
                    "introEndSec",
                    "outroStartSec",
                    "firstPeakSec",
                    "fadeInContourDb",
                    "fadeOutContourDb",
                ],
                &[],
            )?),
        );
        let classification = value.get("classification")?;
        let mut dto = fields(classification, &["valence", "arousal", "danceability"], &[])?;
        for key in ["genres", "moods"] {
            let values = classification
                .get(key)?
                .as_array()?
                .iter()
                .map(|value| fields(value, &["name", "confidence"], &[]).map(Value::Object))
                .collect::<Option<Vec<_>>>()?;
            dto.insert(key.into(), Value::Array(values));
        }
        let vocal = fields(
            classification.get("voiceInstrumental")?,
            &["label", "vocalPresence", "confidence"],
            &[],
        )?;
        dto.insert("voiceInstrumental".into(), Value::Object(vocal));
        result.insert("classification".into(), Value::Object(dto));
    }
    insert_v3(
        &mut result,
        value,
        &["rhythm", "sections", "hook", "attributes", "timeline"],
    )?;
    Some(Value::Object(result))
}

fn response_body(row: &sqlx::postgres::PgRow) -> Result<Value, ()> {
    let version: Option<i32> = row.try_get("analysis_version").map_err(|_| ())?;
    let status: Option<String> = row.try_get("analysis_status").map_err(|_| ())?;
    let (version, status) = match (version, status) {
        (None, None) => {
            return Ok(json!({"status":"missing","version":null,"upgrading":false,"result":null}))
        }
        (Some(version), Some(status))
            if matches!(
                status.as_str(),
                "pending" | "running" | "complete" | "failed" | "cancelled"
            ) =>
        {
            (version, status)
        }
        _ => return Err(()),
    };
    if version < 1 {
        return Ok(json!({"status":"missing","version":null,"upgrading":false,"result":null}));
    }
    let result_text: Option<String> = row.try_get("result_text").map_err(|_| ())?;
    let result = result_text
        .as_deref()
        .and_then(|text| ValidatedAnalysis::from_json_str(text).ok())
        .and_then(|analysis| playback_result(&analysis));
    let result_version = result
        .as_ref()
        .and_then(|result| result.get("version"))
        .and_then(Value::as_i64)
        .and_then(|version| i32::try_from(version).ok());
    let upgrading = result_version.is_some_and(|version| version < ANALYSIS_VERSION)
        && matches!(status.as_str(), "pending" | "running");
    Ok(json!({
        "status": status,
        "version": result_version.unwrap_or(version),
        "upgrading": upgrading,
        "result": result,
    }))
}

pub(super) async fn browser_read(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !state.browser_audio {
        return error(StatusCode::NOT_FOUND, "Track analysis is unavailable.");
    }
    let session = match browser_session(&state, &headers, SESSION_EXPIRED).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    read_for_session(state, id, session).await
}

async fn read_for_session(state: State, id: String, session: PlaybackSession) -> Response {
    let Some(id) = queue_id(&id) else {
        return analysis_error(StatusCode::BAD_REQUEST);
    };
    let query = format!(
        r#"SELECT {TRACK_MEDIA_FIELDS}, a.version AS analysis_version,
          a.status AS analysis_status,
          CASE WHEN a.version >= 1 AND a.status IN ('pending','running','complete')
                    AND octet_length(a.result::text) <= $2::integer
               THEN a.result::text END AS result_text
          FROM tracks t LEFT JOIN track_analysis a ON a.track_id=t.id
          WHERE t.id=$1 AND t.stage IN ('ready','analyzing')
            AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL)
            AND ({})"#,
        local_track::upload_access("$3")
    );
    let outcome = checked_playback_operation(
        &state,
        &session,
        async {
            let row = timeout(
                IO_TIMEOUT,
                sqlx::query(&query)
                    .bind(id)
                    .bind(MAX_RESULT_BYTES)
                    .bind(session.user_id)
                    .fetch_optional(&state.db),
            )
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
            let Some(row) = row else {
                return Ok(None);
            };
            if !row_media_source(&state, &row).is_ok_and(|(_, id)| media_type(&id).is_some()) {
                return Ok(None);
            }
            response_body(&row).map(Some)
        },
        |_| analysis_error(StatusCode::SERVICE_UNAVAILABLE),
        SESSION_EXPIRED,
    )
    .await;
    match outcome {
        Ok(Some(body)) => Json(body).into_response(),
        Ok(None) => analysis_error(StatusCode::NOT_FOUND),
        Err(response) => response,
    }
}

#[cfg(test)]
#[path = "analysis_read_tests.rs"]
pub(crate) mod tests;
