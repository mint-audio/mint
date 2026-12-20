-- Catalog artists a new listener says they love, so Mint has somewhere to start before any plays.
CREATE TABLE public.music_artist_picks (
  user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  artist_id text NOT NULL CHECK (octet_length(artist_id) BETWEEN 1 AND 128),
  name text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 512),
  position smallint NOT NULL,
  PRIMARY KEY (user_id, artist_id)
);
