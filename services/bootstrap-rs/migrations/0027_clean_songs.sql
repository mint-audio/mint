-- Members who only get clean songs.
ALTER TABLE public.users ADD COLUMN clean_only boolean DEFAULT false NOT NULL;
