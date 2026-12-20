-- What a Mint that sells memberships offers, who has which, and what everybody agreed to.
-- All of it stays empty unless `[billing]` is on in the launcher; the legal pages also work without.
CREATE TABLE public.billing_settings (
  one boolean DEFAULT true PRIMARY KEY CHECK (one),
  -- Business name, address, country, currency and the words on the landing page.
  data jsonb DEFAULT '{}'::jsonb NOT NULL,
  -- Ids of what Mint keeps at Stripe besides plans and offers.
  stripe jsonb DEFAULT '{}'::jsonb NOT NULL,
  -- Since when sign-ups are sold; null while they aren't. Accounts from before keep everything.
  opened_at timestamptz
);

CREATE TABLE public.plans (
  id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
  name text NOT NULL,
  blurb text DEFAULT '' NOT NULL,
  badge text DEFAULT '' NOT NULL,
  -- Extra lines for its card; what the perks allow is listed by itself.
  points text[] DEFAULT '{}'::text[] NOT NULL,
  quality text DEFAULT 'best' NOT NULL CHECK (quality IN ('small','standard','best')),
  -- {downloads, mix, sing, videos, assistant}: true where it is included.
  perks jsonb DEFAULT '{}'::jsonb NOT NULL,
  month_cents integer CHECK (month_cents >= 0),
  year_cents integer CHECK (year_cents > 0),
  trial_days integer DEFAULT 0 NOT NULL CHECK (trial_days BETWEEN 0 AND 90),
  position integer DEFAULT 0 NOT NULL,
  highlighted boolean DEFAULT false NOT NULL,
  state text DEFAULT 'draft' NOT NULL CHECK (state IN ('draft','open','closed')),
  -- {product, currency, month, month_cents, year, year_cents}
  stripe jsonb DEFAULT '{}'::jsonb NOT NULL,
  created_at timestamptz DEFAULT now() NOT NULL
);

CREATE TABLE public.offers (
  id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
  code text NOT NULL,
  title text NOT NULL,
  percent integer NOT NULL CHECK (percent BETWEEN 1 AND 100),
  -- For how many months; null = the first payment only.
  months integer CHECK (months BETWEEN 1 AND 36),
  plan_ids uuid[] DEFAULT '{}'::uuid[] NOT NULL,
  -- 'all' is shown to everybody, 'back' to people whose membership ended, 'stay' while cancelling, 'code' to nobody.
  audience text DEFAULT 'all' NOT NULL CHECK (audience IN ('all','back','stay','code')),
  ends_at timestamptz,
  max_uses integer CHECK (max_uses > 0),
  uses integer DEFAULT 0 NOT NULL,
  live boolean DEFAULT true NOT NULL,
  coupon text,
  created_at timestamptz DEFAULT now() NOT NULL
);
CREATE UNIQUE INDEX offers_code_idx ON public.offers (upper(code));

-- One per member who ever paid or was given a plan. Who has none is on the free plan, if there is one.
CREATE TABLE public.memberships (
  user_id uuid PRIMARY KEY REFERENCES public.users(id) ON DELETE CASCADE,
  plan_id uuid REFERENCES public.plans(id),
  kind text NOT NULL CHECK (kind IN ('stripe','gift')),
  status text NOT NULL CHECK (status IN ('none','trialing','active','past_due','ended')),
  every text CHECK (every IN ('month','year')),
  cents integer,
  customer text UNIQUE,
  subscription text UNIQUE,
  item text,
  -- Paid until; null for a gift without an end.
  ends_at timestamptz,
  cancelling boolean DEFAULT false NOT NULL,
  trialed boolean DEFAULT false NOT NULL,
  late_since timestamptz,
  offer_id uuid REFERENCES public.offers(id) ON DELETE SET NULL,
  checked_at timestamptz DEFAULT now() NOT NULL,
  created_at timestamptz DEFAULT now() NOT NULL
);
CREATE INDEX memberships_plan_idx ON public.memberships (plan_id, status);

-- Every message from Stripe counts once.
CREATE TABLE public.billing_events (
  id text PRIMARY KEY,
  kind text NOT NULL,
  at timestamptz DEFAULT now() NOT NULL
);
-- How many people get how far, without who.
CREATE TABLE public.billing_days (
  day date NOT NULL,
  step text NOT NULL,
  n integer DEFAULT 0 NOT NULL,
  PRIMARY KEY (day, step)
);

-- Published versions never change, so an acceptance always points at the exact words.
CREATE TABLE public.legal_documents (
  kind text NOT NULL CHECK (kind IN ('terms','privacy','refunds','copyright','cookies')),
  version integer NOT NULL,
  body text NOT NULL,
  -- Whether everybody has to agree again before they go on.
  ask boolean DEFAULT true NOT NULL,
  published_at timestamptz DEFAULT now() NOT NULL,
  published_by uuid REFERENCES public.users(id) ON DELETE SET NULL,
  PRIMARY KEY (kind, version)
);
CREATE TABLE public.legal_acceptances (
  user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  kind text NOT NULL,
  version integer NOT NULL,
  -- Where it was: 'web', 'app' or 'signup'.
  place text NOT NULL,
  accepted_at timestamptz DEFAULT now() NOT NULL,
  PRIMARY KEY (user_id, kind, version),
  FOREIGN KEY (kind, version) REFERENCES public.legal_documents(kind, version)
);
