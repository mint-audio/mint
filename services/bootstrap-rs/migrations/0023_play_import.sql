-- 'plays' is a listening history brought over from another service: its songs, most played first.
ALTER TABLE public.spotify_import_sources DROP CONSTRAINT spotify_import_sources_kind_check;
ALTER TABLE public.spotify_import_sources ADD CONSTRAINT spotify_import_sources_kind_check CHECK (kind IN ('liked','album','playlist','plays'));
-- When each play ended, in minutes since 1970, and how many seconds were heard: [[28123456,187],…].
-- Emptied once they are in music_history.
ALTER TABLE public.spotify_import_items ADD COLUMN plays jsonb;
