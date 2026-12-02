@parallel
Feature: Parallel workers
  Several Step Hosts run at once, but a Scenario tagged controlled
  holds the whole Environment and runs alone.

  Scenario: First sleeper
    When I work for 300 ms
    Then I saw at most the other workers

  Scenario: Second sleeper
    When I work for 300 ms
    Then I saw at most the other workers

  Scenario: Third sleeper
    When I work for 300 ms
    Then I saw at most the other workers

  @controlled
  Scenario: Shift the clock alone
    When I work for 300 ms
    Then I was the only Scenario running

  Scenario: Fourth sleeper
    When I work for 300 ms
    Then I saw at most the other workers

  @controlled
  Scenario: Hold the Environment alone
    When I work for 300 ms
    Then I was the only Scenario running
