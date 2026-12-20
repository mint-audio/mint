-- Mint's assistant: what members said to it and what it did, and the help it reads from.
CREATE TABLE public.assistant_chats (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 80),
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);
CREATE INDEX assistant_chats_user_idx ON public.assistant_chats (user_id, updated_at DESC);

CREATE TABLE public.assistant_messages (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    chat_id uuid NOT NULL REFERENCES public.assistant_chats(id) ON DELETE CASCADE,
    -- A message as the model reads it.
    body jsonb NOT NULL CHECK (jsonb_typeof(body) = 'object'),
    created_at timestamp with time zone DEFAULT now() NOT NULL
);
CREATE INDEX assistant_messages_chat_idx ON public.assistant_messages (chat_id, id);

CREATE TABLE public.assistant_days (
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    day date DEFAULT CURRENT_DATE NOT NULL,
    messages integer DEFAULT 0 NOT NULL,
    PRIMARY KEY (user_id, day)
);

-- Articles written on this server. One with the name of an article that comes with Mint replaces it.
CREATE TABLE public.help_articles (
    slug text PRIMARY KEY CHECK (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$' AND char_length(slug) <= 60),
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 100),
    summary text DEFAULT ''::text NOT NULL CHECK (char_length(summary) <= 200),
    topic text NOT NULL CHECK (char_length(topic) BETWEEN 1 AND 40),
    body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 20000),
    published boolean DEFAULT false NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.help_votes (
    slug text NOT NULL,
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    helpful boolean NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (slug, user_id)
);

-- Questions the help had no answer to, and how often. Not who asked.
CREATE TABLE public.help_gaps (
    question text PRIMARY KEY CHECK (char_length(question) BETWEEN 2 AND 100),
    times integer DEFAULT 1 NOT NULL,
    last_at timestamp with time zone DEFAULT now() NOT NULL
);
