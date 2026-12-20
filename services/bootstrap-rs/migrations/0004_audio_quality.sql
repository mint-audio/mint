-- When a song's stored audio was last compared with what its source offers now.
ALTER TABLE public.tracks ADD COLUMN quality_checked_at timestamp with time zone;
-- Finds the song that replaced an upload its source stopped playing.
CREATE INDEX tracks_blocked_videos_idx ON public.tracks USING gin (blocked_video_ids);
