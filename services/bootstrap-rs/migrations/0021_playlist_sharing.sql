-- A playlist can be opened with a link, to listen or to edit. Everyone already on a playlist keeps editing it.
ALTER TABLE public.music_members ADD COLUMN can_edit boolean DEFAULT true NOT NULL;
ALTER TABLE public.music_collections ADD COLUMN share_code text UNIQUE;
ALTER TABLE public.music_collections ADD COLUMN share_edit boolean DEFAULT false NOT NULL;
