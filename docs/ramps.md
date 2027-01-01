# Forward speed ramps

Use a Bloodshot v1 clip's `ramp` to retime a constant-rate movie or a numbered
image sequence at the project rate. This example uses ten source pictures
numbered 0 through 9.

```json
{
  "version": 1,
  "size": [1280, 720],
  "rate": "30000/1001",
  "media": {
    "shot": {
      "type": "image_sequence",
      "pattern": "frame%03d.png",
      "frame_origin": 0,
      "count": 10,
      "rate": "30000/1001"
    }
  },
  "clips": [{
    "id": "a", "src": "shot", "track": 0, "at": 0,
    "in": 1, "duration": 5, "audio": false,
    "ramp": {
      "offset": 1,
      "keys": [
        {"at": 0, "speed": "1/2", "hold": true},
        {"at": 2, "speed": "1"},
        {"at": 6, "speed": "3"}
      ]
    }
  }]
}
```

Save the project as `shot.json` alongside the pictures. Run
`ironshot project still shot.json --at f2 -o still.png` to see picture 3.

| Output frame | Curve boundary | Exact source position | Picture |
| --- | --- | --- | --- |
| 0 | 1 | 1.5 | 1 |
| 1 | 2 | 2 | 2 |
| 2 | 3 | 3.25 | 3 |
| 3 | 4 | 5 | 5 |
| 4 | 5 | 7.25 | 7 |
| End | 6 | 10 | Excluded |

The clock starts at `in`. Each interval of length *L* with speeds *u* and *v*
advances the source by `u*x + (v-u)*x²/(2*L)` at local position *x*.
A key with `hold: true` keeps its outgoing speed constant until the next key.
The Rust clock integrates exact fractions, then rounds the source position
down to a picture index. All shutter samples use that picture. Seeking in
any order gives the same result.

To trim the front, advance `ramp.offset` and shorten `duration`. Leave
`in` and every key unchanged. The offset defaults to zero. The final key
must reach at least `offset + duration`, and the entire curve must fit in
the source, including portions hidden by a trim.

## Input limits

* Supply 2 to 256 keys. Each `at` is a strictly increasing integer frame
  boundary starting at 0, up to 2,147,483,647.
* Write speeds as positive integer or fraction strings in the inclusive
  range `"1/16"` through `"16"`. Each part has at most nine digits. The
  reduced denominator cannot exceed 1,000,000. Simplify fractions if the
  common scale or position exceeds the signed 64-bit clock.
* Keep video enabled, omit the scalar `speed` and use the default time clock.
  Use a scalar speed for freeze or reverse playback.
* Set `audio: false` for silent footage. For a movie with sound, use
  `audio: true` together with `"sound": "varispeed"` inside the ramp.
  The mixer receives unrounded source times at output frame boundaries.
  Its interpolation between boundaries can differ from a sample-by-sample
  quadratic retime. Audio sample offsets cannot be combined with ramps.
