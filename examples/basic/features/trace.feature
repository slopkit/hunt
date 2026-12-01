Feature: Trace context

  Every request a Step makes through ctx.fetch carries that Step's
  traceparent and baggage, so the product's telemetry, Decoy and Stalker can
  tell which Scenario and Step caused it.

  Scenario: A Step's request carries its trace context
    Given an echo server
    When I call the echo server with baggage "tenant=acme"
    Then the echo server saw this Scenario's trace context
    And the echo server saw the baggage entry "tenant=acme"
