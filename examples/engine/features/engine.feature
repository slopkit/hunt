Feature: Reaching the engine behind the browser API

  Scenario: Playwright works in the tab that Hunt shows
    Given a page made of web components
    When Playwright answers a request of the page and presses a button in a shadow root
    Then Hunt's browser calls see the result
    And the request carried the trace of the Step that pressed it

  Scenario: A dark phone, before and after Playwright is there
    Given a page made of web components
    When the page is shown on a dark phone
    Then the page and Playwright agree that it is a dark phone
    When the page is shown on a light desktop
    Then the page and Playwright agree that it is a light desktop

  Scenario: A Screen that is different every time
    Given a page made of web components
    Then the Screen is kept without a Snapshot
    And a mask hides what is in a shadow root, and gives it back
    And a mask gives an element back with everything inside it

  @broken
  Scenario: An After hook that fails
    Given a page made of web components

  @broken
  Scenario: An After hook that fails when there is no Step
