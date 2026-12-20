-- How Mint chooses between sources that have the same song. One row.
CREATE TABLE public.source_settings (
    singleton boolean DEFAULT true PRIMARY KEY CHECK (singleton),
    mode text DEFAULT 'balanced' NOT NULL CHECK (mode IN ('balanced', 'best', 'fastest', 'order')),
    members_choose boolean DEFAULT true NOT NULL,
    -- How long Mint may ask around before it begins.
    look_ms integer DEFAULT 2000 NOT NULL CHECK (look_ms BETWEEN 500 AND 10000),
    -- The best that is worth its space: 'cd' is lossless as on a CD.
    highest text DEFAULT 'cd' NOT NULL CHECK (highest IN ('compressed', 'cd', 'any')),
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);
INSERT INTO public.source_settings DEFAULT VALUES;

-- The server's order and what is off. A source is a plugin's key ('program:demo' for a program, the id in the
-- manifest for one on the web) or 'lidarr'. One without a row is on and comes last, so nothing has to be added here
-- for a new plugin, and one that comes back is as it was.
CREATE TABLE public.source_places (
    source text PRIMARY KEY CHECK (length(source) BETWEEN 2 AND 120),
    place integer NOT NULL,
    enabled boolean DEFAULT true NOT NULL
);

-- What a member chose; NULL is what the server has.
ALTER TABLE public.users ADD COLUMN source_mode text CHECK (source_mode IN ('balanced', 'best', 'fastest', 'order'));
ALTER TABLE public.users ADD COLUMN source_order text[] CHECK (cardinality(source_order) <= 100);

-- Where each song's file came from and who else had it. The song's own id stays that of the source it was asked from.
CREATE TABLE public.song_choices (
    track_id uuid PRIMARY KEY REFERENCES public.tracks(id) ON DELETE CASCADE,
    source text NOT NULL CHECK (length(source) BETWEEN 2 AND 120),
    worker_id uuid REFERENCES public.workers(id) ON DELETE SET NULL,
    mode text NOT NULL CHECK (mode IN ('balanced', 'best', 'fastest', 'order')),
    reason text NOT NULL CHECK (length(reason) <= 1000),
    -- [{source, name, worker, item, answer, quality, startMs, taken}]
    offers jsonb DEFAULT '[]'::jsonb NOT NULL CHECK (jsonb_typeof(offers) = 'array'),
    -- What the file really is: {codec, lossless, sampleRate, bitDepth, bitrate, bytes}
    quality jsonb CHECK (jsonb_typeof(quality) = 'object'),
    chosen_at timestamp with time zone DEFAULT now() NOT NULL,
    -- When a better one may be looked for, and how often the file was already replaced. NULL is never.
    look_again_at timestamp with time zone,
    replaced integer DEFAULT 0 NOT NULL
);
CREATE INDEX song_choices_look_idx ON public.song_choices (look_again_at) WHERE look_again_at IS NOT NULL;
CREATE INDEX song_choices_source_idx ON public.song_choices (source, worker_id);

-- How sources do, one row for a day, for each volunteer too. Sums, so that any days can be added up. Rows older than
-- 90 days are deleted. No foreign key: what a volunteer did before they left still counts for the source.
CREATE TABLE public.source_days (
    day date NOT NULL,
    source text NOT NULL CHECK (length(source) BETWEEN 2 AND 120),
    worker_id uuid,
    -- Asked whether it has a song, and how often it had it or gave no answer.
    asked integer DEFAULT 0 NOT NULL,
    had integer DEFAULT 0 NOT NULL,
    silent integer DEFAULT 0 NOT NULL,
    -- Downloads that began, those that became a song, and the time until their first bytes.
    tried integer DEFAULT 0 NOT NULL,
    saved integer DEFAULT 0 NOT NULL,
    start_ms bigint DEFAULT 0 NOT NULL,
    -- Of the saved: the time from the first byte to the last, their size, seconds of music, how many were lossless and
    -- how many were worse than announced.
    fetch_ms bigint DEFAULT 0 NOT NULL,
    bytes bigint DEFAULT 0 NOT NULL,
    seconds bigint DEFAULT 0 NOT NULL,
    lossless integer DEFAULT 0 NOT NULL,
    overstated integer DEFAULT 0 NOT NULL,
    UNIQUE NULLS NOT DISTINCT (day, source, worker_id)
);

-- Volunteers with plugins of their own: [{id, name, version, ready, trouble}] from their last heartbeat.
ALTER TABLE public.workers ADD COLUMN protocol integer DEFAULT 2 NOT NULL;
ALTER TABLE public.workers ADD COLUMN plugins jsonb DEFAULT '[]'::jsonb NOT NULL CHECK (jsonb_typeof(plugins) = 'array');

-- Since protocol 3 a task names a plugin and its song, and is open only to the volunteer in `worker_id`, whose offer
-- was taken. Tasks with a video alone are for older programs.
ALTER TABLE public.volunteer_tasks ALTER COLUMN video_id DROP NOT NULL;
ALTER TABLE public.volunteer_tasks ADD COLUMN plugin text CHECK (length(plugin) BETWEEN 1 AND 100);
ALTER TABLE public.volunteer_tasks ADD COLUMN item_id text CHECK (length(item_id) BETWEEN 1 AND 500);
ALTER TABLE public.volunteer_tasks ADD CONSTRAINT volunteer_tasks_what_check CHECK (
    CASE WHEN plugin IS NULL THEN video_id IS NOT NULL AND item_id IS NULL ELSE item_id IS NOT NULL END);
