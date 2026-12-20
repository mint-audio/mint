-- Songs whose best copy Mint looks for: Mint asks every source again in the background and keeps the copy that has
-- proven best. A member asks for some songs ("Get best quality"); for the whole server's lesser copies, an
-- administrator asks or Mint asks by itself (`server`). One row for a song; the latest request counts.
CREATE TABLE public.better_asks (
    track_id uuid PRIMARY KEY REFERENCES public.tracks(id) ON DELETE CASCADE,
    user_id uuid REFERENCES public.users(id) ON DELETE SET NULL,
    server boolean DEFAULT false NOT NULL,
    state text DEFAULT 'waiting' NOT NULL CHECK (state IN ('waiting', 'working', 'done', 'nothing', 'failed', 'stopped')),
    -- Of the server's: the worst copies come first.
    place smallint DEFAULT 0 NOT NULL,
    -- What came of it, for people.
    why text CHECK (length(why) <= 1000),
    -- The size of the file before and after it was replaced.
    old_bytes bigint,
    new_bytes bigint,
    asked_at timestamp with time zone DEFAULT now() NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL
);
CREATE INDEX better_asks_open_idx ON public.better_asks (server, place, asked_at) WHERE state IN ('waiting', 'working');
CREATE INDEX better_asks_server_idx ON public.better_asks (asked_at) WHERE server;

-- How many songs each member asked about on a day, for their daily limit.
CREATE TABLE public.better_days (
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    day date NOT NULL,
    songs integer DEFAULT 0 NOT NULL,
    PRIMARY KEY (user_id, day)
);

-- Whether Mint replaces the server's lesser copies by itself, when the latest round of that began, the most each
-- source could ever count for, so that a new or better one starts another, when one last did, and whether Mint's own
-- latest batch put songs in line (its batches count as one round until one finds nothing more).
ALTER TABLE public.source_settings ADD COLUMN upgrade_automatically boolean DEFAULT false NOT NULL;
ALTER TABLE public.source_settings ADD COLUMN upgrade_started_at timestamp with time zone;
ALTER TABLE public.source_settings ADD COLUMN upgrade_sources text[] DEFAULT '{}'::text[] NOT NULL;
ALTER TABLE public.source_settings ADD COLUMN upgrade_rose_at timestamp with time zone;
ALTER TABLE public.source_settings ADD COLUMN upgrade_more boolean DEFAULT false NOT NULL;
