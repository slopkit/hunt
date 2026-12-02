@broken
Feature: Steps that do not pass

  Scenario: A failing Step skips the rest
    Given a basket
    Then the basket costs 99
    And the basket has nothing

  Scenario: An undefined Step
    When I do something nobody defined

  Scenario: An ambiguous Step
    When I add "Fig" at 5
    Then the basket costs 5
    And I do something ambiguous
