#!/bin/sh
set -eu
if [ "$#" -eq 1 ] && [ "$1" = serve ]; then
    exec nginx -g 'daemon off;'
fi
exec ironshot "$@"
