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
render() {
    docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" --width 128 --height 72 "$@"
}
render -o test.png
file "$tmp/test.png" | grep -F 'PNG image data, 128 x 72'
printf 'v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n' > "$tmp/model.obj"
render model.obj --frames 4 -o turntable.gif
file "$tmp/turntable.gif" | grep -F 'GIF image data' | grep -F '128 x 72'
render --trace 4 --studio strip --denoise --transparent -o plate.exr
test -s "$tmp/plate.exr"
render --frames 3 --hevc -o test.mp4
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" --entrypoint ffprobe "$image" \
    -v error -select_streams v:0 -show_entries stream=codec_name,nb_frames \
    -of csv=p=0 /data/test.mp4 | grep -Fx 'hevc,3'
