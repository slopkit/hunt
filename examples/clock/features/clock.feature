Feature: Clock Shifts
  A server started by `jetlag run` reports its own clock. A product-provided
  Clock Driver records what it was asked, standing in for a "set time" Step.

  Scenario: Shift past a 14-day Trial and back
    Given the server's clock is real time
    When the clock is shifted 15d
    Then the server's clock is 15 days ahead
    And the product Clock Driver was asked to shift "15d"
    When the clock advances 1d
    Then the server's clock is 16 days ahead

  Scenario: The previous Scenario's Clock Shift was reset
    Then the server's clock is real time
    And the product Clock Driver was reset

  @browser
  Scenario: The browser's clock moves with the server's
    Given a page is open
    Then the browser's clock is 0 days ahead
    When the clock is shifted 15d
    Then the browser's clock is 15 days ahead
    When the page is reloaded
    Then the browser's clock is 15 days ahead
    When the clock advances 1d
    Then the browser's clock is 16 days ahead
    And the server's clock is 16 days ahead

  @browser
  Scenario: A page opened after the Clock Shift, and a frozen clock
    When the clock is shifted 30d
    And a page is open
    Then the browser's clock is 30 days ahead
    When the clock freezes at "2030-01-01T00:00:00.000Z"
    Then the page shows "2030-01-01T00:00:00.000Z" twice
    When the clock advances 1d
    Then the page shows "2030-01-02T00:00:00.000Z" twice
