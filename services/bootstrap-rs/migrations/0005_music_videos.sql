-- A song's official music video. The song itself always stays the album audio; the video is
-- fetched only once someone switches to it, and dropped again when nobody watches it.
CREATE TABLE public.music_videos (
    track_id uuid PRIMARY KEY REFERENCES public.tracks(id) ON DELETE CASCADE,
    -- NULL: the catalog has no official video for this song.
    video_id text,
    state text NOT NULL,
    file_path text,
    checked_at timestamp with time zone DEFAULT now() NOT NULL,
    claimed_at timestamp with time zone,
    watched_at timestamp with time zone,
    CONSTRAINT music_videos_state_check CHECK (state IN ('none', 'available', 'preparing', 'ready')),
    CONSTRAINT music_videos_video_check CHECK ((video_id IS NULL) = (state = 'none')),
    CONSTRAINT music_videos_file_check CHECK ((file_path IS NOT NULL) = (state = 'ready'))
);
CREATE INDEX music_videos_wanted_idx ON public.music_videos USING btree (watched_at) WHERE state IN ('preparing', 'ready');
