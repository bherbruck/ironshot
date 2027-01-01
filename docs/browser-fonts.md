# Browser title fonts

The offline viewer embeds three unmodified DejaVu 2.37 TrueType faces. The Rust title renderer receives font bytes directly. A title can therefore use the bundled faces without a network request or a browser font installation.

| Font | Weight | Bundled file |
|---|---|---|
| `system` or omitted | `light`, `regular`, `medium` | [DejaVu Sans](../web/fonts/DejaVuSans.ttf) |
| `system` | `semibold`, `bold` | [DejaVu Sans Bold](../web/fonts/DejaVuSans-Bold.ttf) |
| `tabular` | `regular` | [DejaVu Sans](../web/fonts/DejaVuSans.ttf) |
| `mono` | `regular` | [DejaVu Sans Mono](../web/fonts/DejaVuSansMono.ttf) |

The default weight is `regular`. The tabular preset uses the same face as regular text. The title shaper selects tabular figures and disables kerning for that preset.

## Matching a native title

Native system fonts vary by installation. In particular, the browser uses regular DejaVu Sans for `light`, while a native installation may select ExtraLight. For reproducible file-based projects, use the same explicit TrueType file, font digest, text, size and layout settings in both renderers. Omit `weight` when supplying a font file. The native renderer rounds certain built-in font metrics differently from file-based font metrics, so keep the selection method consistent.

An example text media entry uses the bold face next to the project JSON.

```json
{
  "type": "text",
  "text": "PLATE 04",
  "size": 42,
  "font": "DejaVuSans-Bold.ttf",
  "font_sha256": "5c1247acef7f2b8522a31742c76d6adcb5569bacc0be7ceaa4dc39dd252ce895"
}
```

## Provenance and redistribution

The three files in [web/fonts](../web/fonts/) are byte-identical to the Linux reference fonts from `fonts-dejavu-core` 2.37-8. They retain the Bitstream Vera copyright and trademark notices, the Arev attribution to Tavmjong Bah and the public-domain DejaVu changes. The complete [upstream 2.37 license](https://github.com/dejavu-fonts/dejavu-fonts/blob/version_2_37/LICENSE) is included in [LICENSE.txt](../web/fonts/LICENSE.txt). Keep those notices with copies of the fonts, including the standalone viewer. The license permits bundling them with software and prohibits selling the fonts by themselves. See the [DejaVu license page](https://dejavu-fonts.github.io/License.html) for modification and naming conditions.

| File | Bytes | SHA-256 |
|---|---:|---|
| DejaVuSans.ttf | 759720 | `ae7b7855e115a5966d8b1b3f80f254ccc117ec86f9965e202ee2940453837280` |
| DejaVuSans-Bold.ttf | 708920 | `5c1247acef7f2b8522a31742c76d6adcb5569bacc0be7ceaa4dc39dd252ce895` |
| DejaVuSansMono.ttf | 343140 | `c805f9436dbc268644c1d9584f01a601a653e028e08fd74b9b949f6cf8304d88` |

## Verify the embedded bytes with Node

Save the following snippet as `verify-fonts.mjs` and run `node verify-fonts.mjs` from the repository root. This exercises the plain script and its three build substitutions independently of WebAssembly. `FilmFonts.bundled(name, weight)` caches each decoded `Uint8Array`. Treat these arrays as read-only and copy them before transferring their buffers to another thread.

```js
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

let js = readFileSync("web/fonts.js", "utf8");
const files = [
  ["REGULAR", "DejaVuSans.ttf", "system", "regular"],
  ["BOLD", "DejaVuSans-Bold.ttf", "system", "bold"],
  ["MONO", "DejaVuSansMono.ttf", "mono", "regular"],
];
for (const [key, file] of files) {
  const bytes = readFileSync("web/fonts/" + file);
  js = js.replace("__FONT_" + key + "__", bytes.toString("base64"));
}
const fonts = runInNewContext(js + "\nFilmFonts", { atob });
for (const [, file, name, weight] of files) {
  const bytes = fonts.bundled(name, weight);
  assert.deepEqual(Buffer.from(bytes), readFileSync("web/fonts/" + file));
  assert.equal(bytes, fonts.bundled(file));
  console.log(file, createHash("sha256").update(bytes).digest("hex"));
}
assert.equal(fonts.bundled(), fonts.bundled("tabular"));
assert.equal(fonts.bundled("system", "semibold"), fonts.bundled("system", "bold"));
assert.throws(() => fonts.bundled("mono", "bold"));
```
