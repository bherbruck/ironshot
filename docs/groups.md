# Group transforms and track mattes

In a v1 project, name a group in the root `groups` object and set the clip's `parent` to its name. A group can in turn name another group as its parent. Group curves use absolute project frames. Each clip keeps its own local transform clock.

```json
{
  "version": 1,
  "rate": "24",
  "size": [640, 360],
  "media": {
    "paper": {"type":"solid","color":"#0A1023"},
    "accent": {"type":"gradient","from":"#ECA9AC","to":"#FF8339","angle":0},
    "disc": {"type":"solid","color":"#FFFFFF","radius":64}
  },
  "groups": {
    "slide": {"transform":{"tx":[{"at":0,"value":0},{"at":47,"value":384}]}},
    "label": {"parent":"slide","isolate":true,"transform":{"opacity":0.8}}
  },
  "clips": [
    {"id":"bg","src":"paper","track":0,"at":0,"in":0,"duration":48},
    {"id":"swatch","src":"accent","track":1,"at":0,"in":0,"duration":48,
     "parent":"label","matte":{"clip":"window","mode":"alpha"}},
    {"id":"window","src":"disc","track":2,"at":0,"in":0,"duration":48,
     "parent":"label","rect":[64,116,128,128]}
  ]
}
```

Save as `groups.json` and run `ironshot project still groups.json --at 24 -o swatch.png`. The group moves a circular gradient across a dark field. In the [coating study](../examples/bloodshot/coating.json), one group moves and fades the entire title.

## Isolation

Ordinary parents compose their transforms with their children. Set `isolate` to true to composite the children over transparent black and then apply the group transform, opacity and blend once. This keeps an overlapping title and its backing plate together during a fade. Group opacity and blend require isolation. Set `shutter` to false to evaluate a group's transform at the nearest frame during a shutter sample.

Use up to 4,096 groups and 64 levels of ancestry. Visible members of an isolated group must be adjacent in the active stack. Nested isolation, cycles and missing parents are rejected. [Edit lists](project-ops.md) support grouping, ungrouping and undo.

## Matte coverage

The `matte.clip` field names a picture clip by ID. That source can feed several clips on either side of it in the stack. It stays hidden unless the source sets `matte_visible` to true. Choose `alpha` for source coverage or `luma` for linear Rec. 709 luminance multiplied by coverage. Use `invert:true` inside `matte` to keep the complementary region. An inactive source has zero coverage.

The source and its consumers must share the same isolation scope. A source cannot consume another matte. Unlink its consumers before splitting it. The renderer caches up to 256 MiB of matte coverage per sample.
