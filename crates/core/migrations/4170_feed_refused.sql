-- Webhook calls that Brim refused, one row per GitHub or GitLab feed id. A row is made only for
-- an id that is, or was, a webhook feed of a server (the dashboard says which server). It holds a
-- count and a time, never anything from the call. `gone` is set when the feed is deleted, so the
-- calls of a webhook that is still set at the provider can still be shown to that server.
create table feed_refused (
    feed_id  bigint primary key,
    guild_id bigint not null,
    kind     text not null,
    label    text not null default '',
    why      text not null default '',
    n        integer not null default 0,
    gone     boolean not null default false,
    last_at  timestamptz,
    made_at  timestamptz not null default now()
);
create index feed_refused_guild on feed_refused (guild_id);
