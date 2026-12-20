-- Whether a song carries the explicit mark. NULL: not looked up yet.
ALTER TABLE public.tracks ADD COLUMN explicit boolean;
ALTER TABLE public.station_songs ADD COLUMN explicit boolean DEFAULT false NOT NULL;
CREATE INDEX tracks_explicit_unknown_idx ON public.tracks USING btree (created_at)
    WHERE (explicit IS NULL AND source IS DISTINCT FROM 'upload');
