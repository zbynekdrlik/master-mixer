#!/bin/sh
# A sound that says nothing. What is said to it comes into the folder of the logs.
# The shell stays, so its own output is open until the end.
cat > "$3/heard"
