-- Artists a listener never wants recommended, under the name Mint groups their albums by.
CREATE TABLE public.music_artist_exclusions (
  user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  artist text NOT NULL CHECK (octet_length(artist) BETWEEN 1 AND 1000),
  PRIMARY KEY (user_id, artist)
);
