-- Mint catalog database, fresh installs only. The runtime applies this in public.
-- Unqualified catalog objects also allow isolated-schema test fixtures.

CREATE TABLE activity (
    id bigint NOT NULL,
    occurred_at timestamp with time zone DEFAULT now() NOT NULL,
    role text NOT NULL,
    source text,
    action text NOT NULL,
    key text,
    detail text NOT NULL,
    amount integer DEFAULT 0 NOT NULL
);

CREATE SEQUENCE activity_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

ALTER SEQUENCE activity_id_seq OWNED BY activity.id;

CREATE TABLE album_tracklists (
    album_key text NOT NULL,
    expected integer,
    observed_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT album_tracklists_expected_check CHECK (((expected >= 0) AND (expected <= 10000)))
);

CREATE TABLE album_tracks (
    album_key text NOT NULL,
    song_key text NOT NULL,
    disc integer,
    "position" integer NOT NULL,
    observed_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT album_tracks_disc_check CHECK (((disc >= 1) AND (disc <= 100))),
    CONSTRAINT album_tracks_position_check CHECK ((("position" >= 1) AND ("position" <= 10000)))
);

CREATE TABLE canonical_artists (
    identity text NOT NULL,
    canonical_id text NOT NULL
);

CREATE TABLE canonical_songs (
    identity text NOT NULL,
    canonical_id text NOT NULL
);

CREATE TABLE catalog_budget (
    singleton boolean DEFAULT true NOT NULL,
    entities bigint DEFAULT 0 NOT NULL,
    CONSTRAINT catalog_budget_singleton_check CHECK (singleton)
);

CREATE TABLE catalog_rs_mirror_current (
    release_group_id uuid NOT NULL,
    generation uuid NOT NULL
);

CREATE TABLE catalog_rs_mirror_generations (
    generation uuid NOT NULL,
    release_group_id uuid NOT NULL,
    release_id uuid NOT NULL,
    album_revision bigint NOT NULL,
    job_key text NOT NULL,
    replication_sequence integer NOT NULL,
    media_count integer NOT NULL,
    track_count integer NOT NULL,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    snapshot_version integer DEFAULT 1 NOT NULL,
    release_title text,
    release_artist_id uuid,
    release_artist_identity_status text DEFAULT 'missing'::text CONSTRAINT catalog_rs_mirror_generatio_release_artist_identity_st_not_null NOT NULL,
    CONSTRAINT catalog_rs_mirror_generation_release_artist_identity_stat_check CHECK ((release_artist_identity_status = ANY (ARRAY['missing'::text, 'ambiguous'::text, 'verified'::text]))),
    CONSTRAINT catalog_rs_mirror_generations_album_revision_check CHECK ((album_revision > 0)),
    CONSTRAINT catalog_rs_mirror_generations_check CHECK (((release_artist_identity_status = 'verified'::text) = (release_artist_id IS NOT NULL))),
    CONSTRAINT catalog_rs_mirror_generations_job_key_check CHECK (((length(job_key) >= 1) AND (length(job_key) <= 512))),
    CONSTRAINT catalog_rs_mirror_generations_media_count_check CHECK (((media_count >= 1) AND (media_count <= 100))),
    CONSTRAINT catalog_rs_mirror_generations_release_artist_id_check CHECK (((release_artist_id IS NULL) OR (release_artist_id <> '00000000-0000-0000-0000-000000000000'::uuid))),
    CONSTRAINT catalog_rs_mirror_generations_release_title_check CHECK ((octet_length(release_title) <= 2000)),
    CONSTRAINT catalog_rs_mirror_generations_replication_sequence_check CHECK ((replication_sequence >= 0)),
    CONSTRAINT catalog_rs_mirror_generations_snapshot_version_check CHECK ((snapshot_version = ANY (ARRAY[1, 2]))),
    CONSTRAINT catalog_rs_mirror_generations_track_count_check CHECK (((track_count >= 1) AND (track_count <= 1000)))
);

CREATE TABLE catalog_rs_mirror_media (
    generation uuid NOT NULL,
    "position" integer NOT NULL,
    medium_id uuid NOT NULL,
    track_count integer NOT NULL,
    CONSTRAINT catalog_rs_mirror_media_position_check CHECK ((("position" >= 1) AND ("position" <= 100))),
    CONSTRAINT catalog_rs_mirror_media_track_count_check CHECK (((track_count >= 1) AND (track_count <= 1000)))
);

