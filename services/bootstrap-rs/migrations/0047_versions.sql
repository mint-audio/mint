-- Versions: a member or an administrator picks the plugin whose copy of a song plays ("Use"), and an administrator
-- uses one plugin for every song it may improve (a run). Each request names its plugin now. Those from before, which
-- asked every source for the best copy, are taken back.
ALTER TABLE public.better_asks ADD COLUMN source text CHECK (length(source) <= 200);
-- How often the plugin of a run couldn't say anything about this song: those come last, and not for ever.
ALTER TABLE public.better_asks ADD COLUMN tries smallint DEFAULT 0 NOT NULL;
-- Where Mint was still getting best copies for the server, its plugins count as new once (none of them is called
-- "none"), so that Mint goes on by itself, or asks the administrators.
UPDATE public.source_settings SET upgrade_sources=ARRAY['none=0']
    WHERE upgrade_automatically AND upgrade_more OR EXISTS (SELECT 1 FROM public.better_asks WHERE server AND state IN ('waiting', 'working'));
UPDATE public.better_asks SET state='stopped', why='Mint now gets a version from the plugin somebody picks.', at=now() WHERE state IN ('waiting', 'working');
DROP INDEX public.better_asks_server_idx;
CREATE INDEX better_asks_run_idx ON public.better_asks (source, asked_at) WHERE server;

-- An administrator's run of one plugin, or one that Mint started by itself, and since when. `waits`: songs that are still
-- in line for another plugin; this one's turn comes after that. While its plugin doesn't answer a run rests for a while,
-- longer each time.
CREATE TABLE public.better_runs (
    source text PRIMARY KEY CHECK (length(source) <= 200),
    started_at timestamp with time zone DEFAULT now() NOT NULL,
    automatic boolean DEFAULT false NOT NULL,
    waits integer DEFAULT 0 NOT NULL,
    missed_since timestamp with time zone,
    rests_until timestamp with time zone
);

-- When a device last said that it was playing the song it is on: history knows a play only once it is over.
ALTER TABLE public.connected_devices ADD COLUMN heard_at timestamp with time zone;

-- When a plugin with better copies is added: Mint tells the administrators ("ask"), uses them by itself ("auto"), or
-- does nothing ("never"). The most each plugin could ever count for is still remembered, so that only a new or better
-- one counts.
ALTER TABLE public.source_settings ADD COLUMN versions_when_added text DEFAULT 'ask' NOT NULL CHECK (versions_when_added IN ('ask', 'auto', 'never'));
UPDATE public.source_settings SET versions_when_added = CASE WHEN upgrade_automatically THEN 'auto' ELSE 'ask' END;
ALTER TABLE public.source_settings RENAME COLUMN upgrade_sources TO versions_sources;
ALTER TABLE public.source_settings DROP COLUMN upgrade_automatically, DROP COLUMN upgrade_started_at, DROP COLUMN upgrade_rose_at, DROP COLUMN upgrade_more;

-- Health shows notices too, such as a plugin that has better copies of songs.
ALTER TABLE public.telemetry_issues DROP CONSTRAINT telemetry_issues_kind_check;
ALTER TABLE public.telemetry_issues ADD CONSTRAINT telemetry_issues_kind_check CHECK (kind IN ('crash', 'error', 'request', 'job', 'notice'));
