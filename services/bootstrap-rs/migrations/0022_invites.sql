-- One-use links that let someone join without waiting for approval. Only a hash of the link is kept.
CREATE TABLE public.invites (
  token_hash text PRIMARY KEY,
  created_by uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  expires_at timestamp with time zone NOT NULL
);