CREATE TABLE catalog_rs_mirror_occurrences (
    generation uuid NOT NULL,
    disc integer NOT NULL,
    "position" integer NOT NULL,
    track_id uuid NOT NULL,
    recording_id uuid NOT NULL,
    is_data_track boolean NOT NULL,
    title text,
    artist_credit text,
    number text,
    duration_ms integer,
    track_artist_id uuid,
    track_artist_identity_status text DEFAULT 'missing'::text CONSTRAINT catalog_rs_mirror_occurrenc_track_artist_identity_stat_not_null NOT NULL,
    CONSTRAINT catalog_rs_mirror_occurrence_track_artist_identity_status_check CHECK ((track_artist_identity_status = ANY (ARRAY['missing'::text, 'ambiguous'::text, 'verified'::text]))),
    CONSTRAINT catalog_rs_mirror_occurrences_artist_credit_check CHECK ((octet_length(artist_credit) <= 2000)),
    CONSTRAINT catalog_rs_mirror_occurrences_check CHECK ((("position" <> 0) OR (NOT is_data_track))),
    CONSTRAINT catalog_rs_mirror_occurrences_check1 CHECK (((track_artist_identity_status = 'verified'::text) = (track_artist_id IS NOT NULL))),
    CONSTRAINT catalog_rs_mirror_occurrences_duration_ms_check CHECK ((duration_ms > 0)),
    CONSTRAINT catalog_rs_mirror_occurrences_number_check CHECK ((octet_length(number) <= 128)),
    CONSTRAINT catalog_rs_mirror_occurrences_position_check CHECK ((("position" >= 0) AND ("position" <= 1000))),
    CONSTRAINT catalog_rs_mirror_occurrences_title_check CHECK ((octet_length(title) <= 2000)),
    CONSTRAINT catalog_rs_mirror_occurrences_track_artist_id_check CHECK (((track_artist_id IS NULL) OR (track_artist_id <> '00000000-0000-0000-0000-000000000000'::uuid)))
);

CREATE TABLE catalog_rs_tracklist_selection (
    release_group_id uuid NOT NULL,
    release_id uuid NOT NULL,
    album_revision bigint NOT NULL,
    retry_pending boolean DEFAULT false NOT NULL,
    retry_attempts integer DEFAULT 0 NOT NULL,
    selected_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT catalog_rs_tracklist_selection_album_revision_check CHECK ((album_revision > 0)),
    CONSTRAINT catalog_rs_tracklist_selection_retry_attempts_check CHECK (((retry_attempts >= 0) AND (retry_attempts <= 12)))
);

CREATE TABLE chart_signals (
    chart text NOT NULL,
    key text NOT NULL,
    rank integer,
    weight double precision NOT NULL,
    observed_at timestamp with time zone DEFAULT now() NOT NULL,
    signal_kind text DEFAULT 'rank'::text NOT NULL,
    raw_value bigint,
    CONSTRAINT chart_signals_rank_check CHECK (((rank >= 1) AND (rank <= 100)))
);

CREATE TABLE edges (
    source text NOT NULL,
    target text NOT NULL,
    relation text NOT NULL,
    CONSTRAINT edges_relation_check CHECK ((relation = ANY (ARRAY['artist'::text, 'album'::text])))
);

CREATE SEQUENCE entity_revision
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

CREATE TABLE entities (
    key text NOT NULL,
    source text NOT NULL,
    origin text NOT NULL,
    quality integer NOT NULL,
    country text NOT NULL,
    kind text NOT NULL,
    provider_id text NOT NULL,
    title text NOT NULL,
    artist text NOT NULL,
    album text NOT NULL,
    genres text[] NOT NULL,
    url text NOT NULL,
    document text NOT NULL,
    search tsvector GENERATED ALWAYS AS (to_tsvector('simple'::regconfig, document)) STORED,
    revision bigint DEFAULT nextval('entity_revision'::regclass) NOT NULL,
    indexed_revision bigint,
    popularity double precision DEFAULT 0 NOT NULL,
    observed_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    artist_identity text GENERATED ALWAYS AS (
CASE
    WHEN (kind = 'artist'::text) THEN ((
    CASE
        WHEN (source = 'youtube'::text) THEN 'ytmusic'::text
        ELSE source
    END || ':artist:'::text) || provider_id)
    ELSE NULL::text
END) STORED,
    song_identity text GENERATED ALWAYS AS (
CASE
    WHEN (kind = 'song'::text) THEN ((
    CASE
        WHEN (source = 'youtube'::text) THEN 'ytmusic'::text
        ELSE source
    END || ':song:'::text) || provider_id)
    ELSE NULL::text
END) STORED,
    CONSTRAINT entities_kind_check CHECK ((kind = ANY (ARRAY['artist'::text, 'album'::text, 'song'::text]))),
    CONSTRAINT entities_origin_check CHECK ((origin = ANY (ARRAY['apple'::text, 'musicbrainz'::text, 'listenbrainz'::text, 'youtube'::text, 'ytmusic'::text, 'spotify'::text, 'deezer'::text, 'audius'::text, 'archive'::text, 'wikidata'::text, 'soundcloud'::text, 'openverse'::text, 'discogs'::text, 'openwhyd'::text, 'omdb'::text]))),
    CONSTRAINT entities_quality_check CHECK ((quality = ANY (ARRAY[0, 1]))),
    CONSTRAINT entities_source_check CHECK ((source = ANY (ARRAY['apple'::text, 'musicbrainz'::text, 'youtube'::text, 'ytmusic'::text, 'spotify'::text, 'deezer'::text, 'audius'::text, 'archive'::text, 'wikidata'::text, 'soundcloud'::text, 'openverse'::text, 'discogs'::text, 'omdb'::text])))
);

