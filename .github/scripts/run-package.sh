#!/bin/sh
# A cargo runner (target.<triple>.runner) that executes the test programs of one package and
# passes over all others, so that a build of the whole workspace can be tested in part: a build
# of the package alone would select other features of its dependencies and compile them again.
#
#   RUN_PACKAGE         the package; cargo names the program's own in CARGO_PKG_NAME
#   RUN_PACKAGE_MARKER  a file that gets one line for every program started. The caller checks
#                       it: a run in which nothing matched ends green too.
set -eu
: "${RUN_PACKAGE:?}" "${RUN_PACKAGE_MARKER:?}"
if [ "${CARGO_PKG_NAME:-}" != "$RUN_PACKAGE" ]; then
    echo "run-package.sh: passed over (package ${CARGO_PKG_NAME:-unknown})"
    exit 0
fi
printf '%s\n' "$1" >>"$RUN_PACKAGE_MARKER"
exec "$@"
