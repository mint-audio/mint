//! Conservative parsing of MusicBrainz release-detail track observations.
//!
//! These observations are not proof of a complete or consistent release.
//! The worker does not use these API-page observations as complete snapshots.

use serde_json::Value;
use sqlx::{PgPool, Row};
use std::collections::HashSet;
use uuid::Uuid;

const MAX_MEDIA: usize = 100;
const MAX_TRACKS: usize = 1000;
pub(crate) const MAX_TRACK_TEXT_BYTES: usize = 2000;
pub(crate) const MAX_TRACK_NUMBER_BYTES: usize = 128;

/// An explicit single artist credit, never an identity inferred from text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtistIdentity {
    Missing,
    Ambiguous,
    Verified(Uuid),
}

impl ArtistIdentity {
    pub fn status(&self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Ambiguous => "ambiguous",
            Self::Verified(_) => "verified",
        }
    }

    pub fn id(&self) -> Option<Uuid> {
        match self {
            Self::Verified(id) => Some(*id),
            _ => None,
        }
    }

    pub(crate) fn from_stored(status: &str, id: Option<Uuid>) -> Option<Self> {
        match (status, id) {
            ("missing", None) => Some(Self::Missing),
            ("ambiguous", None) => Some(Self::Ambiguous),
            ("verified", Some(id)) if !id.is_nil() => Some(Self::Verified(id)),
            _ => None,
        }
    }
}

fn credit_identity(
    declared_count: Option<i16>,
    observed_count: i64,
    artist: Option<Uuid>,
) -> ArtistIdentity {
    if declared_count.is_some_and(|count| count > 1) || observed_count > 1 {
        ArtistIdentity::Ambiguous
    } else if declared_count == Some(1) && observed_count == 1 {
        artist
            .filter(|id| !id.is_nil())
            .map(ArtistIdentity::Verified)
            .unwrap_or(ArtistIdentity::Missing)
    } else {
        ArtistIdentity::Missing
    }
}

/// One occurrence, not one unique recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackOccurrence {
    pub track_id: Uuid,
    pub recording_id: Uuid,
    pub disc: i32,
    pub position: i32,
}

/// One medium's observed range. Counts do not establish release completeness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediumObservation {
    pub disc: i32,
    pub offset: i32,
    pub expected: i32,
    pub tracks: Vec<TrackOccurrence>,
}

/// Release and release-group identities explicitly present in one response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseObservation {
    pub release_id: Uuid,
    pub release_group_id: Uuid,
    pub media: Vec<MediumObservation>,
}

/// One track row in an operator-supplied MusicBrainz mirror snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorTrack {
    pub track_id: Uuid,
    pub recording_id: Uuid,
    pub position: i32,
    pub is_data_track: bool,
    pub title: String,
    pub artist_credit: String,
    pub artist_identity: ArtistIdentity,
    pub number: String,
    pub duration_ms: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorMedium {
    pub medium_id: Uuid,
    pub position: i32,
    pub tracks: Vec<MirrorTrack>,
}

/// A point-in-time view of the configured mirror, not a published catalog album.
///
/// The operator is responsible for ensuring the database is a faithful,
/// correctly configured MusicBrainz mirror. The replication sequence is a
/// watermark, not proof the snapshot is exactly at a completed packet boundary.
/// Equality compares occurrence data, not the private lease binding.
#[derive(Debug, Clone)]
pub struct MirrorRelease {
    pub(crate) release_id: Uuid,
    pub(crate) release_group_id: Uuid,
    pub(crate) replication_sequence: i32,
    pub(crate) title: Option<String>,
    pub(crate) artist_identity: ArtistIdentity,
    pub(crate) media: Vec<MirrorMedium>,
    pub(crate) lease_binding: Option<(Uuid, i64)>,
}

impl PartialEq for MirrorRelease {
    fn eq(&self, other: &Self) -> bool {
        self.release_id == other.release_id
            && self.release_group_id == other.release_group_id
            && self.replication_sequence == other.replication_sequence
            && self.title == other.title
            && self.artist_identity == other.artist_identity
            && self.media == other.media
    }
}
impl Eq for MirrorRelease {}

