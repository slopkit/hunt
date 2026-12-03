Feature: Sign-up

  Scenario: Signing up lands on the welcome Screen
    Given the app is open
    Then they see the "sign-up" Screen
    When I sign up as "Ada"
    Then they see the "welcome" Screen in state "signed-in"

  Scenario: The pricing page
    Given the app is open at "/pricing"
    Then they see the "pricing" Screen
