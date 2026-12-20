# mycli downloads a file, shows it, deletes it, and rejects a bad option.
Set Shell bash
Set Width 900
Set Height 400
Set FontSize 18
Set TypingSpeed 25ms

# Setup, squashed out of the recording.
Hide
Type "export PATH=$PWD/bin:$PATH; cd $(mktemp -d); clear"
Enter
Show

Type "mycli --download"
Enter
ExpectExit 0
Expect "saved out.txt"
Expect /\(\d+ bytes\)/

Type "cat out.txt"
Enter
Expect "hello from mycli"

Type "rm out.txt"
Enter
ExpectExit 0

Type "mycli --frobnicate"
Enter
ExpectExit 2
Expect "unknown option --frobnicate"
Sleep 1s
