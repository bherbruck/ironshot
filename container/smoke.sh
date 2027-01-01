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
render --frames 3 --exr-sequence -o passes
test "$(find "$tmp/passes" -name '*.exr' | wc -l)" -eq 3
render --frames 3 --qa-report frames.jsonl -o frames
test "$(wc -l < "$tmp/frames.jsonl")" -eq 4
inspect() {
    docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" "$@"
}
inspect measure test.png test.png --max-mae 0 | grep -F '"pass":true'
inspect qa frames --loop | grep -F '"pass":true'
render --frames 4 --shard 2/2 -o split
test -s "$tmp/split/f000001.png"
test ! -e "$tmp/split/f000000.png"
render --frames 4 --resume -o split
test "$(find "$tmp/split" -name '*.png' | wc -l)" -eq 4
cmp "$tmp/split/f000000.png" "$tmp/test.png"
render --frames 3 --hevc -o test.mp4
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" --entrypoint ffprobe "$image" \
    -v error -select_streams v:0 -show_entries stream=codec_name,nb_frames \
    -of csv=p=0 /data/test.mp4 | grep -Fx 'hevc,3'

docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" --entrypoint ffmpeg "$image" \
    -v error -f lavfi -i anullsrc=r=44100:cl=mono -t 0.1 /data/silence.wav
printf '%s\n' '{"tracks":[[{"start":0,"end":13,"orbit":[0,30]}]]}' > "$tmp/edit.json"
render --project edit.json --at 1 --audio silence.wav --lufs -16 -o mix.mp4
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" --entrypoint ffprobe "$image" \
    -v error -select_streams a:0 -show_entries stream=codec_name,sample_rate,channels,duration \
    -of csv=p=0 /data/mix.mp4 | grep -Fx 'aac,48000,2,0.500000'
