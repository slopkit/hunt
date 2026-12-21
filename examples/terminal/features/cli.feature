Feature: mycli

  Scenario: Downloading a file
    When I play the tape "tapes/download.tape"
    Then the command "mycli --download" printed "saved out.txt"
