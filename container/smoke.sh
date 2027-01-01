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
# Decode the indexed H.264 plate and evaluate the assembly's speed ramp.
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" \
    project still /usr/share/doc/ironshot/bloodshot/retime.json --at @rush -o rush.png
file "$tmp/rush.png" | grep -F 'PNG image data, 960 x 540'
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" \
    project sample /usr/share/doc/ironshot/bloodshot/events.json --clip assembly --events > "$tmp/events.json"
grep -Fq '"sample_48k":96096' "$tmp/events.json"
grep -Fq '"trimmed_out":["touch"]' "$tmp/events.json"
for study in pin weave; do
    docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" \
        project still "/usr/share/doc/ironshot/bloodshot/$study.json" --at 24 -o "$study.png"
    file "$tmp/$study.png" | grep -F 'PNG image data, 960 x 540'
done
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" \
    shader /usr/share/doc/ironshot/patina.glb --material Patina --channel roughness -o patina.png
file "$tmp/patina.png" | grep -F 'PNG image data, 512 x 512'
render /usr/share/doc/ironshot/patina.glb --clip 0 --gltf-camera 0 --frames 144 --at 60 -o control.png
test -s "$tmp/control.png"
for time in 0 3 6; do
    docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" \
        shader /usr/share/doc/ironshot/flux.glb --time "$time" -o "enamel-$time.png"
done
cmp "$tmp/enamel-0.png" "$tmp/enamel-6.png"
if cmp -s "$tmp/enamel-0.png" "$tmp/enamel-3.png"; then
    echo 'Expected the enamel to change at the midpoint' >&2
    exit 1
fi
render -o test.png
file "$tmp/test.png" | grep -F 'PNG image data, 128 x 72'
render /usr/share/doc/ironshot/coupling.glb --clip 0 --gltf-camera 0 --frames 144 --at 26 -o coupling.png
file "$tmp/coupling.png" | grep -F 'PNG image data, 128 x 72'
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" \
    project package /usr/share/doc/ironshot/bloodshot/edit.json -o bundle
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" project verify-package bundle
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" \
    project still bundle/film.json --at @finish --width 128 --height 72 -o finish.png
file "$tmp/finish.png" | grep -F 'PNG image data, 128 x 72'
test -s "$tmp/bundle/manifest.json"
printf 'v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n' > "$tmp/model.obj"
render model.obj --frames 4 -o turntable.gif
render model.obj --frames 8 --bake-motion -o orbit.glb
render orbit.glb --clip 0 --gltf-camera 0 --frames 8 --at 1 -o orbit.png
test -s "$tmp/orbit.png"
file "$tmp/turntable.gif" | grep -F 'GIF image data' | grep -F '128 x 72'
render --trace 4 --studio strip --denoise --transparent -o plate.exr
test -s "$tmp/plate.exr"
render --at 19 --studio strip --multilayer --trace 3 --lighting-passes --light-group Key=area:0 -o layers.exr
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" relight layers.exr -o light.html
grep -q 'DecompressionStream' "$tmp/light.html"
printf '%s\n' '{"tracks":[[{"plate":"layers.exr","relight":{"Key":[1.5,1,0.5]},"start":0,"end":1}]]}' > "$tmp/lights.json"
render --project lights.json -o relit.png
test -s "$tmp/relit.png"
printf '%s\n' '{"tracks":[[{"plate":"layers.exr","exr_pass":"ViewLayer.DiffCol","start":0,"end":1}]]}' > "$tmp/grade.json"
render --project grade.json -o composite.png
test -s "$tmp/composite.png"
printf '%s\n' '{"fps":25,"tracks":[[{"start":0,"end":4},{"start":2,"end":6,"demo":"planetary","transition":"wipe","camera_keys":[{"frame":0},{"frame":3,"zoom":1.3}]}]]}' > "$tmp/film.json"
render --project film.json --at 2 --limit 3 -o edit
test "$(find "$tmp/edit" -name '*.png' | wc -l)" -eq 3
render --trace 4 --guide 512 -o guided.png
test -s "$tmp/guided.png"
render --frames 3 --exr-sequence -o passes
test "$(find "$tmp/passes" -name '*.exr' | wc -l)" -eq 3
render --frames 3 --qa-report frames.jsonl -o frames
test "$(wc -l < "$tmp/frames.jsonl")" -eq 4
inspect() {
    docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" "$image" "$@"
}
inspect catalog Camera::fit --limit 1 | grep -F 'ironshot::Camera::fit'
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

# Use the same 96-frame digest as the Windows portable executable.
docker run --rm --user "$(id -u):$(id -g)" -v "$tmp:/data" --entrypoint ironshot-portable "$image" \
    --project /usr/share/doc/ironshot/showreel.json --width 320 --height 180 -o replay
test "$(find "$tmp/replay" -name '*.png' | wc -l)" -eq 96
sha256sum "$tmp"/replay/f*.png | cut -c1-64 | tr -d '\n' | sha256sum | cut -c1-64 \
    | grep -Fx e944d3d3347a20b42f3271b543addba023d67a73dedcbcf15565ddba0e529de1
