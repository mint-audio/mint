-- Albums, artists, stations and Blends a person keeps at the top of Your Library. Playlists have music_organization.
ALTER TABLE public.music_saved_albums ADD COLUMN pinned boolean DEFAULT false NOT NULL;
ALTER TABLE public.music_followed_artists ADD COLUMN pinned boolean DEFAULT false NOT NULL;
ALTER TABLE public.saved_stations ADD COLUMN pinned boolean DEFAULT false NOT NULL;
ALTER TABLE public.blend_members ADD COLUMN pinned boolean DEFAULT false NOT NULL;
