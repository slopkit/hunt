Feature: Read-only Data Source
  Steps read the product's database with ctx.db, and cannot change it.

  Scenario: Reading rows with parameters
    When I query "select id, name, plan, meta, active from users where plan = $1 order by id" with "paid"
    Then I get these names: Grace, Linus
    And the rows match the Snapshot
    When I query "select count(*)::int as n from users where id = $1 or name = $2" with 1 and "Grace"
    Then the count is 2
    When I query "select name from users where meta is not distinct from $1" with null
    Then I get these names: Grace

  Scenario: Views, joins and CTEs are queries too
    When I query "with p as (select * from paid_users) select count(*)::int as n from p" with no parameters
    Then the count is 2

  Scenario Outline: Writes are refused
    When I try to query "<sql>"
    Then it is refused with "<reason>"
    And the users are unchanged

    Examples:
      | sql                                                                   | reason                          |
      | insert into users (name) values ('Mallory')                           | takes queries only              |
      | update users set plan = 'paid'                                        | takes queries only              |
      | delete from users                                                     | takes queries only              |
      | drop table users                                                      | takes queries only              |
      | truncate users                                                        | takes queries only              |
      | commit                                                                | takes queries only              |
      | select 1; delete from users                                           | syntax error                    |
      | with d as (delete from users returning *) select count(*) from d      | must be at the top level        |
      | with i as (insert into users (name) values ('M') returning *) select * from i | must be at the top level |
      | select set_config('transaction_read_only', 'off', false)              | read-write mode must be set     |
      | select nextval('users_id_seq')                                        | permission denied               |
