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
