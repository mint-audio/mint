-- When Mint last looked for the cover of a song. Empty: not yet, so `covers` does it.
ALTER TABLE public.tracks ADD COLUMN cover_checked_at timestamp with time zone;
UPDATE public.tracks t SET cover_checked_at = now()
WHERE coalesce(t.artwork_url, '') <> ''
  AND NOT EXISTS (SELECT 1 FROM public.spotify_import_items i WHERE i.track_id = t.id);
CREATE INDEX tracks_cover_next ON public.tracks (created_at DESC, id) WHERE cover_checked_at IS NULL;
