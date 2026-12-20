-- When each song was added, so a playlist can be sorted by it. Songs already in one count as added now.
ALTER TABLE public.music_entries ADD COLUMN created_at timestamp with time zone DEFAULT now() NOT NULL;
