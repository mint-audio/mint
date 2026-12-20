-- Other music apps a member signed in with their own password. Each is a session that can't be used
-- as a cookie, so resetting a password or signing out everywhere else ends it too.
CREATE TABLE public.subsonic_apps (
  session_id text PRIMARY KEY REFERENCES public.sessions(id) ON DELETE CASCADE,
  name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 60),
  password_enc text NOT NULL,
  last_used_at timestamptz
);
