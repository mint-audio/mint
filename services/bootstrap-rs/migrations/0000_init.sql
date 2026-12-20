-- Mint primary database, fresh installs only. Applied transactionally by mint-bootstrap.
-- Squashed from the final PostgreSQL schema after removing retired application objects.

CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;

CREATE TYPE public.role AS ENUM (
    'user',
    'admin'
);

CREATE TYPE public.search_request_enrichment_status AS ENUM (
    'queued',
    'running',
    'complete',
    'not_found',
    'ambiguous',
    'failed'
);

CREATE TYPE public.search_request_status AS ENUM (
    'active',
    'closed',
    'cancelled'
);

CREATE TYPE public.source AS ENUM (
    'lidarr',
    'cobalt',
    'upload'
);

CREATE TYPE public.stage AS ENUM (
    'queued',
    'matching',
    'searching',
    'downloading',
    'importing',
    'tagging',
    'scanning',
    'analyzing',
    'ready',
    'failed'
);

CREATE TYPE public.user_status AS ENUM (
    'pending',
    'active',
    'denied',
    'disabled'
);

CREATE TYPE public.worker_status AS ENUM (
    'pending',
    'active',
    'disabled'
);

CREATE FUNCTION public.mint_search_request_revision() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
  NEW.enrichment_revision := OLD.enrichment_revision + 1;
  RETURN NEW;
END;
$$;

CREATE FUNCTION public.mint_search_text(value text) RETURNS text
    LANGUAGE sql IMMUTABLE PARALLEL SAFE
    AS $$
  SELECT trim(regexp_replace(regexp_replace(lower(normalize(coalesce(value, ''), NFKD)), U&'[\0300-\036f]', '', 'g'), '[^[:alnum:]]+', ' ', 'g'))
$$;

CREATE TABLE public.acquisition_jobs (
    track_id uuid NOT NULL,
    requested_by uuid NOT NULL,
    state text DEFAULT 'queued'::text NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    lease_token uuid,
    lease_expires_at timestamp with time zone,
    next_attempt_at timestamp with time zone DEFAULT now() NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    source_snapshot jsonb,
    background boolean DEFAULT false NOT NULL,
    CONSTRAINT acquisition_jobs_attempts_check CHECK (((attempts >= 0) AND (attempts <= 1000))),
    CONSTRAINT acquisition_jobs_lease_check CHECK ((((state = 'running'::text) AND (lease_token IS NOT NULL) AND (lease_expires_at IS NOT NULL)) OR ((state <> 'running'::text) AND (lease_token IS NULL) AND (lease_expires_at IS NULL)))),
    CONSTRAINT acquisition_jobs_state_check CHECK ((state = ANY (ARRAY['queued'::text, 'running'::text, 'complete'::text, 'failed'::text, 'cancelled'::text]))),
    CONSTRAINT acquisition_source_snapshot_check CHECK (((source_snapshot IS NULL) OR ((jsonb_typeof(source_snapshot) = 'object'::text) AND (octet_length((source_snapshot)::text) <= 8192))))
);

