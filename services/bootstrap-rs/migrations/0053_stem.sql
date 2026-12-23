-- Signing in through a server that speaks OpenID Connect, such as Stem. Its `sub` is the only thing that says whose
-- account it is; an email never does. (`oauth_*` is the other direction: apps that sign in with Mint.)
ALTER TABLE public.users
    -- Empty for somebody who only ever signed in that way and chose no password.
    ALTER COLUMN password_hash DROP NOT NULL,
    ADD COLUMN stem_issuer text,
    ADD COLUMN stem_sub text,
    -- An administrator by that server's word, which may take it away again, and when it was last asked.
    ADD COLUMN stem_admin boolean DEFAULT false NOT NULL,
    ADD COLUMN stem_asked_at timestamp with time zone,
    ADD CONSTRAINT users_stem_check CHECK ((stem_issuer IS NULL) = (stem_sub IS NULL)),
    ADD CONSTRAINT users_stem_unique UNIQUE (stem_issuer, stem_sub);

ALTER TABLE public.sessions
    -- The session there that this one came from; both end together.
    ADD COLUMN stem_sid text,
    -- When the person proved there who they are.
    ADD COLUMN stem_proved_at timestamp with time zone;
CREATE INDEX sessions_stem_idx ON public.sessions (stem_sid) WHERE stem_sid IS NOT NULL;

-- How to ask whether administrators by that server's word still are: a refresh token, encrypted, for each of their
-- sessions there. It outlives the session here, so that signing out of Mint takes no role away.
CREATE TABLE public.stem_refresh (
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    sid text NOT NULL,
    token text NOT NULL,
    kept_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (user_id, sid)
);
