# Parse only fixed trace records from the pinned listener. Output no trace text.
BEGIN { phase = "load-settings"; type = "unknown"; status = "000" }

/^\[[0-9TZ: -]+ INFO (BrokerMessageListener|MessageListener)\] (Loading Credentials|Attempt to create session\.)$/ {
  phase = "session"
}
/^\[[0-9TZ: -]+ INFO [A-Za-z.]+\] Runner OAuth token has been revoked\./ {
  phase = "session"
  type = "TaskAgentAccessTokenExpiredException"
}
/^\[[0-9TZ: -]+ INFO [A-Za-z.]+\] Hosted runner has been deprovisioned\./ {
  phase = "session"
  type = "HostedRunnerDeprovisionedException"
}

/^\[[0-9TZ: -]+ (ERR  |CRIT )[A-Za-z.]+\] [A-Za-z.]+Exception([: ]|$)/ || /^ *---> [A-Za-z.]+Exception([: ]|$)/ {
  line = $0
  sub(/^(\[[^]]+\] | *---> )/, "", line)
  type = line
  sub(/[^A-Za-z.].*$/, "", type)
  if (line ~ /Name or service not known|No such host is known|Temporary failure in name resolution|nodename nor servname provided/) {
    phase = "network-name"
  }
  if (match(line, /Response status code does not indicate success: [1-5][0-9][0-9]/)) {
    status = substr(line, RSTART + RLENGTH - 3, 3)
  }
}

/^\[[0-9TZ: -]+ (INFO|WARN|ERR ) [A-Za-z.]+\] (HTTP status code|Http response code): [1-5][0-9][0-9]([^0-9]|$)/ {
  line = $0
  sub(/^.*\] (HTTP status code|Http response code): /, "", line)
  status = substr(line, 1, 3)
}

END {
  if (type !~ /^[A-Za-z.]+Exception$/ && type != "Exception") type = "unknown"
  printf "Runner early exit phase=%s exception=%s http=%s\n", phase, type, status
}