CREATE TABLE public.acquisition_requests (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    track_id uuid NOT NULL,
    generation text NOT NULL,
    release_group_id uuid NOT NULL,
    release_id uuid NOT NULL,
    medium_id uuid NOT NULL,
    occurrence_id uuid NOT NULL,
    recording_id uuid NOT NULL,
    artist_id uuid NOT NULL,
    occurrence_offset integer NOT NULL,
    duration_ms integer NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT acquisition_requests_duration_check CHECK (((duration_ms >= 500) AND (duration_ms <= 7200000))),
    CONSTRAINT acquisition_requests_generation_check CHECK ((generation ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT acquisition_requests_offset_check CHECK (((occurrence_offset >= 0) AND (occurrence_offset <= 999)))
);

CREATE TABLE public.analysis_backfills (
    id text DEFAULT 'global'::text NOT NULL,
    mode text NOT NULL,
    status text NOT NULL,
    cursor uuid,
    upper_bound uuid,
    total integer DEFAULT 0 NOT NULL,
    scanned integer DEFAULT 0 NOT NULL,
    queued integer DEFAULT 0 NOT NULL,
    requested_by uuid,
    started_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.analysis_settings (
    id text DEFAULT 'global'::text NOT NULL,
    controls jsonb NOT NULL,
    updated_by uuid,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT analysis_settings_id_check CHECK ((id = 'global'::text))
);

CREATE TABLE public.analysis_workers (
    id text NOT NULL,
    mode text NOT NULL,
    seen_at timestamp with time zone DEFAULT now() NOT NULL,
    error text,
    completed_count integer DEFAULT 0 NOT NULL,
    failed_count integer DEFAULT 0 NOT NULL,
    avg_duration_ms integer DEFAULT 0 NOT NULL,
    active_track_id uuid,
    engine_version text DEFAULT 'mint-dsp-v2'::text NOT NULL,
    capabilities jsonb DEFAULT '[]'::jsonb NOT NULL,
    last_error text,
    CONSTRAINT analysis_workers_mode_check CHECK ((mode = ANY (ARRAY['local'::text, 'remote'::text, 'coordinator'::text])))
);

CREATE TABLE public.artist_metadata (
    artist_name text NOT NULL,
    musicbrainz_artist_id text,
    status text DEFAULT 'queued'::text NOT NULL,
    profile jsonb,
    attempts integer DEFAULT 0 NOT NULL,
    last_error text,
    next_attempt_at timestamp with time zone,
    fetched_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.connected_devices (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    auth_session_id text,
    token_hash text NOT NULL,
    name text NOT NULL,
    state jsonb NOT NULL,
    sequence integer DEFAULT 0 NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    revoked_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    kind text DEFAULT 'web'::text NOT NULL,
    installation_id uuid,
    last_connected_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.device_commands (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    device_id uuid NOT NULL,
    actor_id uuid NOT NULL,
    actor_session_id text NOT NULL,
    sequence integer NOT NULL,
    command jsonb NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    error text,
    expires_at timestamp with time zone NOT NULL,
    delivered_at timestamp with time zone,
    acknowledged_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    source_device_id uuid,
    CONSTRAINT device_commands_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'delivered'::text, 'succeeded'::text, 'failed'::text, 'expired'::text])))
);

CREATE TABLE public.djx_settings (
    key text NOT NULL,
    value text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.growth_albums (
    album_id text NOT NULL,
    title text,
    artist text,
    queued integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.growth_artists (
    artist_id text NOT NULL,
    name text NOT NULL,
    tier text NOT NULL,
    discovered_from text,
    user_id uuid NOT NULL,
    albums_done integer DEFAULT 0 NOT NULL,
    last_checked timestamp with time zone,
    completed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.issue_reports (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    category text NOT NULL,
    message text NOT NULL,
    context text,
    status text DEFAULT 'open'::text NOT NULL,
    resolved_at timestamp with time zone,
    resolved_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT issue_reports_category_check CHECK ((category = ANY (ARRAY['playback'::text, 'lyrics'::text, 'music-info'::text, 'app'::text, 'other'::text]))),
    CONSTRAINT issue_reports_check CHECK (((status = 'resolved'::text) = (resolved_at IS NOT NULL))),
    CONSTRAINT issue_reports_context_check CHECK (((char_length(context) >= 1) AND (char_length(context) <= 300))),
    CONSTRAINT issue_reports_message_check CHECK (((char_length(message) >= 1) AND (char_length(message) <= 2000))),
    CONSTRAINT issue_reports_status_check CHECK ((status = ANY (ARRAY['open'::text, 'resolved'::text])))
);

CREATE TABLE public.lyric_matches (
    user_id uuid NOT NULL,
    track_id uuid NOT NULL,
    lyrics jsonb,
    offset_ms integer DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT lyric_offset_bounds CHECK (((offset_ms >= '-30000'::integer) AND (offset_ms <= 30000)))
);

CREATE TABLE public.music_collections (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_id uuid NOT NULL,
    title text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    artwork_url text,
    rules jsonb,
    revision integer DEFAULT 1 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.music_entries (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    collection_id uuid NOT NULL,
    track_id uuid NOT NULL,
    "position" integer NOT NULL
);

CREATE TABLE public.music_exclusions (
    user_id uuid NOT NULL,
    track_id uuid NOT NULL
);

CREATE TABLE public.music_folders (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    title text NOT NULL
);

CREATE TABLE public.music_followed_artists (
    user_id uuid NOT NULL,
    artist_id text NOT NULL,
    name text NOT NULL,
    thumbnail_url text,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.music_history (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    track_id uuid NOT NULL,
    listened_ms integer NOT NULL,
    completed boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.music_likes (
    user_id uuid NOT NULL,
    track_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.music_members (
    collection_id uuid NOT NULL,
    user_id uuid NOT NULL,
    accepted boolean DEFAULT false NOT NULL
);

CREATE TABLE public.music_organization (
    collection_id uuid NOT NULL,
    user_id uuid NOT NULL,
    folder_id uuid,
    pinned boolean DEFAULT false NOT NULL
);

CREATE TABLE public.music_preferences (
    user_id uuid NOT NULL,
    private_session boolean DEFAULT false NOT NULL,
    history_after timestamp with time zone
);

CREATE TABLE public.music_saved_albums (
    user_id uuid NOT NULL,
    album_id text NOT NULL,
    title text NOT NULL,
    artist text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    artwork_url text
);

CREATE TABLE public.party_sessions (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    host_id uuid NOT NULL,
    device_id uuid NOT NULL,
    name text NOT NULL,
    queue jsonb DEFAULT '[]'::jsonb NOT NULL,
    revision integer DEFAULT 0 NOT NULL,
    applied_revision integer,
    guests_can_edit boolean DEFAULT false NOT NULL,
    invite_hash text,
    invite_expires_at timestamp with time zone,
    expires_at timestamp with time zone NOT NULL,
    closed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.playback_queue_entries (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    queue_id uuid NOT NULL,
    track_id uuid NOT NULL,
    "position" integer NOT NULL,
    original_position integer NOT NULL,
    source_occurrence_id uuid
);

CREATE TABLE public.playback_queues (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    revision integer DEFAULT 1 NOT NULL,
    shuffled boolean DEFAULT false NOT NULL,
    total integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone DEFAULT (now() + '7 days'::interval) NOT NULL
);

CREATE TABLE public.playlist_tracks (
    playlist_id uuid NOT NULL,
    track_id uuid NOT NULL,
    "position" integer NOT NULL
);

CREATE TABLE public.playlists (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    title text NOT NULL,
    description text,
    artwork_url text,
    item_count integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.search_requests (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    query text NOT NULL,
    normalized_query text NOT NULL,
    status public.search_request_status DEFAULT 'active'::public.search_request_status NOT NULL,
    enrichment_status public.search_request_enrichment_status DEFAULT 'queued'::public.search_request_enrichment_status NOT NULL,
    musicbrainz_recording_id text,
    track_id uuid,
    closed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    enrichment_revision bigint DEFAULT 0 NOT NULL,
    CONSTRAINT search_requests_closed_at_status_check CHECK ((((status = 'active'::public.search_request_status) AND (closed_at IS NULL)) OR ((status <> 'active'::public.search_request_status) AND (closed_at IS NOT NULL))))
);

CREATE TABLE public.sessions (
    id text NOT NULL,
    user_id uuid NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    user_agent text,
    ip text,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.spotify_import_items (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    import_id uuid NOT NULL,
    source_id uuid NOT NULL,
    "position" integer NOT NULL,
    kind text NOT NULL,
    title text NOT NULL,
    artists jsonb NOT NULL,
    album text,
    duration_ms integer,
    isrc text,
    status text DEFAULT 'pending'::text NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    next_attempt_at timestamp with time zone DEFAULT now() NOT NULL,
    first_attempt_at timestamp with time zone,
    reason text,
    track_id uuid,
    user_youtube_video_id text,
    claimed_until timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    user_track_id uuid,
    album_tracks jsonb,
    CONSTRAINT spotify_import_items_kind_check CHECK ((kind = ANY (ARRAY['song'::text, 'album'::text]))),
    CONSTRAINT spotify_import_items_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'imported'::text, 'failed'::text])))
);

CREATE TABLE public.spotify_import_oauth (
    hash text NOT NULL,
    user_id uuid NOT NULL,
    import_id uuid NOT NULL,
    verifier_enc text NOT NULL,
    expires_at timestamp with time zone NOT NULL
);

CREATE TABLE public.spotify_import_offers (
    user_id uuid NOT NULL,
    offered_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.spotify_import_sources (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    import_id uuid NOT NULL,
    kind text NOT NULL,
    provider_id text NOT NULL,
    title text NOT NULL,
    owner text,
    total integer DEFAULT 0 NOT NULL,
    selected boolean DEFAULT false NOT NULL,
    collection_id uuid,
    state text DEFAULT 'ready'::text NOT NULL,
    error text,
    CONSTRAINT spotify_import_sources_kind_check CHECK ((kind = ANY (ARRAY['liked'::text, 'album'::text, 'playlist'::text])))
);

CREATE TABLE public.spotify_imports (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    status text NOT NULL,
    access_token_enc text,
    error text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    confirmed_at timestamp with time zone,
    error_kind text,
    reader_claimed_until timestamp with time zone,
    CONSTRAINT spotify_imports_status_check CHECK ((status = ANY (ARRAY['authorizing'::text, 'scanning'::text, 'ready'::text, 'running'::text, 'done'::text, 'failed'::text, 'cancelled'::text])))
);

CREATE TABLE public.spotify_settings (
    id text DEFAULT 'global'::text NOT NULL,
    client_id text NOT NULL,
    client_secret_enc text NOT NULL,
    updated_by uuid,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.track_analysis (
    track_id uuid NOT NULL,
    version integer DEFAULT 2 NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    result jsonb,
    error text,
    lease_id uuid,
    lease_expires_at timestamp with time zone,
    requested_by uuid,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT track_analysis_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'running'::text, 'complete'::text, 'failed'::text, 'cancelled'::text])))
);

CREATE TABLE public.track_events (
    id bigint NOT NULL,
    track_id uuid NOT NULL,
    stage public.stage NOT NULL,
    message text,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

ALTER TABLE public.track_events ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME public.track_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

CREATE TABLE public.tracks (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    youtube_video_id text,
    title text NOT NULL,
    artist text NOT NULL,
    album text,
    year integer,
    duration_sec integer,
    mb_recording_id text,
    mb_release_group_id text,
    mb_artist_id text,
    source public.source,
    file_path text,
    bytes bigint,
    codec text,
    stage public.stage DEFAULT 'queued'::public.stage NOT NULL,
    progress real DEFAULT 0 NOT NULL,
    detail text,
    error text,
    attempts integer DEFAULT 0 NOT NULL,
    ready_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    worker_id uuid,
    remote_at timestamp with time zone,
    lease_id text,
    lease_worker_id uuid,
    lease_expires_at timestamp with time zone,
    remote_failures integer DEFAULT 0 NOT NULL,
    artwork_url text,
    existing_library_key text,
    existing_file_path text,
    existing_codec text,
    existing_duration_sec integer,
    library_match_key text,
    source_choices jsonb,
    blocked_video_ids text[] DEFAULT '{}'::text[] NOT NULL,
    catalog_song_key text
);

CREATE TABLE public.user_tracks (
    user_id uuid NOT NULL,
    track_id uuid NOT NULL,
    liked_at timestamp with time zone DEFAULT now() NOT NULL,
    origin text DEFAULT 'youtube'::text NOT NULL
);

CREATE TABLE public.users (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    email text NOT NULL,
    name text NOT NULL,
    password_hash text NOT NULL,
    role public.role DEFAULT 'user'::public.role NOT NULL,
    status public.user_status DEFAULT 'pending'::public.user_status NOT NULL,
    request_note text,
    approved_at timestamp with time zone,
    approved_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.volunteer_settings (
    id text DEFAULT 'global'::text NOT NULL,
    acquisition boolean DEFAULT true NOT NULL,
    analysis boolean DEFAULT true NOT NULL,
    pickup_seconds integer DEFAULT 20 NOT NULL
);

CREATE TABLE public.volunteer_tasks (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    track_id uuid NOT NULL,
    video_id text NOT NULL,
    title text NOT NULL,
    artist text NOT NULL,
    album text,
    duration_sec integer,
    status text DEFAULT 'open'::text NOT NULL,
    worker_id uuid,
    lease_id text,
    lease_expires_at timestamp with time zone,
    phase text,
    progress real,
    bytes bigint,
    staged_path text,
    meta jsonb,
    error text,
    attempts integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    claimed_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT volunteer_tasks_status_check CHECK ((status = ANY (ARRAY['open'::text, 'claimed'::text, 'uploaded'::text, 'failed'::text, 'cancelled'::text, 'done'::text])))
);

CREATE TABLE public.workers (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    name text NOT NULL,
    token_hash text NOT NULL,
    token_hint text NOT NULL,
    status public.worker_status DEFAULT 'pending'::public.worker_status NOT NULL,
    version text,
    last_seen_at timestamp with time zone,
    last_ip text,
    active_jobs integer DEFAULT 0 NOT NULL,
    completed integer DEFAULT 0 NOT NULL,
    failed integer DEFAULT 0 NOT NULL,
    bytes bigint DEFAULT 0 NOT NULL,
    capabilities jsonb,
    approved_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    os text,
    arch text,
    hostname text,
    kinds jsonb DEFAULT '{"analysis": true, "acquisition": true}'::jsonb NOT NULL,
    tools jsonb,
    last_error text,
    acquisition_done integer DEFAULT 0 NOT NULL,
    acquisition_failed integer DEFAULT 0 NOT NULL
);

ALTER TABLE ONLY public.acquisition_jobs
    ADD CONSTRAINT acquisition_jobs_pkey PRIMARY KEY (track_id);

ALTER TABLE ONLY public.acquisition_requests
    ADD CONSTRAINT acquisition_requests_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.analysis_backfills
    ADD CONSTRAINT analysis_backfills_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.analysis_settings
    ADD CONSTRAINT analysis_settings_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.analysis_workers
    ADD CONSTRAINT analysis_workers_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.artist_metadata
    ADD CONSTRAINT artist_metadata_pkey PRIMARY KEY (artist_name);

ALTER TABLE ONLY public.connected_devices
    ADD CONSTRAINT connected_devices_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.device_commands
    ADD CONSTRAINT device_commands_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.djx_settings
    ADD CONSTRAINT djx_settings_pkey PRIMARY KEY (key);

ALTER TABLE ONLY public.growth_albums
    ADD CONSTRAINT growth_albums_pkey PRIMARY KEY (album_id);

ALTER TABLE ONLY public.growth_artists
    ADD CONSTRAINT growth_artists_pkey PRIMARY KEY (artist_id);

ALTER TABLE ONLY public.issue_reports
    ADD CONSTRAINT issue_reports_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.lyric_matches
    ADD CONSTRAINT lyric_matches_pkey PRIMARY KEY (user_id, track_id);

ALTER TABLE ONLY public.music_collections
    ADD CONSTRAINT music_collections_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.music_entries
    ADD CONSTRAINT music_entries_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.music_exclusions
    ADD CONSTRAINT music_exclusions_pkey PRIMARY KEY (user_id, track_id);

ALTER TABLE ONLY public.music_folders
    ADD CONSTRAINT music_folders_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.music_followed_artists
    ADD CONSTRAINT music_followed_artists_user_id_artist_id_pk PRIMARY KEY (user_id, artist_id);

ALTER TABLE ONLY public.music_history
    ADD CONSTRAINT music_history_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.music_likes
    ADD CONSTRAINT music_likes_pkey PRIMARY KEY (user_id, track_id);

ALTER TABLE ONLY public.music_members
    ADD CONSTRAINT music_members_pkey PRIMARY KEY (collection_id, user_id);

ALTER TABLE ONLY public.music_organization
    ADD CONSTRAINT music_organization_pkey PRIMARY KEY (collection_id, user_id);

ALTER TABLE ONLY public.music_preferences
    ADD CONSTRAINT music_preferences_pkey PRIMARY KEY (user_id);

ALTER TABLE ONLY public.music_saved_albums
    ADD CONSTRAINT music_saved_albums_user_id_album_id_pk PRIMARY KEY (user_id, album_id);

ALTER TABLE ONLY public.party_sessions
    ADD CONSTRAINT party_sessions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.playback_queue_entries
    ADD CONSTRAINT playback_queue_entries_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.playback_queues
    ADD CONSTRAINT playback_queues_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.playlist_tracks
    ADD CONSTRAINT playlist_tracks_playlist_id_track_id_pk PRIMARY KEY (playlist_id, track_id);

ALTER TABLE ONLY public.playlists
    ADD CONSTRAINT playlists_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.search_requests
    ADD CONSTRAINT search_requests_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.spotify_import_items
    ADD CONSTRAINT spotify_import_items_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.spotify_import_oauth
    ADD CONSTRAINT spotify_import_oauth_pkey PRIMARY KEY (hash);

ALTER TABLE ONLY public.spotify_import_offers
    ADD CONSTRAINT spotify_import_offers_pkey PRIMARY KEY (user_id);

ALTER TABLE ONLY public.spotify_import_sources
    ADD CONSTRAINT spotify_import_sources_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.spotify_imports
    ADD CONSTRAINT spotify_imports_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.spotify_settings
    ADD CONSTRAINT spotify_settings_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.track_analysis
    ADD CONSTRAINT track_analysis_pkey PRIMARY KEY (track_id);

ALTER TABLE ONLY public.track_events
    ADD CONSTRAINT track_events_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.tracks
    ADD CONSTRAINT tracks_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.user_tracks
    ADD CONSTRAINT user_tracks_user_id_track_id_pk PRIMARY KEY (user_id, track_id);

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.volunteer_settings
    ADD CONSTRAINT volunteer_settings_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.volunteer_tasks
    ADD CONSTRAINT volunteer_tasks_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.workers
    ADD CONSTRAINT workers_pkey PRIMARY KEY (id);

CREATE INDEX acquisition_expired_lease_idx ON public.acquisition_jobs USING btree (lease_expires_at, track_id) WHERE (state = 'running'::text);

CREATE INDEX acquisition_queued_due_idx ON public.acquisition_jobs USING btree (next_attempt_at, track_id) WHERE (state = 'queued'::text);

CREATE UNIQUE INDEX acquisition_requests_occurrence_idx ON public.acquisition_requests USING btree (user_id, track_id, generation, occurrence_id);

CREATE INDEX artist_metadata_mbid_idx ON public.artist_metadata USING btree (musicbrainz_artist_id);

CREATE INDEX artist_metadata_status_idx ON public.artist_metadata USING btree (status, next_attempt_at);

CREATE UNIQUE INDEX connected_devices_installation_idx ON public.connected_devices USING btree (user_id, installation_id);

CREATE INDEX connected_devices_user_idx ON public.connected_devices USING btree (user_id);

CREATE INDEX device_commands_pending_idx ON public.device_commands USING btree (device_id, status);

CREATE UNIQUE INDEX device_commands_sequence_idx ON public.device_commands USING btree (device_id, sequence);

CREATE INDEX issue_reports_status_idx ON public.issue_reports USING btree (status, created_at);

CREATE INDEX issue_reports_user_idx ON public.issue_reports USING btree (user_id, created_at);

CREATE INDEX music_entries_order_idx ON public.music_entries USING btree (collection_id, "position");

CREATE INDEX music_followed_artists_user_time_idx ON public.music_followed_artists USING btree (user_id, created_at);

CREATE INDEX music_history_user_time_idx ON public.music_history USING btree (user_id, created_at);

CREATE INDEX music_saved_albums_user_time_idx ON public.music_saved_albums USING btree (user_id, created_at);

CREATE INDEX party_sessions_host_idx ON public.party_sessions USING btree (host_id);

CREATE INDEX playback_queue_entries_page_idx ON public.playback_queue_entries USING btree (queue_id, "position", id);

CREATE INDEX playback_queue_entries_track_idx ON public.playback_queue_entries USING btree (queue_id, track_id);

CREATE INDEX playback_queues_expiry_idx ON public.playback_queues USING btree (expires_at);

CREATE INDEX playback_queues_user_idx ON public.playback_queues USING btree (user_id, created_at);

CREATE INDEX search_request_enrichment_work_idx ON public.search_requests USING btree (updated_at, id) WHERE ((status = 'active'::public.search_request_status) AND (enrichment_status = ANY (ARRAY['queued'::public.search_request_enrichment_status, 'running'::public.search_request_enrichment_status])));

CREATE UNIQUE INDEX search_requests_active_identity_idx ON public.search_requests USING btree (user_id, normalized_query) WHERE (status = 'active'::public.search_request_status);

CREATE INDEX search_requests_user_status_created_idx ON public.search_requests USING btree (user_id, status, created_at);

CREATE INDEX sessions_user_idx ON public.sessions USING btree (user_id);

CREATE INDEX spotify_import_items_due_idx ON public.spotify_import_items USING btree (status, next_attempt_at);

CREATE INDEX spotify_import_items_import_idx ON public.spotify_import_items USING btree (import_id, status);

CREATE UNIQUE INDEX spotify_import_items_order_idx ON public.spotify_import_items USING btree (source_id, "position");

CREATE INDEX spotify_import_items_user_track_idx ON public.spotify_import_items USING btree (user_track_id) WHERE (user_track_id IS NOT NULL);

CREATE UNIQUE INDEX spotify_import_sources_idx ON public.spotify_import_sources USING btree (import_id, kind, provider_id);

CREATE INDEX spotify_imports_status_idx ON public.spotify_imports USING btree (status);

CREATE INDEX spotify_imports_user_idx ON public.spotify_imports USING btree (user_id, created_at DESC);

CREATE INDEX track_analysis_status_idx ON public.track_analysis USING btree (status, updated_at);

CREATE INDEX track_analysis_version_status_idx ON public.track_analysis USING btree (version, status);

CREATE INDEX track_events_track_idx ON public.track_events USING btree (track_id, created_at);

CREATE INDEX tracks_artist_idx ON public.tracks USING btree (artist);

CREATE INDEX tracks_catalog_order_idx ON public.tracks USING btree (artist, album, title, id);

CREATE UNIQUE INDEX tracks_catalog_song_idx ON public.tracks USING btree (catalog_song_key);

CREATE INDEX tracks_chart_identity_idx ON public.tracks USING btree (public.mint_search_text(artist), public.mint_search_text(title));

CREATE UNIQUE INDEX tracks_existing_library_idx ON public.tracks USING btree (existing_library_key);

CREATE INDEX tracks_library_match_idx ON public.tracks USING btree (library_match_key);

CREATE INDEX tracks_ready_idx ON public.tracks USING btree (ready_at);

CREATE INDEX tracks_recording_idx ON public.tracks USING btree (mb_recording_id) WHERE (mb_recording_id IS NOT NULL);

CREATE INDEX tracks_recording_lower_idx ON public.tracks USING btree (lower(mb_recording_id)) WHERE (mb_recording_id IS NOT NULL);

CREATE INDEX tracks_remote_idx ON public.tracks USING btree (remote_at) WHERE (remote_at IS NOT NULL);

CREATE INDEX tracks_search_near_idx ON public.tracks USING gist (public.mint_search_text(((((title || ' '::text) || artist) || ' '::text) || COALESCE(album, ''::text))) public.gist_trgm_ops);

CREATE INDEX tracks_search_words_idx ON public.tracks USING gin (to_tsvector('simple'::regconfig, public.mint_search_text(((((title || ' '::text) || artist) || ' '::text) || COALESCE(album, ''::text)))));

CREATE INDEX tracks_stage_idx ON public.tracks USING btree (stage);

CREATE UNIQUE INDEX tracks_video_idx ON public.tracks USING btree (youtube_video_id);

CREATE INDEX user_tracks_track_idx ON public.user_tracks USING btree (track_id);

CREATE UNIQUE INDEX users_email_idx ON public.users USING btree (lower(email));

CREATE INDEX volunteer_tasks_status_idx ON public.volunteer_tasks USING btree (status, created_at);

CREATE INDEX volunteer_tasks_worker_idx ON public.volunteer_tasks USING btree (worker_id) WHERE (status = 'claimed'::text);

CREATE UNIQUE INDEX workers_token_idx ON public.workers USING btree (token_hash);

CREATE INDEX workers_user_idx ON public.workers USING btree (user_id);

CREATE TRIGGER mint_search_request_revision BEFORE UPDATE ON public.search_requests FOR EACH ROW EXECUTE FUNCTION public.mint_search_request_revision();

ALTER TABLE ONLY public.acquisition_jobs
    ADD CONSTRAINT acquisition_jobs_requested_by_users_id_fk FOREIGN KEY (requested_by) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.acquisition_jobs
    ADD CONSTRAINT acquisition_jobs_track_id_tracks_id_fk FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.acquisition_requests
    ADD CONSTRAINT acquisition_requests_track_id_tracks_id_fk FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.acquisition_requests
    ADD CONSTRAINT acquisition_requests_user_id_users_id_fk FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.analysis_backfills
    ADD CONSTRAINT analysis_backfills_requested_by_fkey FOREIGN KEY (requested_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.analysis_settings
    ADD CONSTRAINT analysis_settings_updated_by_fkey FOREIGN KEY (updated_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.analysis_workers
    ADD CONSTRAINT analysis_workers_active_track_id_fkey FOREIGN KEY (active_track_id) REFERENCES public.tracks(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.connected_devices
    ADD CONSTRAINT connected_devices_auth_session_id_sessions_id_fk FOREIGN KEY (auth_session_id) REFERENCES public.sessions(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.connected_devices
    ADD CONSTRAINT connected_devices_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.device_commands
    ADD CONSTRAINT device_commands_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.device_commands
    ADD CONSTRAINT device_commands_actor_session_id_fkey FOREIGN KEY (actor_session_id) REFERENCES public.sessions(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.device_commands
    ADD CONSTRAINT device_commands_device_id_fkey FOREIGN KEY (device_id) REFERENCES public.connected_devices(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.device_commands
    ADD CONSTRAINT device_commands_source_device_id_fkey FOREIGN KEY (source_device_id) REFERENCES public.connected_devices(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.issue_reports
    ADD CONSTRAINT issue_reports_resolved_by_fkey FOREIGN KEY (resolved_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.issue_reports
    ADD CONSTRAINT issue_reports_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.lyric_matches
    ADD CONSTRAINT lyric_matches_track_id_fkey FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.lyric_matches
    ADD CONSTRAINT lyric_matches_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_collections
    ADD CONSTRAINT music_collections_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_entries
    ADD CONSTRAINT music_entries_collection_id_fkey FOREIGN KEY (collection_id) REFERENCES public.music_collections(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_entries
    ADD CONSTRAINT music_entries_track_id_fkey FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_exclusions
    ADD CONSTRAINT music_exclusions_track_id_fkey FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_exclusions
    ADD CONSTRAINT music_exclusions_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_folders
    ADD CONSTRAINT music_folders_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_followed_artists
    ADD CONSTRAINT music_followed_artists_user_id_users_id_fk FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_history
    ADD CONSTRAINT music_history_track_id_fkey FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_history
    ADD CONSTRAINT music_history_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_likes
    ADD CONSTRAINT music_likes_track_id_fkey FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_likes
    ADD CONSTRAINT music_likes_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_members
    ADD CONSTRAINT music_members_collection_id_fkey FOREIGN KEY (collection_id) REFERENCES public.music_collections(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_members
    ADD CONSTRAINT music_members_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_organization
    ADD CONSTRAINT music_organization_collection_id_fkey FOREIGN KEY (collection_id) REFERENCES public.music_collections(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_organization
    ADD CONSTRAINT music_organization_folder_id_fkey FOREIGN KEY (folder_id) REFERENCES public.music_folders(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.music_organization
    ADD CONSTRAINT music_organization_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_preferences
    ADD CONSTRAINT music_preferences_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.music_saved_albums
    ADD CONSTRAINT music_saved_albums_user_id_users_id_fk FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.party_sessions
    ADD CONSTRAINT party_sessions_device_id_fkey FOREIGN KEY (device_id) REFERENCES public.connected_devices(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.party_sessions
    ADD CONSTRAINT party_sessions_host_id_fkey FOREIGN KEY (host_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.playback_queue_entries
    ADD CONSTRAINT playback_queue_entries_queue_id_fkey FOREIGN KEY (queue_id) REFERENCES public.playback_queues(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.playback_queue_entries
    ADD CONSTRAINT playback_queue_entries_track_id_fkey FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.playback_queues
    ADD CONSTRAINT playback_queues_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.playlist_tracks
    ADD CONSTRAINT playlist_tracks_playlist_id_playlists_id_fk FOREIGN KEY (playlist_id) REFERENCES public.playlists(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.playlist_tracks
    ADD CONSTRAINT playlist_tracks_track_id_tracks_id_fk FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.playlists
    ADD CONSTRAINT playlists_user_id_users_id_fk FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.search_requests
    ADD CONSTRAINT search_requests_track_id_tracks_id_fk FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.search_requests
    ADD CONSTRAINT search_requests_user_id_users_id_fk FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_user_id_users_id_fk FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.spotify_import_items
    ADD CONSTRAINT spotify_import_items_import_id_fkey FOREIGN KEY (import_id) REFERENCES public.spotify_imports(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.spotify_import_items
    ADD CONSTRAINT spotify_import_items_source_id_fkey FOREIGN KEY (source_id) REFERENCES public.spotify_import_sources(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.spotify_import_items
    ADD CONSTRAINT spotify_import_items_track_id_fkey FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.spotify_import_items
    ADD CONSTRAINT spotify_import_items_user_track_id_fkey FOREIGN KEY (user_track_id) REFERENCES public.tracks(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.spotify_import_oauth
    ADD CONSTRAINT spotify_import_oauth_import_fk FOREIGN KEY (import_id) REFERENCES public.spotify_imports(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.spotify_import_oauth
    ADD CONSTRAINT spotify_import_oauth_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.spotify_import_offers
    ADD CONSTRAINT spotify_import_offers_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.spotify_import_sources
    ADD CONSTRAINT spotify_import_sources_collection_id_fkey FOREIGN KEY (collection_id) REFERENCES public.music_collections(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.spotify_import_sources
    ADD CONSTRAINT spotify_import_sources_import_id_fkey FOREIGN KEY (import_id) REFERENCES public.spotify_imports(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.spotify_imports
    ADD CONSTRAINT spotify_imports_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.spotify_settings
    ADD CONSTRAINT spotify_settings_updated_by_fkey FOREIGN KEY (updated_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.track_analysis
    ADD CONSTRAINT track_analysis_requested_by_fkey FOREIGN KEY (requested_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.track_analysis
    ADD CONSTRAINT track_analysis_track_id_fkey FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.track_events
    ADD CONSTRAINT track_events_track_id_tracks_id_fk FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.tracks
    ADD CONSTRAINT tracks_lease_worker_id_workers_id_fk FOREIGN KEY (lease_worker_id) REFERENCES public.workers(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.tracks
    ADD CONSTRAINT tracks_worker_id_workers_id_fk FOREIGN KEY (worker_id) REFERENCES public.workers(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.user_tracks
    ADD CONSTRAINT user_tracks_track_id_tracks_id_fk FOREIGN KEY (track_id) REFERENCES public.tracks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.user_tracks
    ADD CONSTRAINT user_tracks_user_id_users_id_fk FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.volunteer_tasks
    ADD CONSTRAINT volunteer_tasks_worker_id_fkey FOREIGN KEY (worker_id) REFERENCES public.workers(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.workers
    ADD CONSTRAINT workers_user_id_users_id_fk FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

CREATE TABLE public.jams (
	"id" uuid PRIMARY KEY DEFAULT gen_random_uuid() NOT NULL,
	"host_id" uuid NOT NULL,
	"name" text NOT NULL,
	"code" text NOT NULL,
	"guests_can_add" boolean DEFAULT true NOT NULL,
	"guests_can_control" boolean DEFAULT false NOT NULL,
	"current_entry_id" bigint,
	"playing" boolean DEFAULT false NOT NULL,
	"position_ms" bigint DEFAULT 0 NOT NULL,
	"position_at" timestamp with time zone DEFAULT now() NOT NULL,
	"revision" bigint DEFAULT 1 NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"last_activity_at" timestamp with time zone DEFAULT now() NOT NULL,
	"expires_at" timestamp with time zone NOT NULL,
	"ended_at" timestamp with time zone,
	CONSTRAINT "jams_code_unique" UNIQUE("code")
);

CREATE TABLE public.jam_members (
	"jam_id" uuid NOT NULL,
	"user_id" uuid NOT NULL,
	"role" text NOT NULL,
	"joined_at" timestamp with time zone DEFAULT now() NOT NULL,
	"left_at" timestamp with time zone,
	CONSTRAINT "jam_members_jam_id_user_id_pk" PRIMARY KEY("jam_id","user_id"),
	CONSTRAINT "jam_members_role_check" CHECK ("role" IN ('host','guest'))
);

CREATE TABLE public.jam_queue (
	"entry_id" bigserial PRIMARY KEY NOT NULL,
	"jam_id" uuid NOT NULL,
	"track_id" uuid NOT NULL,
	"added_by" uuid NOT NULL,
	"added_at" timestamp with time zone DEFAULT now() NOT NULL,
	"position" integer NOT NULL
);

ALTER TABLE public.jams ADD CONSTRAINT "jams_host_id_users_id_fk" FOREIGN KEY ("host_id") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_members ADD CONSTRAINT "jam_members_jam_id_jams_id_fk" FOREIGN KEY ("jam_id") REFERENCES public.jams("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_members ADD CONSTRAINT "jam_members_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_queue ADD CONSTRAINT "jam_queue_jam_id_jams_id_fk" FOREIGN KEY ("jam_id") REFERENCES public.jams("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_queue ADD CONSTRAINT "jam_queue_track_id_tracks_id_fk" FOREIGN KEY ("track_id") REFERENCES public.tracks("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_queue ADD CONSTRAINT "jam_queue_added_by_users_id_fk" FOREIGN KEY ("added_by") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
CREATE UNIQUE INDEX "jam_members_one_active_jam_idx" ON public.jam_members USING btree ("user_id") WHERE "left_at" IS NULL;
CREATE INDEX "jam_members_jam_active_idx" ON public.jam_members USING btree ("jam_id") WHERE "left_at" IS NULL;
CREATE INDEX "jam_queue_jam_position_idx" ON public.jam_queue USING btree ("jam_id","position");
CREATE INDEX "jams_expiry_idx" ON public.jams USING btree ("expires_at") WHERE "ended_at" IS NULL;

CREATE TABLE public.blends (
	"id" uuid PRIMARY KEY DEFAULT gen_random_uuid() NOT NULL,
	"creator_id" uuid NOT NULL,
	"name" text NOT NULL,
	"code" text NOT NULL,
	"status" text DEFAULT 'pending' NOT NULL,
	"match_percent" integer,
	"shared_artists" jsonb DEFAULT '[]'::jsonb NOT NULL,
	"member_taste" jsonb DEFAULT '[]'::jsonb NOT NULL,
	"refreshed_at" timestamp with time zone,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"updated_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "blends_code_unique" UNIQUE("code"),
	CONSTRAINT "blends_status_check" CHECK ("status" IN ('pending','active')),
	CONSTRAINT "blends_match_percent_check" CHECK ("match_percent" IS NULL OR "match_percent" BETWEEN 0 AND 100)
);

CREATE TABLE public.blend_members (
	"blend_id" uuid NOT NULL,
	"user_id" uuid NOT NULL,
	"joined_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "blend_members_blend_id_user_id_pk" PRIMARY KEY("blend_id","user_id")
);

CREATE TABLE public.blend_tracks (
	"blend_id" uuid NOT NULL,
	"position" integer NOT NULL,
	"track_id" uuid NOT NULL,
	"source" text NOT NULL,
	"attributed_to" uuid[] DEFAULT '{}'::uuid[] NOT NULL,
	CONSTRAINT "blend_tracks_blend_id_position_pk" PRIMARY KEY("blend_id","position"),
	CONSTRAINT "blend_tracks_source_check" CHECK ("source" IN ('both','member','discovery'))
);

ALTER TABLE public.blends ADD CONSTRAINT "blends_creator_id_users_id_fk" FOREIGN KEY ("creator_id") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.blend_members ADD CONSTRAINT "blend_members_blend_id_blends_id_fk" FOREIGN KEY ("blend_id") REFERENCES public.blends("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.blend_members ADD CONSTRAINT "blend_members_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.blend_tracks ADD CONSTRAINT "blend_tracks_blend_id_blends_id_fk" FOREIGN KEY ("blend_id") REFERENCES public.blends("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.blend_tracks ADD CONSTRAINT "blend_tracks_track_id_tracks_id_fk" FOREIGN KEY ("track_id") REFERENCES public.tracks("id") ON DELETE cascade ON UPDATE no action;
CREATE UNIQUE INDEX "blends_one_pending_per_creator_idx" ON public.blends USING btree ("creator_id") WHERE "status" = 'pending';
CREATE INDEX "blend_members_user_idx" ON public.blend_members USING btree ("user_id","joined_at");
CREATE INDEX "blend_tracks_track_idx" ON public.blend_tracks USING btree ("track_id");
