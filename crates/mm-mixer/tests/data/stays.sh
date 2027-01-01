#!/bin/sh
# In place of the mixer's sound, for the tests of the server: it says nothing any more, and
# does not end either, as one does that a driver holds. Its number comes into the folder of
# the logs.
echo $$ > "$3/process"
exec sleep 30 >&-
