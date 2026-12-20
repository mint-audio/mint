-- Sign in with Mint: other apps ask members for access, and Mint is the OAuth 2 and OpenID Connect provider.
-- Secrets, codes and tokens are only ever stored as SHA-256 hashes.
CREATE TABLE public.oauth_clients (
    id text PRIMARY KEY,
    -- NULL for apps that registered themselves.
    owner_id uuid REFERENCES public.users(id) ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 60),
    homepage text,
    redirect_uris text[] NOT NULL CHECK (cardinality(redirect_uris) BETWEEN 1 AND 10),
    -- NULL for apps that can't keep a secret; those must use PKCE.
    secret_hash text,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);
CREATE INDEX oauth_clients_owner_idx ON public.oauth_clients (owner_id);

-- One row for each app a member let in. Deleting it ends everything the app holds.
CREATE TABLE public.oauth_grants (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    client_id text NOT NULL REFERENCES public.oauth_clients(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    scopes text[] NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_used_at timestamp with time zone,
    UNIQUE (client_id, user_id)
);
CREATE INDEX oauth_grants_user_idx ON public.oauth_grants (user_id);

CREATE TABLE public.oauth_codes (
    code_hash text PRIMARY KEY,
    grant_id uuid NOT NULL REFERENCES public.oauth_grants(id) ON DELETE CASCADE,
    redirect_uri text NOT NULL,
    scopes text[] NOT NULL,
    challenge text,
    nonce text,
    expires_at timestamp with time zone NOT NULL,
    used_at timestamp with time zone
);
CREATE INDEX oauth_codes_grant_idx ON public.oauth_codes (grant_id);

CREATE TABLE public.oauth_tokens (
    token_hash text PRIMARY KEY,
    grant_id uuid NOT NULL REFERENCES public.oauth_grants(id) ON DELETE CASCADE,
    refresh boolean NOT NULL,
    scopes text[] NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    -- A refresh token works once; using it again long after ends the grant's tokens.
    used_at timestamp with time zone
);
CREATE INDEX oauth_tokens_grant_idx ON public.oauth_tokens (grant_id);
CREATE INDEX oauth_tokens_expiry_idx ON public.oauth_tokens (expires_at);

-- Signs ID tokens. Made on first use.
CREATE TABLE public.oauth_key (
    only_one boolean DEFAULT true PRIMARY KEY CHECK (only_one),
    kid text NOT NULL,
    private_key bytea NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);
