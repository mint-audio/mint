-- Every member has a page with the playlists they choose to show there, and can follow others.
CREATE TABLE public.user_follows (
  user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  followed_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  created_at timestamp with time zone DEFAULT now() NOT NULL,
  PRIMARY KEY (user_id, followed_id),
  CHECK (user_id <> followed_id)
);
CREATE INDEX user_follows_followed_idx ON public.user_follows (followed_id);
-- Nothing shows until its owner says so.
ALTER TABLE public.music_collections ADD COLUMN on_profile boolean DEFAULT false NOT NULL;
CREATE INDEX music_collections_on_profile_idx ON public.music_collections (owner_id) WHERE on_profile;
ALTER TABLE public.users ADD COLUMN share_artists boolean DEFAULT false NOT NULL;
