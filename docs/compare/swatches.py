"""Orthographic BRDF test chart. No gradients, ground, fill or indirect lighting."""

import argparse
import csv
import json
import math
import pathlib
import struct

ROUGH = (0.0, 0.025, 0.05, 0.10, 0.15, 0.20, 0.30, 0.40, 0.50, 0.625, 0.80, 1.0)
IOR = (1.0, 1.30, 1.50, 2.0)
METAL = (0.0, 0.50, 1.0)
COLOR = (0.625, 0.25, 0.0625)
ROWS = [(ior, metal) for metal in METAL for ior in IOR]
SUN = "KHR_lights_punctual"
INDEX = "KHR_materials_ior"


def generate(angle, power, output):
    cols, rows = len(ROUGH), len(ROWS)
    theta = math.radians(angle)
    # Shared front-facing XY quads. +Z looks at the observer.
    p = 0.45
    data = struct.pack(
        "<12f12f6H",
        -p,
        -p,
        0,
        p,
        -p,
        0,
        p,
        p,
        0,
        -p,
        p,
        0,
        *([0, 0, 1] * 4),
        0,
        1,
        2,
        0,
        2,
        3,
    )
    nodes = [
        dict(name="Normal incidence viewer", camera=0, translation=[0, 0, 10]),
        dict(
            name="Sun",
            rotation=[0, math.sin(theta / 2), 0, math.cos(theta / 2)],
            extensions={SUN: dict(light=0)},
        ),
    ]
    materials, meshes = [], []
    for i, (ior, metallic) in enumerate(ROWS):
        for j, rough in enumerate(ROUGH):
            index = len(materials)
            name = f"M{metallic} n{ior} R{rough}"
            mat = dict(
                name=name,
                pbrMetallicRoughness=dict(
                    baseColorFactor=[*COLOR, 1],
                    metallicFactor=metallic,
                    roughnessFactor=rough,
                ),
                extensions={INDEX: dict(ior=ior)},
            )
            materials.append(mat)
            meshes.append(
                dict(
                    name=name,
                    primitives=[
                        dict(
                            attributes=dict(POSITION=0, NORMAL=1),
                            indices=2,
                            material=index,
                        )
                    ],
                )
            )
            nodes.append(
                dict(
                    name=name,
                    mesh=index,
                    translation=[j + 0.5 - cols / 2, rows / 2 - i - 0.5, 0],
                )
            )
    root = dict(
        asset=dict(version="2.0"),
        scene=0,
        scenes=[
            dict(
                nodes=list(range(len(nodes))),
                extras=dict(
                    ironshot=dict(
                        useSceneLights=True,
                        ambient=[0, 0, 0],
                        background=[0, 0, 0],
                        exposure=0,
                    )
                ),
            )
        ],
        extensionsUsed=[SUN, INDEX],
        extensions={
            SUN: dict(
                lights=[dict(type="directional", color=[1, 1, 1], intensity=power)]
            )
        },
        cameras=[
            dict(
                type="orthographic",
                orthographic=dict(xmag=cols / 2, ymag=rows / 2, znear=0.05, zfar=40),
            )
        ],
        nodes=nodes,
        materials=materials,
        meshes=meshes,
        buffers=[dict(byteLength=len(data))],
        bufferViews=[
            dict(buffer=0, byteOffset=0, byteLength=48, target=34962),
            dict(buffer=0, byteOffset=48, byteLength=48, target=34962),
            dict(buffer=0, byteOffset=96, byteLength=12, target=34963),
        ],
        accessors=[
            dict(
                bufferView=0,
                componentType=5126,
                type="VEC3",
                count=4,
                min=[-p, -p, 0],
                max=[p, p, 0],
            ),
            dict(bufferView=1, componentType=5126, type="VEC3", count=4),
            dict(bufferView=2, componentType=5123, type="SCALAR", count=6),
        ],
    )
    chunk = json.dumps(root, separators=(",", ":")).encode()
    chunk += b" " * (-len(chunk) % 4)
    output.write_bytes(
        struct.pack(
            "<4sIII4s", b"glTF", 2, len(data) + len(chunk) + 28, len(chunk), b"JSON"
        )
        + chunk
        + struct.pack("<I4s", len(data), b"BIN\0")
        + data
    )
    print(
        output,
        "light angle",
        angle,
        "intensity",
        power,
        "Lambert scale",
        power * math.cos(theta) / math.pi,
    )


def measure(directory):
    import OpenEXR
    import numpy as np

    def read(path):
        with OpenEXR.File(str(path)) as image:
            channels = image.channels()
            pixels = channels["RGBA" if "RGBA" in channels else "RGB"].pixels[:, :, :3]
        if pixels.shape != (240, 240, 3) or not np.all(np.isfinite(pixels)):
            raise ValueError(
                f"{path} must contain a finite, 240 x 240 linear RGB image"
            )
        tiles = pixels.reshape(12, 20, 12, 20, 3)
        return tiles[:, 5:15, :, 5:15, :].mean((1, 3), dtype=np.float64)

    paths = ["cycles", "native", "compute"]
    if (directory / "old.exr").is_file():
        paths.append("old")
    frames = [read(directory / (name + ".exr")) for name in paths]
    for name, frame in zip(paths[1:], frames[1:]):
        delta = np.abs(frame - frames[0])
        print(
            f"{name}  MAE {delta.mean():.8f}  peak {delta.max():.8f}  metal MAE {delta[-len(IOR) :].mean():.8f}"
        )
    with (directory / "swatches.csv").open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(
            ["metallic", "ior", "roughness"]
            + [f"{key}_{c}" for key in paths for c in "RGB"]
        )
        for i, (ior, metal) in enumerate(ROWS):
            for j, r in enumerate(ROUGH):
                writer.writerow(
                    [metal, ior, r]
                    + [f"{x:.9f}" for frame in frames for x in frame[i, j]]
                )


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--angle", type=float, default=45)
    args.add_argument("--intensity", type=float, default=math.sqrt(2) * math.pi)
    args.add_argument("--output", type=pathlib.Path, default=pathlib.Path("grid.glb"))
    args.add_argument(
        "--measure",
        type=pathlib.Path,
        help="read the EXRs in this directory and write swatches.csv",
    )
    p = args.parse_args()
    if p.measure is None:
        generate(p.angle, p.intensity, p.output)
    else:
        measure(p.measure)
