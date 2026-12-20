-- Upgrades a database created from the original 0000_init baseline (sha256 412f75bb…)
-- to the current one, which was later extended in place. Additive only.
ALTER TABLE public.music_saved_albums ADD COLUMN artwork_url text;

CREATE TABLE public.jams (
	"id" uuid PRIMARY KEY DEFAULT gen_random_uuid() NOT NULL,
	"host_id" uuid NOT NULL,
	"name" text NOT NULL,
	"code" text NOT NULL,
	"guests_can_add" boolean DEFAULT true NOT NULL,
	"guests_can_control" boolean DEFAULT false NOT NULL,
	"current_entry_id" bigint,
	"playing" boolean DEFAULT false NOT NULL,
	"position_ms" bigint DEFAULT 0 NOT NULL,
	"position_at" timestamp with time zone DEFAULT now() NOT NULL,
	"revision" bigint DEFAULT 1 NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"last_activity_at" timestamp with time zone DEFAULT now() NOT NULL,
	"expires_at" timestamp with time zone NOT NULL,
	"ended_at" timestamp with time zone,
	CONSTRAINT "jams_code_unique" UNIQUE("code")
);

CREATE TABLE public.jam_members (
	"jam_id" uuid NOT NULL,
	"user_id" uuid NOT NULL,
	"role" text NOT NULL,
	"joined_at" timestamp with time zone DEFAULT now() NOT NULL,
	"left_at" timestamp with time zone,
	CONSTRAINT "jam_members_jam_id_user_id_pk" PRIMARY KEY("jam_id","user_id"),
	CONSTRAINT "jam_members_role_check" CHECK ("role" IN ('host','guest'))
);

CREATE TABLE public.jam_queue (
	"entry_id" bigserial PRIMARY KEY NOT NULL,
	"jam_id" uuid NOT NULL,
	"track_id" uuid NOT NULL,
	"added_by" uuid NOT NULL,
	"added_at" timestamp with time zone DEFAULT now() NOT NULL,
	"position" integer NOT NULL
);

ALTER TABLE public.jams ADD CONSTRAINT "jams_host_id_users_id_fk" FOREIGN KEY ("host_id") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_members ADD CONSTRAINT "jam_members_jam_id_jams_id_fk" FOREIGN KEY ("jam_id") REFERENCES public.jams("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_members ADD CONSTRAINT "jam_members_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_queue ADD CONSTRAINT "jam_queue_jam_id_jams_id_fk" FOREIGN KEY ("jam_id") REFERENCES public.jams("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_queue ADD CONSTRAINT "jam_queue_track_id_tracks_id_fk" FOREIGN KEY ("track_id") REFERENCES public.tracks("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.jam_queue ADD CONSTRAINT "jam_queue_added_by_users_id_fk" FOREIGN KEY ("added_by") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
CREATE UNIQUE INDEX "jam_members_one_active_jam_idx" ON public.jam_members USING btree ("user_id") WHERE "left_at" IS NULL;
CREATE INDEX "jam_members_jam_active_idx" ON public.jam_members USING btree ("jam_id") WHERE "left_at" IS NULL;
CREATE INDEX "jam_queue_jam_position_idx" ON public.jam_queue USING btree ("jam_id","position");
CREATE INDEX "jams_expiry_idx" ON public.jams USING btree ("expires_at") WHERE "ended_at" IS NULL;

CREATE TABLE public.blends (
	"id" uuid PRIMARY KEY DEFAULT gen_random_uuid() NOT NULL,
	"creator_id" uuid NOT NULL,
	"name" text NOT NULL,
	"code" text NOT NULL,
	"status" text DEFAULT 'pending' NOT NULL,
	"match_percent" integer,
	"shared_artists" jsonb DEFAULT '[]'::jsonb NOT NULL,
	"member_taste" jsonb DEFAULT '[]'::jsonb NOT NULL,
	"refreshed_at" timestamp with time zone,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"updated_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "blends_code_unique" UNIQUE("code"),
	CONSTRAINT "blends_status_check" CHECK ("status" IN ('pending','active')),
	CONSTRAINT "blends_match_percent_check" CHECK ("match_percent" IS NULL OR "match_percent" BETWEEN 0 AND 100)
);

CREATE TABLE public.blend_members (
	"blend_id" uuid NOT NULL,
	"user_id" uuid NOT NULL,
	"joined_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "blend_members_blend_id_user_id_pk" PRIMARY KEY("blend_id","user_id")
);

CREATE TABLE public.blend_tracks (
	"blend_id" uuid NOT NULL,
	"position" integer NOT NULL,
	"track_id" uuid NOT NULL,
	"source" text NOT NULL,
	"attributed_to" uuid[] DEFAULT '{}'::uuid[] NOT NULL,
	CONSTRAINT "blend_tracks_blend_id_position_pk" PRIMARY KEY("blend_id","position"),
	CONSTRAINT "blend_tracks_source_check" CHECK ("source" IN ('both','member','discovery'))
);

ALTER TABLE public.blends ADD CONSTRAINT "blends_creator_id_users_id_fk" FOREIGN KEY ("creator_id") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.blend_members ADD CONSTRAINT "blend_members_blend_id_blends_id_fk" FOREIGN KEY ("blend_id") REFERENCES public.blends("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.blend_members ADD CONSTRAINT "blend_members_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES public.users("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.blend_tracks ADD CONSTRAINT "blend_tracks_blend_id_blends_id_fk" FOREIGN KEY ("blend_id") REFERENCES public.blends("id") ON DELETE cascade ON UPDATE no action;
ALTER TABLE public.blend_tracks ADD CONSTRAINT "blend_tracks_track_id_tracks_id_fk" FOREIGN KEY ("track_id") REFERENCES public.tracks("id") ON DELETE cascade ON UPDATE no action;
CREATE UNIQUE INDEX "blends_one_pending_per_creator_idx" ON public.blends USING btree ("creator_id") WHERE "status" = 'pending';
CREATE INDEX "blend_members_user_idx" ON public.blend_members USING btree ("user_id","joined_at");
CREATE INDEX "blend_tracks_track_idx" ON public.blend_tracks USING btree ("track_id");
