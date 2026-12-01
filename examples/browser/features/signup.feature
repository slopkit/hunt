Feature: Sign-up in the browser

  Scenario: Signing up shows a welcome and traces the request
    Given the sign-up page is open
    When I sign up as "Ada"
    Then I see "Welcome, Ada"
    And the sign-up request carried the trace of the Step that clicked
    And I take a screenshot
