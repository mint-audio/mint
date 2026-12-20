-- The follower wants all of this artist's music, not only what comes out from now on.
ALTER TABLE public.music_followed_artists ADD COLUMN everything boolean DEFAULT false NOT NULL;

-- When each followed artist was last looked up.
CREATE TABLE public.followed_artist_checks (
    artist_id text PRIMARY KEY,
    checked_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.artist_releases (
    artist_id text NOT NULL REFERENCES public.followed_artist_checks(artist_id) ON DELETE CASCADE,
    album_id text NOT NULL,
    title text NOT NULL,
    release_type text,
    year text,
    thumbnail_url text,
    -- Newest first, counted apart for albums and for singles and EPs.
    position integer NOT NULL,
    -- Came out after Mint started watching the artist.
    fresh boolean NOT NULL,
    found_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (artist_id, album_id)
);

-- Releases already added for a follower. With retry_at, one that is tried again then.
CREATE TABLE public.followed_release_adds (
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    album_id text NOT NULL,
    retry_at timestamp with time zone,
    PRIMARY KEY (user_id, album_id)
);
