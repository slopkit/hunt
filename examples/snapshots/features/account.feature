Feature: Data Snapshots
  Scenario: An Account as the API returns it
    Given an Account "Ada" signs up
    Then the Account matches its Snapshot
    And the Account's plan matches the Snapshot "plan"
    And the Account's plan and limits match the inline Snapshot
    And the Scenario reached the "dashboard" Screen in state "trial-active"
