-- A member's photo, made small by Mint. `token` is its address, so a new photo is never mistaken for the old one.
CREATE TABLE public.user_photos (
  user_id uuid PRIMARY KEY REFERENCES public.users(id) ON DELETE CASCADE,
  token uuid DEFAULT gen_random_uuid() NOT NULL UNIQUE,
  image bytea NOT NULL
);
-- Members who let the others see what they are playing, and join in.
ALTER TABLE public.users ADD COLUMN share_listening boolean DEFAULT false NOT NULL;
