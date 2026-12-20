CREATE TABLE public.listenbrainz_accounts (
  user_id uuid PRIMARY KEY REFERENCES public.users(id) ON DELETE CASCADE,
  username text NOT NULL,
  token_enc text NOT NULL,
  refused boolean NOT NULL DEFAULT false,
  failures integer NOT NULL DEFAULT 0,
  retry_at timestamptz
);

-- Plays still to be sent. Deleting a play, or disconnecting, takes it off the list.
CREATE TABLE public.listenbrainz_plays (
  event_id uuid PRIMARY KEY REFERENCES public.music_history(id) ON DELETE CASCADE,
  user_id uuid NOT NULL REFERENCES public.listenbrainz_accounts(user_id) ON DELETE CASCADE,
  listened_at timestamptz NOT NULL
);

CREATE INDEX listenbrainz_plays_user_idx ON public.listenbrainz_plays (user_id, listened_at);
