-- Another version of a song that an administrator picked: {"source": evidence, "artwork": url}.
-- The old audio keeps playing until the new one is here. With swap_error it was tried and refused.
ALTER TABLE public.acquisition_jobs ADD COLUMN swap_source jsonb;
ALTER TABLE public.acquisition_jobs ADD COLUMN swap_error text;
ALTER TABLE public.acquisition_jobs ADD COLUMN swap_claimed_at timestamp with time zone;

CREATE INDEX acquisition_swap_idx ON public.acquisition_jobs USING btree (track_id)
    WHERE (swap_source IS NOT NULL AND swap_error IS NULL);

-- The song a report is about, so it can be fixed from there.
ALTER TABLE public.issue_reports ADD COLUMN track_id uuid REFERENCES public.tracks(id) ON DELETE SET NULL;

-- Removing songs looks for each one in these. Without an index that reads every row per song.
CREATE INDEX music_likes_track_idx ON public.music_likes USING btree (track_id);
CREATE INDEX music_history_track_idx ON public.music_history USING btree (track_id);
CREATE INDEX music_entries_track_idx ON public.music_entries USING btree (track_id);
CREATE INDEX playback_queue_entries_song_idx ON public.playback_queue_entries USING btree (track_id);
CREATE INDEX spotify_import_items_track_idx ON public.spotify_import_items USING btree (track_id) WHERE (track_id IS NOT NULL);