CREATE TABLE entity_annotations (
    key text NOT NULL,
    metadata jsonb NOT NULL
);

CREATE TABLE entity_links (
    key text NOT NULL,
    provider text NOT NULL,
    kind text NOT NULL,
    identifier text NOT NULL,
    url text NOT NULL,
    observed_at timestamp with time zone DEFAULT now() NOT NULL,
    canonical_status text DEFAULT 'unreviewed'::text NOT NULL,
    CONSTRAINT entity_links_canonical_status_check CHECK ((canonical_status = ANY (ARRAY['unreviewed'::text, 'accepted'::text, 'conflict'::text, 'excluded'::text])))
);

CREATE TABLE host_budgets (
    host text NOT NULL,
    next_at timestamp with time zone DEFAULT '-infinity'::timestamp with time zone NOT NULL,
    crawl_sequence bigint DEFAULT 0 NOT NULL
);

CREATE TABLE jobs (
    key text NOT NULL,
    task text NOT NULL,
    entity_key text,
    country text NOT NULL,
    kind text NOT NULL,
    provider_id text NOT NULL,
    page integer DEFAULT 0 NOT NULL,
    priority double precision DEFAULT 0 NOT NULL,
    due_at timestamp with time zone DEFAULT now() NOT NULL,
    ready boolean DEFAULT true NOT NULL,
    lease_token uuid,
    lease_until timestamp with time zone DEFAULT '-infinity'::timestamp with time zone NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    dead boolean DEFAULT false NOT NULL,
    last_error text,
    source text DEFAULT 'apple'::text NOT NULL,
    host text DEFAULT ''::text NOT NULL,
    demand_priority double precision DEFAULT 0 NOT NULL,
    CONSTRAINT jobs_page_check CHECK (((page >= 0) AND (page <= 100000))),
    CONSTRAINT jobs_task_check CHECK ((task = ANY (ARRAY['chart'::text, 'lookup'::text, 'lb-chart'::text, 'mb-lookup'::text, 'mb-albums'::text, 'mb-songs'::text, 'mb-releases'::text, 'mb-release'::text, 'yt-feed'::text, 'yt-video'::text, 'ytm-chart'::text, 'ytm-artist'::text, 'ytm-album'::text, 'ytm-song'::text, 'ytm-playlist'::text, 'spotify-lookup'::text, 'deezer-chart'::text, 'deezer-lookup'::text, 'deezer-albums'::text, 'deezer-tracks'::text, 'audius-chart'::text, 'audius-lookup'::text, 'audius-tracks'::text, 'archive-chart'::text, 'archive-lookup'::text, 'wikidata-lookup'::text, 'soundcloud-lookup'::text, 'openverse-chart'::text, 'openverse-lookup'::text, 'discogs-lookup'::text, 'discogs-albums'::text, 'openwhyd-chart'::text, 'ytm-search'::text, 'ytm-related'::text, 'apple-search'::text, 'mb-search'::text])))
);

