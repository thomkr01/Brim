-- One time for all MCP OAuth logins: a login made before `at` is refused. Secure my account and the
-- SSH steps for a stolen Discord account set it, so they end AI logins at once, not after 30 days.
create table mcp_logout (
    one boolean primary key default true check (one),
    at  timestamptz not null
);
grant select on mcp_logout to tommybot_mcp;
