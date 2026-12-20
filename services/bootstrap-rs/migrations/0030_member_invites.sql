-- A Jam or Blend somebody was asked to join by name. It goes away when they join or say no.
CREATE TABLE public.member_invites (
  id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
  user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  from_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  jam_id uuid REFERENCES public.jams(id) ON DELETE CASCADE,
  blend_id uuid REFERENCES public.blends(id) ON DELETE CASCADE,
  created_at timestamp with time zone DEFAULT now() NOT NULL,
  CONSTRAINT member_invites_one_place CHECK (num_nonnulls(jam_id, blend_id) = 1),
  UNIQUE (user_id, jam_id),
  UNIQUE (user_id, blend_id)
);