CREATE TABLE priority_artists (
    entity_key text NOT NULL,
    provenance text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE source_controls (
    source text NOT NULL,
    paused boolean DEFAULT false NOT NULL,
    changed_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE source_metrics (
    source text NOT NULL,
    entities bigint DEFAULT 0 NOT NULL,
    indexed bigint DEFAULT 0 NOT NULL
);

CREATE TABLE vector_outbox (
    key text NOT NULL,
    revision bigint NOT NULL,
    due_at timestamp with time zone DEFAULT now() NOT NULL,
    lease_token uuid,
    lease_until timestamp with time zone DEFAULT '-infinity'::timestamp with time zone NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    dead boolean DEFAULT false NOT NULL,
    last_error text
);

CREATE TABLE workers (
    id uuid NOT NULL,
    role text NOT NULL,
    state text NOT NULL,
    job_key text,
    seen_at timestamp with time zone DEFAULT now() NOT NULL
);

ALTER TABLE ONLY activity ALTER COLUMN id SET DEFAULT nextval('activity_id_seq'::regclass);

ALTER TABLE ONLY activity
    ADD CONSTRAINT activity_pkey PRIMARY KEY (id);

ALTER TABLE ONLY album_tracklists
    ADD CONSTRAINT album_tracklists_pkey PRIMARY KEY (album_key);

ALTER TABLE ONLY album_tracks
    ADD CONSTRAINT album_tracks_pkey PRIMARY KEY (album_key, song_key);

ALTER TABLE ONLY canonical_artists
    ADD CONSTRAINT canonical_artists_pkey PRIMARY KEY (identity);

ALTER TABLE ONLY canonical_songs
    ADD CONSTRAINT canonical_songs_pkey PRIMARY KEY (identity);

ALTER TABLE ONLY catalog_budget
    ADD CONSTRAINT catalog_budget_pkey PRIMARY KEY (singleton);

ALTER TABLE ONLY catalog_rs_mirror_current
    ADD CONSTRAINT catalog_rs_mirror_current_pkey PRIMARY KEY (release_group_id);

ALTER TABLE ONLY catalog_rs_mirror_generations
    ADD CONSTRAINT catalog_rs_mirror_generations_generation_release_group_id_key UNIQUE (generation, release_group_id);

ALTER TABLE ONLY catalog_rs_mirror_generations
    ADD CONSTRAINT catalog_rs_mirror_generations_pkey PRIMARY KEY (generation);

ALTER TABLE ONLY catalog_rs_mirror_media
    ADD CONSTRAINT catalog_rs_mirror_media_generation_medium_id_key UNIQUE (generation, medium_id);

ALTER TABLE ONLY catalog_rs_mirror_media
    ADD CONSTRAINT catalog_rs_mirror_media_pkey PRIMARY KEY (generation, "position");

ALTER TABLE ONLY catalog_rs_mirror_occurrences
    ADD CONSTRAINT catalog_rs_mirror_occurrences_generation_track_id_key UNIQUE (generation, track_id);

ALTER TABLE ONLY catalog_rs_mirror_occurrences
    ADD CONSTRAINT catalog_rs_mirror_occurrences_pkey PRIMARY KEY (generation, disc, "position");

ALTER TABLE ONLY catalog_rs_tracklist_selection
    ADD CONSTRAINT catalog_rs_tracklist_selection_pkey PRIMARY KEY (release_group_id);

ALTER TABLE ONLY chart_signals
    ADD CONSTRAINT chart_signals_pkey PRIMARY KEY (chart, key);

ALTER TABLE ONLY edges
    ADD CONSTRAINT edges_pkey PRIMARY KEY (source, target);

ALTER TABLE ONLY entities
    ADD CONSTRAINT entities_pkey PRIMARY KEY (key);

ALTER TABLE ONLY entity_annotations
    ADD CONSTRAINT entity_annotations_pkey PRIMARY KEY (key);

ALTER TABLE ONLY entity_links
    ADD CONSTRAINT entity_links_pkey PRIMARY KEY (key, provider, kind, identifier);

ALTER TABLE ONLY host_budgets
    ADD CONSTRAINT host_budgets_pkey PRIMARY KEY (host);

ALTER TABLE ONLY jobs
    ADD CONSTRAINT jobs_pkey PRIMARY KEY (key);

ALTER TABLE ONLY priority_artists
    ADD CONSTRAINT priority_artists_pkey PRIMARY KEY (entity_key, provenance);

ALTER TABLE ONLY source_controls
    ADD CONSTRAINT source_controls_pkey PRIMARY KEY (source);

ALTER TABLE ONLY source_metrics
    ADD CONSTRAINT source_metrics_pkey PRIMARY KEY (source);

ALTER TABLE ONLY vector_outbox
    ADD CONSTRAINT vector_outbox_pkey PRIMARY KEY (key);

ALTER TABLE ONLY workers
    ADD CONSTRAINT workers_pkey PRIMARY KEY (id);

CREATE INDEX album_tracks_song ON album_tracks USING btree (song_key);

CREATE INDEX canonical_artists_group ON canonical_artists USING btree (canonical_id);

CREATE INDEX canonical_songs_group ON canonical_songs USING btree (canonical_id);

CREATE INDEX edges_target ON edges USING btree (target, source);

CREATE INDEX entities_artist_identity ON entities USING btree (artist_identity) WHERE (artist_identity IS NOT NULL);

CREATE INDEX entities_popularity ON entities USING btree (popularity DESC, key);

CREATE INDEX entities_recording_provider ON entities USING btree (source, provider_id, key) WHERE (kind = 'song'::text);

CREATE INDEX entities_revision ON entities USING btree (revision);

CREATE INDEX entities_scope ON entities USING btree (country, kind);

CREATE INDEX entities_search ON entities USING gin (search);

CREATE INDEX entities_song_identity ON entities USING btree (song_identity) WHERE (song_identity IS NOT NULL);

CREATE INDEX entities_updated ON entities USING btree (updated_at DESC, key);

CREATE INDEX entity_links_recording_lookup ON entity_links USING btree (provider, kind, identifier, key) WHERE ((kind = 'song'::text) AND (canonical_status <> ALL (ARRAY['excluded'::text, 'conflict'::text])));

CREATE INDEX jobs_apple_batch ON jobs USING btree (country, kind, priority DESC, due_at, key) WHERE ((source = 'apple'::text) AND (task = 'lookup'::text) AND (NOT dead) AND ready AND (attempts = 0));

CREATE INDEX jobs_due ON jobs USING btree (due_at, key) WHERE ((NOT dead) AND (NOT ready));

CREATE INDEX jobs_entity ON jobs USING btree (entity_key);

CREATE INDEX jobs_host ON jobs USING btree (host);

CREATE INDEX jobs_host_due ON jobs USING btree (host, due_at, key) WHERE ((NOT dead) AND ready);

CREATE INDEX jobs_host_priority ON jobs USING btree (host, priority DESC, due_at, key) WHERE ((NOT dead) AND ready);

CREATE INDEX jobs_mb_releases_pending ON jobs USING btree (due_at) WHERE ((task = 'mb-releases'::text) AND (NOT dead));

CREATE INDEX jobs_priority ON jobs USING btree (priority DESC, due_at, key) WHERE ((NOT dead) AND ready);

CREATE INDEX jobs_ready_due ON jobs USING btree (due_at, key) WHERE ((NOT dead) AND ready);

CREATE INDEX jobs_source ON jobs USING btree (source);

CREATE INDEX outbox_due ON vector_outbox USING btree (due_at, key) WHERE (NOT dead);

CREATE INDEX signals_key ON chart_signals USING btree (key);

ALTER TABLE ONLY catalog_rs_mirror_current
    ADD CONSTRAINT catalog_rs_mirror_current_generation_release_group_id_fkey FOREIGN KEY (generation, release_group_id) REFERENCES catalog_rs_mirror_generations(generation, release_group_id);

ALTER TABLE ONLY catalog_rs_mirror_media
    ADD CONSTRAINT catalog_rs_mirror_media_generation_fkey FOREIGN KEY (generation) REFERENCES catalog_rs_mirror_generations(generation);

ALTER TABLE ONLY catalog_rs_mirror_occurrences
    ADD CONSTRAINT catalog_rs_mirror_occurrences_generation_disc_fkey FOREIGN KEY (generation, disc) REFERENCES catalog_rs_mirror_media(generation, "position");

ALTER TABLE ONLY chart_signals
    ADD CONSTRAINT chart_signals_key_fkey FOREIGN KEY (key) REFERENCES entities(key) ON DELETE CASCADE;

ALTER TABLE ONLY edges
    ADD CONSTRAINT edges_source_fkey FOREIGN KEY (source) REFERENCES entities(key) ON DELETE CASCADE;

ALTER TABLE ONLY entity_annotations
    ADD CONSTRAINT entity_annotations_key_fkey FOREIGN KEY (key) REFERENCES entities(key) ON DELETE CASCADE;

ALTER TABLE ONLY entity_links
    ADD CONSTRAINT entity_links_key_fkey FOREIGN KEY (key) REFERENCES entities(key) ON DELETE CASCADE;

ALTER TABLE ONLY vector_outbox
    ADD CONSTRAINT vector_outbox_key_fkey FOREIGN KEY (key) REFERENCES entities(key) ON DELETE CASCADE;

INSERT INTO catalog_budget(singleton) VALUES (true);
INSERT INTO host_budgets(host) VALUES ('musicbrainz.org');
INSERT INTO source_controls(source) VALUES
    ('apple'), ('musicbrainz'), ('listenbrainz'), ('youtube'), ('ytmusic'), ('spotify'),
    ('deezer'), ('audius'), ('archive'), ('wikidata'), ('soundcloud'), ('openverse'),
    ('discogs'), ('openwhyd'), ('omdb');
