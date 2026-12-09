-- A login made for web verification only works on the /verify page and ends after one hour.
alter table dash_session add column verify_only boolean not null default false;
