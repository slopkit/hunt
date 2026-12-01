@arith
Feature: Calculator

  Background:
    Given a calculator

  @smoke
  Scenario: Adding
    When I add 2 and 3
    Then the result is 5

  Scenario Outline: Multiplying <a> by <b>
    When I multiply <a> by <b>
    Then the result is <product>

    Examples:
      | a | b | product |
      | 2 | 3 | 6       |
      | 4 | 5 | 20      |

  Scenario: Notes from a doc string
    When I write the note:
      """
      hello hunt
      """
    Then the note has 10 characters
