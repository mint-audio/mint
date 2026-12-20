-- People without an account can add songs to a Jam by its code. Jams already going on keep their guest list.
ALTER TABLE public.jams ADD COLUMN visitors_can_add boolean DEFAULT false NOT NULL;
ALTER TABLE public.jams ALTER COLUMN visitors_can_add SET DEFAULT true;
-- The name a visitor typed; added_by is then the host who let them in.
ALTER TABLE public.jam_queue ADD COLUMN visitor_name text;
