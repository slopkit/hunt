Feature: Accounts
  The same Step definitions serve Scenarios and Explorations.

  Scenario: Add up
    Given an Account "Ada"
    When I add 2 and 3
    Then the sum is 5
