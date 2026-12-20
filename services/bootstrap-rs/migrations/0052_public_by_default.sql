-- People on one Mint see each other's playlists and top artists, unless somebody makes theirs private.
ALTER TABLE public.music_collections ALTER COLUMN on_profile SET DEFAULT true;
UPDATE public.music_collections SET on_profile=true WHERE NOT on_profile;
ALTER TABLE public.users ALTER COLUMN share_artists SET DEFAULT true;
UPDATE public.users SET share_artists=true WHERE NOT share_artists;
