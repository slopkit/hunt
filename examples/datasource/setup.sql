-- Run as a superuser on an empty database. `scripts/test-datasource.sh` does.
create table users (id serial primary key, name text not null, plan text not null default 'trial', meta jsonb, active boolean not null default true);
insert into users (name, plan, meta) values ('Ada', 'trial', '{"seats": 3}'), ('Grace', 'paid', null), ('Linus', 'paid', '{"seats": 10}');
create view paid_users as select id, name from users where plan = 'paid';

-- The role Hunt should use: SELECT and nothing else.
create role hunt_ro login;
grant usage on schema public to hunt_ro;
grant select on all tables in schema public to hunt_ro;
revoke create on schema public from public;

-- Roles Hunt must refuse, one reason each.
create role hunt_rw login;              -- table privileges
grant usage on schema public to hunt_rw;
grant select, insert, update, delete on users to hunt_rw;
grant usage, update on sequence users_id_seq to hunt_rw;
create role hunt_col login;             -- UPDATE on one column only
grant usage on schema public to hunt_col;
grant select on all tables in schema public to hunt_col;
grant update (name) on users to hunt_col;
create role hunt_trunc login;           -- TRUNCATE only
grant usage on schema public to hunt_trunc;
grant select, truncate on users to hunt_trunc;
create role hunt_seq login;             -- UPDATE on a sequence only
grant usage on schema public to hunt_seq;
grant select on all tables in schema public to hunt_seq;
grant update on sequence users_id_seq to hunt_seq;
create role hunt_all login;             -- membership in a built-in role
grant pg_write_all_data to hunt_all;
create role hunt_create login;          -- may create objects
grant usage, create on schema public to hunt_create;
grant select on all tables in schema public to hunt_create;
create role hunt_super login superuser;