impl MirrorRelease {
    pub fn release_id(&self) -> Uuid {
        self.release_id
    }
    pub fn release_group_id(&self) -> Uuid {
        self.release_group_id
    }
    pub fn replication_sequence(&self) -> i32 {
        self.replication_sequence
    }
    pub fn media(&self) -> &[MirrorMedium] {
        &self.media
    }
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }
    pub fn artist_identity(&self) -> &ArtistIdentity {
        &self.artist_identity
    }
    pub(crate) fn bound_to(&self, lease: &ReleaseLease) -> bool {
        self.lease_binding == Some((lease.token, lease.album_revision))
    }
}

/// Read a bounded release from a schema-31 MusicBrainz mirror in one snapshot.
///
/// This diagnostic reader does not authenticate the mirror, select a release,
/// fence a catalog revision or lease, publish anything, or feed hydration.
/// Missing, malformed and unsupported data returns `None`; database errors
/// return an error. Position zero is retained as a pregap and data tracks are
/// retained separately by their flag. Repeated recording IDs are permitted.
pub async fn read_mirror_release(
    pool: &PgPool,
    release_id: Uuid,
    release_group_id: Uuid,
) -> Result<Option<MirrorRelease>, sqlx::Error> {
    if release_id.is_nil() || release_group_id.is_nil() {
        return Ok(None);
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout = '5000ms'")
        .execute(&mut *tx)
        .await?;
    let result = read_mirror_release_in_transaction(&mut tx, release_id, release_group_id).await?;
    tx.commit().await?;
    Ok(result)
}

/// Identity and lease of the existing page-zero MusicBrainz release job.
pub struct ReleaseLease {
    pub release_id: Uuid,
    pub release_group_id: Uuid,
    pub album_revision: i64,
    pub token: Uuid,
}

/// Read a new mirror observation bound to the exact lease and album revision.
///
/// The caller must pass the trusted, operator-configured mirror pool and a
/// lease it has already acquired. The publisher independently verifies that
/// lease and album revision in the catalog before accepting this observation.
pub async fn read_mirror_release_for_lease(
    pool: &PgPool,
    lease: &ReleaseLease,
) -> Result<Option<MirrorRelease>, sqlx::Error> {
    if lease.token.is_nil() || lease.album_revision <= 0 {
        return Ok(None);
    }
    let mut observation =
        read_mirror_release(pool, lease.release_id, lease.release_group_id).await?;
    if let Some(release) = &mut observation {
        release.lease_binding = Some((lease.token, lease.album_revision));
    }
    Ok(observation)
}

async fn read_mirror_release_in_transaction(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    release_id: Uuid,
    release_group_id: Uuid,
) -> Result<Option<MirrorRelease>, sqlx::Error> {
    let controls = sqlx::query(
        r#"SELECT id, current_schema_sequence, current_replication_sequence
           FROM musicbrainz.replication_control LIMIT 2"#,
    )
    .fetch_all(&mut **tx)
    .await?;
    if controls.len() != 1
        || controls[0].try_get::<i32, _>("id")? != 1
        || controls[0].try_get::<i32, _>("current_schema_sequence")? != 31
    {
        return Ok(None);
    }
    let Some(replication_sequence) =
        controls[0].try_get::<Option<i32>, _>("current_replication_sequence")?
    else {
        return Ok(None);
    };
    if replication_sequence < 0 {
        return Ok(None);
    }
    let release_rows = sqlx::query(
        r#"SELECT r.id,CASE WHEN octet_length(r.name)<=2000 AND r.name<>'' THEN r.name END AS title,
                  ac.artist_count,credit.credit_count,credit.artist_id
           FROM musicbrainz.release r
           JOIN musicbrainz.release_group g ON g.id=r.release_group
           LEFT JOIN musicbrainz.artist_credit ac ON ac.id=r.artist_credit
           LEFT JOIN LATERAL (
             SELECT count(*) AS credit_count,(array_agg(c.gid))[1] AS artist_id
             FROM (SELECT a.gid FROM musicbrainz.artist_credit_name n
                   LEFT JOIN musicbrainz.artist a ON a.id=n.artist
                   WHERE n.artist_credit=r.artist_credit ORDER BY n.position LIMIT 2) c
           ) credit ON true
           WHERE r.gid=$1 AND g.gid=$2 LIMIT 2"#,
    )
    .bind(release_id)
    .bind(release_group_id)
    .fetch_all(&mut **tx)
    .await?;
    if release_rows.len() != 1 {
        return Ok(None);
    }
    let release_row_id: i32 = release_rows[0].try_get("id")?;
    let title: Option<String> = release_rows[0].try_get("title")?;
    let artist_identity = credit_identity(
        release_rows[0].try_get("artist_count")?,
        release_rows[0].try_get("credit_count")?,
        release_rows[0].try_get("artist_id")?,
    );
    let media_rows = sqlx::query(
        r#"SELECT id,gid,position,track_count FROM musicbrainz.medium
           WHERE release=$1 ORDER BY position,id LIMIT 101"#,
    )
    .bind(release_row_id)
    .fetch_all(&mut **tx)
    .await?;
    if media_rows.is_empty() || media_rows.len() > MAX_MEDIA {
        return Ok(None);
    }
    let mut media = Vec::with_capacity(media_rows.len());
    let mut medium_ids = Vec::with_capacity(media_rows.len());
    let mut medium_gids = HashSet::new();
    let mut expected = Vec::with_capacity(media_rows.len());
    let mut expected_total = 0usize;
    for (index, row) in media_rows.iter().enumerate() {
        let medium_id: Uuid = row.try_get("gid")?;
        let position: i32 = row.try_get("position")?;
        let count: i32 = row.try_get("track_count")?;
        if position != index as i32 + 1
            || !(1..=MAX_TRACKS as i32).contains(&count)
            || medium_id.is_nil()
            || !medium_gids.insert(medium_id)
        {
            return Ok(None);
        }
        expected_total += count as usize;
        if expected_total > MAX_TRACKS {
            return Ok(None);
        }
        medium_ids.push(row.try_get::<i32, _>("id")?);
        expected.push(count as usize);
        media.push(MirrorMedium {
            medium_id,
            position,
            tracks: Vec::new(),
        });
    }
    let rows = sqlx::query(
        r#"SELECT t.medium,t.gid,t.position,t.is_data_track,r.gid AS recording_gid,
                  CASE WHEN octet_length(t.name)<=2000 THEN t.name END AS title,
                  CASE WHEN octet_length(ac.name)<=2000 THEN ac.name END AS artist_credit,
                  CASE WHEN octet_length(t.number)<=128 THEN t.number END AS number,
                  t.length AS duration_ms,ac.artist_count,credit.credit_count,credit.artist_id
           FROM musicbrainz.track t
           LEFT JOIN musicbrainz.recording r ON r.id=t.recording
           LEFT JOIN musicbrainz.artist_credit ac ON ac.id=t.artist_credit
           LEFT JOIN LATERAL (
             SELECT count(*) AS credit_count,(array_agg(c.gid))[1] AS artist_id
             FROM (SELECT a.gid FROM musicbrainz.artist_credit_name n
                   LEFT JOIN musicbrainz.artist a ON a.id=n.artist
                   WHERE n.artist_credit=t.artist_credit ORDER BY n.position LIMIT 2) c
           ) credit ON true
           WHERE t.medium=ANY($1)
           ORDER BY t.medium,t.position,t.id LIMIT 1001"#,
    )
    .bind(&medium_ids)
    .fetch_all(&mut **tx)
    .await?;
    if rows.len() != expected_total {
        return Ok(None);
    }
    let medium_indices: std::collections::HashMap<_, _> = medium_ids
        .into_iter()
        .enumerate()
        .map(|(index, id)| (id, index))
        .collect();
    let mut track_ids = HashSet::new();
    for row in rows {
        let medium: i32 = row.try_get("medium")?;
        let Some(&index) = medium_indices.get(&medium) else {
            return Ok(None);
        };
        let track_id: Uuid = row.try_get("gid")?;
        let Some(recording_id) = row.try_get::<Option<Uuid>, _>("recording_gid")? else {
            return Ok(None);
        };
        let position: i32 = row.try_get("position")?;
        let is_data_track: bool = row.try_get("is_data_track")?;
        let Some(title) = row.try_get::<Option<String>, _>("title")? else {
            return Ok(None);
        };
        let Some(artist_credit) = row.try_get::<Option<String>, _>("artist_credit")? else {
            return Ok(None);
        };
        let Some(number) = row.try_get::<Option<String>, _>("number")? else {
            return Ok(None);
        };
        let duration_ms: Option<i32> = row.try_get("duration_ms")?;
        let artist_identity = credit_identity(
            row.try_get("artist_count")?,
            row.try_get("credit_count")?,
            row.try_get("artist_id")?,
        );
        let tracks = &mut media[index].tracks;
        let first = tracks.first().map_or(position, |track| track.position);
        if !matches!(first, 0 | 1)
            || position != first + tracks.len() as i32
            || (position == 0 && is_data_track)
            || track_id.is_nil()
            || recording_id.is_nil()
            || duration_ms.is_some_and(|duration| duration <= 0)
            || !track_ids.insert(track_id)
        {
            return Ok(None);
        }
        tracks.push(MirrorTrack {
            track_id,
            recording_id,
            position,
            is_data_track,
            title,
            artist_credit,
            artist_identity,
            number,
            duration_ms,
        });
    }
    if media
        .iter()
        .zip(expected)
        .any(|(medium, count)| medium.tracks.len() != count)
    {
        return Ok(None);
    }
    Ok(Some(MirrorRelease {
        release_id,
        release_group_id,
        replication_sequence,
        title,
        artist_identity,
        media,
        lease_binding: None,
    }))
}

fn id(value: &Value) -> Option<Uuid> {
    let text = value.as_str()?;
    let parsed = Uuid::parse_str(text).ok()?;
    (parsed.hyphenated().to_string() == text).then_some(parsed)
}

/// Validate bounded, explicitly identified observations from one release lookup.
///
/// The caller must enforce trusted transport, rate limits and response-size
/// limits. `None` means invalid or unsupported; `Some` is still *partial* and
/// must not be published as a complete snapshot.
pub fn parse_release_lookup(
    body: &Value,
    expected_release: Uuid,
    expected_group: Uuid,
) -> Option<ReleaseObservation> {
    let release_id = id(&body["id"])?;
    let release_group_id = id(&body["release-group"]["id"])?;
    if release_id != expected_release || release_group_id != expected_group {
        return None;
    }
    let media = body["media"].as_array()?;
    if media.is_empty() || media.len() > MAX_MEDIA {
        return None;
    }
    let mut discs = HashSet::new();
    let mut track_ids = HashSet::new();
    let mut total = 0;
    let mut observations = Vec::with_capacity(media.len());
    for medium in media {
        let disc = i32::try_from(medium["position"].as_i64()?).ok()?;
        if !(1..=100).contains(&disc) || !discs.insert(disc) {
            return None;
        }
        let offset = i32::try_from(medium["track-offset"].as_i64()?).ok()?;
        let expected = i32::try_from(medium["track-count"].as_i64()?).ok()?;
        let tracks = medium["tracks"].as_array()?;
        let length = i32::try_from(tracks.len()).ok()?;
        if !(0..=10_000).contains(&expected)
            || !(0..=expected).contains(&offset)
            || length > expected - offset
            || (length == 0 && offset != expected)
        {
            return None;
        }
        total += tracks.len();
        if total > MAX_TRACKS {
            return None;
        }
        let mut occurrences = Vec::with_capacity(tracks.len());
        for (index, track) in tracks.iter().enumerate() {
            let position = i32::try_from(track["position"].as_i64()?).ok()?;
            if position != offset + i32::try_from(index).ok()? + 1 {
                return None;
            }
            let track_id = id(&track["id"])?;
            let recording_id = id(&track["recording"]["id"])?;
            if !track_ids.insert(track_id) {
                return None;
            }
            occurrences.push(TrackOccurrence {
                track_id,
                recording_id,
                disc,
                position,
            });
        }
        observations.push(MediumObservation {
            disc,
            offset,
            expected,
            tracks: occurrences,
        });
    }
    observations.sort_by_key(|medium| medium.disc);
    Some(ReleaseObservation {
        release_id,
        release_group_id,
        media: observations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const RELEASE: &str = "11111111-1111-4111-8111-111111111111";
    const GROUP: &str = "22222222-2222-4222-8222-222222222222";
    const RECORDING: &str = "33333333-3333-4333-8333-333333333333";
    const TRACK1: &str = "44444444-4444-4444-8444-444444444444";
    const TRACK2: &str = "55555555-5555-4555-8555-555555555555";

    fn document() -> Value {
        json!({
            "id": RELEASE,
            "release-group": {"id": GROUP},
            "media": [
                {"position": 2, "track-count": 2, "track-offset": 1,
                 "tracks": [{"id": TRACK2, "position": 2, "number": "2",
                             "recording": {"id": RECORDING, "title": "Second"}}]},
                {"position": 1, "track-count": 1, "track-offset": 0,
                 "tracks": [{"id": TRACK1, "position": 1, "number": "1",
                             "recording": {"id": RECORDING, "title": "First"}}]}
            ]
        })
    }

    fn parse(value: &Value) -> Option<ReleaseObservation> {
        parse_release_lookup(
            value,
            Uuid::parse_str(RELEASE).unwrap(),
            Uuid::parse_str(GROUP).unwrap(),
        )
    }

    #[test]
    fn retains_discs_partial_offsets_and_duplicate_recordings() {
        let observation = parse(&document()).unwrap();
        assert_eq!(observation.media[0].disc, 1);
        assert_eq!(observation.media[1].offset, 1);
        assert_eq!(observation.media[1].expected, 2);
        assert_eq!(observation.media[1].tracks[0].position, 2);
        assert_eq!(
            observation.media[0].tracks[0].recording_id,
            observation.media[1].tracks[0].recording_id
        );
    }

    #[test]
    fn rejects_wrong_provenance_and_invalid_or_inconsistent_pages() {
        let mut cases = Vec::new();
        let mut value = document();
        value["release-group"]["id"] = json!(RELEASE);
        cases.push(value);
        let mut value = document();
        value["id"] = json!(GROUP);
        cases.push(value);
        let mut value = document();
        value["media"][0]["track-offset"] = json!(0);
        cases.push(value);
        let mut value = document();
        value["media"][0]["track-count"] = json!(1);
        cases.push(value);
        let mut value = document();
        value["media"][0]["position"] = json!(1);
        cases.push(value);
        let mut value = document();
        value["media"][0]["tracks"][0]["id"] = json!(TRACK1);
        cases.push(value);
        let mut value = document();
        value["media"][0]["tracks"][0]["recording"]["id"] = json!("foreign:recording");
        cases.push(value);
        let mut value = document();
        value["media"][0]["tracks"] = json!([]);
        cases.push(value);
        for value in cases {
            assert!(parse(&value).is_none());
        }
    }

    #[tokio::test]
    #[ignore = "requires an isolated disposable PostgreSQL database"]
    async fn mirror_reader_is_bounded_and_uses_one_snapshot() {
        use sqlx::postgres::PgPoolOptions;

        let fixture = crate::real_schema_tests::IsolatedMirrorDatabase::create().await;
        let options = fixture.options.clone();
        let outcome = tokio::spawn(async move {
        let pool = PgPoolOptions::new()
            .max_connections(3)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::raw_sql(
            r#"
            CREATE SCHEMA musicbrainz;
            CREATE TABLE musicbrainz.replication_control
                (id int, current_schema_sequence int, current_replication_sequence int);
            CREATE TABLE musicbrainz.release_group (id int, gid uuid);
            CREATE TABLE musicbrainz.release (id int, gid uuid, release_group int);
            CREATE TABLE musicbrainz.medium
                (id int, gid uuid, release int, position int, track_count int);
            CREATE TABLE musicbrainz.recording (id int, gid uuid);
            CREATE TABLE musicbrainz.track
                (id int, gid uuid, medium int, recording int, position int, is_data_track bool);
            INSERT INTO musicbrainz.replication_control VALUES (1,31,42);
            INSERT INTO musicbrainz.release_group VALUES
                (1,'22222222-2222-4222-8222-222222222222');
            INSERT INTO musicbrainz.release VALUES
                (1,'11111111-1111-4111-8111-111111111111',1);
            INSERT INTO musicbrainz.medium VALUES
                (10,'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',1,1,3),
                (20,'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',1,2,1);
            INSERT INTO musicbrainz.recording VALUES
                (1,'33333333-3333-4333-8333-333333333333'),
                (2,'77777777-7777-4777-8777-777777777777');
            INSERT INTO musicbrainz.track VALUES
                (1,'44444444-4444-4444-8444-444444444444',10,1,0,false),
                (2,'55555555-5555-4555-8555-555555555555',10,1,1,false),
                (3,'66666666-6666-4666-8666-666666666666',10,2,2,true),
                (4,'88888888-8888-4888-8888-888888888888',20,1,1,false);
            CREATE TABLE musicbrainz.artist_credit (id int, name text);
            INSERT INTO musicbrainz.artist_credit VALUES (1,'Artist feat. Guest');
            ALTER TABLE musicbrainz.track ADD COLUMN name text DEFAULT 'Track title',
                ADD COLUMN number text DEFAULT 'A1', ADD COLUMN artist_credit int DEFAULT 1,
                ADD COLUMN length int;
            UPDATE musicbrainz.track SET length=181234 WHERE id=2;
            ALTER TABLE musicbrainz.release ADD COLUMN name text DEFAULT 'Release title',
                ADD COLUMN artist_credit int DEFAULT 1;
            ALTER TABLE musicbrainz.artist_credit ADD COLUMN artist_count smallint DEFAULT 1;
            CREATE TABLE musicbrainz.artist(id int,gid uuid);
            CREATE TABLE musicbrainz.artist_credit_name(artist_credit int,position smallint,artist int);
            INSERT INTO musicbrainz.artist VALUES (1,'99999999-9999-4999-8999-999999999999');
            INSERT INTO musicbrainz.artist_credit_name VALUES (1,0,1);
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();
        let release = Uuid::parse_str(RELEASE).unwrap();
        let group = Uuid::parse_str(GROUP).unwrap();
        let result = read_mirror_release(&pool, release, group)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.replication_sequence, 42);
        assert_eq!(result.title(), Some("Release title"));
        let artist = Uuid::parse_str("99999999-9999-4999-8999-999999999999").unwrap();
        assert_eq!(result.artist_identity(), &ArtistIdentity::Verified(artist));
        assert_eq!(result.media[0].tracks[0].artist_identity, ArtistIdentity::Verified(artist));
        sqlx::raw_sql(r#"
            INSERT INTO musicbrainz.artist VALUES (2,'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa');
            INSERT INTO musicbrainz.artist_credit_name VALUES (1,1,2);
            UPDATE musicbrainz.artist_credit SET artist_count=2 WHERE id=1;
        "#).execute(&pool).await.unwrap();
        let ambiguous = read_mirror_release(&pool, release, group).await.unwrap().unwrap();
        assert_eq!(ambiguous.artist_identity(), &ArtistIdentity::Ambiguous);
        assert_eq!(ambiguous.media[0].tracks[0].artist_identity, ArtistIdentity::Ambiguous);
        sqlx::raw_sql(r#"
            DELETE FROM musicbrainz.artist_credit_name;
            UPDATE musicbrainz.artist_credit SET artist_count=1 WHERE id=1;
        "#).execute(&pool).await.unwrap();
        let missing = read_mirror_release(&pool, release, group).await.unwrap().unwrap();
        assert_eq!(missing.artist_identity(), &ArtistIdentity::Missing);
        assert_eq!(missing.media[0].tracks[0].artist_identity, ArtistIdentity::Missing);
        sqlx::query("INSERT INTO musicbrainz.artist_credit_name VALUES (1,0,1)").execute(&pool).await.unwrap();
        assert_eq!(result.media.len(), 2);
        assert_eq!(result.media[0].tracks[0].position, 0);
        assert!(result.media[0].tracks[2].is_data_track);
        assert_eq!(result.media[0].tracks[1].title, "Track title");
        assert_eq!(result.media[0].tracks[1].artist_credit, "Artist feat. Guest");
        assert_eq!(result.media[0].tracks[1].number, "A1");
        assert_eq!(result.media[0].tracks[1].duration_ms, Some(181234));
        assert_eq!(result.media[0].tracks[0].duration_ms, None);
        assert_eq!(
            result.media[0].tracks[1].recording_id,
            result.media[1].tracks[0].recording_id
        );
        assert_ne!(
            result.media[0].tracks[1].track_id,
            result.media[1].tracks[0].track_id
        );
        assert!(read_mirror_release(&pool, release, Uuid::new_v4())
            .await
            .unwrap()
            .is_none());

        let mut snapshot = pool.begin().await.unwrap();
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *snapshot)
            .await
            .unwrap();
        sqlx::query("SELECT * FROM musicbrainz.replication_control")
            .fetch_all(&mut *snapshot)
            .await
            .unwrap();
        sqlx::raw_sql(
            r#"
            BEGIN;
            UPDATE musicbrainz.track SET recording=2 WHERE id=2;
            INSERT INTO musicbrainz.medium VALUES
                (30,'cccccccc-cccc-4ccc-8ccc-cccccccccccc',1,3,1);
            INSERT INTO musicbrainz.track (id,gid,medium,recording,position,is_data_track) VALUES
                (5,'99999999-9999-4999-8999-999999999999',30,1,1,false);
            COMMIT;
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            read_mirror_release_in_transaction(&mut snapshot, release, group)
                .await
                .unwrap()
                .unwrap(),
            result
        );
        snapshot.commit().await.unwrap();
        let updated = read_mirror_release(&pool, release, group)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.media.len(), 3);
        assert_ne!(
            updated.media[0].tracks[1].recording_id,
            result.media[0].tracks[1].recording_id
        );

        for (invalid, restore) in [
            (
                "UPDATE musicbrainz.medium SET track_count=4 WHERE id=10",
                "UPDATE musicbrainz.medium SET track_count=3 WHERE id=10",
            ),
            (
                "UPDATE musicbrainz.track SET position=3 WHERE id=3",
                "UPDATE musicbrainz.track SET position=2 WHERE id=3",
            ),
            (
                "UPDATE musicbrainz.track SET recording=999 WHERE id=3",
                "UPDATE musicbrainz.track SET recording=2 WHERE id=3",
            ),
            (
                "UPDATE musicbrainz.track SET gid='44444444-4444-4444-8444-444444444444' WHERE id=3",
                "UPDATE musicbrainz.track SET gid='66666666-6666-4666-8666-666666666666' WHERE id=3",
            ),
            (
                "UPDATE musicbrainz.track SET is_data_track=true WHERE id=1",
                "UPDATE musicbrainz.track SET is_data_track=false WHERE id=1",
            ),
            (
                "UPDATE musicbrainz.track SET name=repeat('x',2001) WHERE id=2",
                "UPDATE musicbrainz.track SET name='Track title' WHERE id=2",
            ),
            (
                "UPDATE musicbrainz.track SET number=repeat('x',129) WHERE id=2",
                "UPDATE musicbrainz.track SET number='A1' WHERE id=2",
            ),
            (
                "UPDATE musicbrainz.track SET artist_credit=999 WHERE id=2",
                "UPDATE musicbrainz.track SET artist_credit=1 WHERE id=2",
            ),
            (
                "UPDATE musicbrainz.artist_credit SET name=repeat('x',2001) WHERE id=1",
                "UPDATE musicbrainz.artist_credit SET name='Artist feat. Guest' WHERE id=1",
            ),
            (
                "UPDATE musicbrainz.track SET length=0 WHERE id=2",
                "UPDATE musicbrainz.track SET length=181234 WHERE id=2",
            ),
            (
                "UPDATE musicbrainz.medium SET position=4 WHERE id=20",
                "UPDATE musicbrainz.medium SET position=2 WHERE id=20",
            ),
            (
                "UPDATE musicbrainz.medium SET track_count=1001 WHERE id=10",
                "UPDATE musicbrainz.medium SET track_count=3 WHERE id=10",
            ),
            (
                "UPDATE musicbrainz.replication_control SET current_schema_sequence=30",
                "UPDATE musicbrainz.replication_control SET current_schema_sequence=31",
            ),
            (
                "UPDATE musicbrainz.replication_control SET current_replication_sequence=NULL",
                "UPDATE musicbrainz.replication_control SET current_replication_sequence=42",
            ),
        ] {
            sqlx::query(invalid).execute(&pool).await.unwrap();
            assert!(read_mirror_release(&pool, release, group)
                .await
                .unwrap()
                .is_none());
            sqlx::query(restore).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(
            r#"INSERT INTO musicbrainz.medium
               SELECT n,md5(n::text)::uuid,1,n,1 FROM generate_series(31,130) n"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(read_mirror_release(&pool, release, group)
            .await
            .unwrap()
            .is_none());
        sqlx::query("DELETE FROM musicbrainz.medium WHERE id>=31")
            .execute(&pool)
            .await
            .unwrap();
        let mut edit = pool.begin().await.unwrap();
        sqlx::query("UPDATE musicbrainz.track SET recording=1 WHERE id=2")
            .execute(&mut *edit)
            .await
            .unwrap();
        edit.rollback().await.unwrap();
        assert_eq!(
            read_mirror_release(&pool, release, group)
                .await
                .unwrap()
                .unwrap(),
            updated
        );
        pool.close().await;
        })
        .await;
        fixture.cleanup().await;
        outcome.unwrap();
    }
}
