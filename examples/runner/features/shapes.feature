# language: en
@shapes
Feature: Every Gherkin shape
  Covers what Cucumber Messages must describe: Backgrounds, Rules, Outlines,
  tables, doc strings and both kinds of Step definition.

  Background:
    Given a basket

  @one
  Scenario: A table and a doc string
    When I add the items:
      | item  | price |
      | Apple | 3     |
      | Pear  | 4     |
    And I note:
      """
      two fruits
      """
    Then the basket costs 7

  Rule: Prices
    Background:
      Given the basket is empty

    @rule-tag
    Scenario Outline: Price of <item>
      When I add "<item>" at <price>
      Then the basket costs <price>

      @fruit
      Examples: Fruit
        | item  | price |
        | Apple | 3     |
        | Pear  | 4     |

      Examples: Other
        | item | price |
        | Nut  | 1     |
