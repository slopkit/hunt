Feature: Payment provider Stubs

  The "product" here is the Step's own HTTPS call to api.stripe.com through
  Decoy's proxy. Each Scenario's Stub only answers that Scenario's requests.

  Scenario: A declined card
    Given the payment provider declines cards
    When I charge a card
    Then the charge is declined
    And the payment provider was called once

  Scenario: An accepted card
    Given the payment provider accepts cards
    When I charge a card
    Then the charge succeeds

  Scenario: A Handler Stub decides by code
    Given the payment provider decides by code
    When I charge a card
    Then the charge succeeds
    When I charge a large amount
    Then the charge is declined

  Scenario: Requests without this Scenario's baggage are not stubbed
    Given the payment provider accepts cards
    When I charge a card without trace context
    Then Decoy refuses the charge
