#!/bin/bash
# Supervisor entry point for cfsolve-server. Sources /opt/cfsolve/env (mode 600: it holds the
# bearer token) and execs the binary, so the token is neither on the command line nor in the
# supervisor config, and supervisor's stop signal reaches the server directly.
set -eu
set -a
. /opt/cfsolve/env
set +a
exec /opt/cfsolve/cfsolve-server
