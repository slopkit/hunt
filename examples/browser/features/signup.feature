Feature: Sign-up in the browser

  Scenario: Signing up shows a welcome and traces the request
    Given the sign-up page is open
    When I sign up as "Ada"
    Then I see "Welcome, Ada"
    And the sign-up request carried the trace of the Step that clicked
    And I take a screenshot

  Scenario: Every browser call
    Given the sign-up page is open
    When I use every kind of target
    Then a Screen shows the page and leaves it as it was
    And the page can be read, measured and audited
