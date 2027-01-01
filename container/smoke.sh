#!/usr/bin/env bash
set -euo pipefail
image=${1:?pass an image reference}
tmp=$(mktemp -d)
server=$(docker run -d -p 127.0.0.1::8080 "$image")
trap 'docker rm -f "$server" >/dev/null; rm -rf "$tmp"' EXIT
port=$(docker port "$server" 8080/tcp)
curl -fsS --retry 8 --retry-delay 1 --retry-connrefused "http://$port/" -o "$tmp/index.html" || {
    docker logs "$server"
    exit 1
}
cmp dist/ironshot.html "$tmp/index.html"
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" --width 128 --height 72 -o test.png
file "$tmp/test.png" | grep -F 'PNG image data, 128 x 72'
