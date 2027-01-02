Feature: Shop

  Scenario: Looking at a product
    Given the shop is open
    When I press "Look"
    Then I see "A lamp"

  Scenario: Buying leaves the page
    Given the shop is open
    When I press "Buy"
    Then I see "Thank you"

  Scenario: The server says hello
    Given the shop is open
    When I press "Greet"
    Then I see "Hello from the server"
