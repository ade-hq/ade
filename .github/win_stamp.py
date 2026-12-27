# Puts the wall clock in ms before each line.
import sys, time
for line in sys.stdin.buffer:
    sys.stdout.buffer.write(b"%d " % int(time.time() * 1000) + line)
    sys.stdout.buffer.flush()
