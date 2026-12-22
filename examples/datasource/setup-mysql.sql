-- Run as root. `scripts/test-datasource-mysql.sh` does. Passwords are for the test only.
create database hunt_test character set utf8mb4;
use hunt_test;
create table users (id int auto_increment primary key, name varchar(100) not null, plan varchar(20) not null default 'trial', active boolean not null default true);
insert into users (name, plan) values ('Ada', 'trial'), ('Grace', 'paid'), ('Linus', 'paid');
create table kinds (
  big bigint unsigned, price decimal(10, 2), ratio float, exact double, day date, moment datetime(3), stamp timestamp null,
  span time, doc json, raw varbinary(8), bits bit(3), word varchar(20), nothing int
);
set time_zone = '+02:00';
insert into kinds values (18446744073709551615, 12.50, 0.1, 0.25, '2030-01-02', '2030-01-02 03:04:05.250',
  '2030-01-02 05:04:05', '-26:30:00', '{"seats": 3}', x'00ff', b'101', 'żółw', null);
delimiter //
create function add_user(n varchar(100)) returns int deterministic modifies sql data
begin
  insert into users (name) values (n);
  return 1;
end//
delimiter ;

-- The account Hunt should use: SELECT and nothing else.
create user hunt_ro identified by 'pw';
grant select, show view on hunt_test.* to hunt_ro;
-- SELECT through a role is fine too.
create role reader;
grant select on hunt_test.* to reader;
create user hunt_reader identified by 'pw';
grant reader to hunt_reader;

-- Accounts Hunt must refuse, one reason each.
create user hunt_rw identified by 'pw';
grant select on hunt_test.* to hunt_rw;
grant insert, update, delete, drop on hunt_test.users to hunt_rw;
grant create, execute on hunt_test.* to hunt_rw;
create user hunt_col identified by 'pw';         -- UPDATE on one column only
grant select on hunt_test.* to hunt_col;
grant update (name) on hunt_test.users to hunt_col;
create user hunt_exec identified by 'pw';        -- a routine may write
grant select, execute on hunt_test.* to hunt_exec;
create role writer;                              -- through a role
grant select, delete on hunt_test.users to writer;
create user hunt_role identified by 'pw';
grant select on hunt_test.* to hunt_role;
grant writer to hunt_role;
create role outer_role;                          -- through a role's role
grant writer to outer_role;
create user hunt_nested identified by 'pw';
grant select on hunt_test.* to hunt_nested;
grant outer_role to hunt_nested;
create user hunt_super identified by 'pw';
grant all privileges on *.* to hunt_super with grant option;
