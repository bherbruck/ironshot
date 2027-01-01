"""Generate a reusable, exploded STEP assembly for Ironshot.

Run in an environment with cadquery-ocp installed.

    python -I integration/step_coupling.py coupling.step
Distances are millimetres. No input geometry or network access is needed.
"""
import math
import sys
from pathlib import Path

from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeFace, BRepBuilderAPI_MakePolygon
from OCP.BRepPrimAPI import BRepPrimAPI_MakeCylinder, BRepPrimAPI_MakePrism, BRepPrimAPI_MakeRevol
from OCP.IFSelect import IFSelect_RetDone
from OCP.Quantity import Quantity_Color, Quantity_TOC_sRGB
from OCP.STEPCAFControl import STEPCAFControl_Writer
from OCP.STEPControl import STEPControl_AsIs
from OCP.TCollection import TCollection_ExtendedString as Text
from OCP.TDataStd import TDataStd_Name
from OCP.TDocStd import TDocStd_Document
from OCP.TopLoc import TopLoc_Location
from OCP.XCAFDoc import XCAFDoc_ColorSurf, XCAFDoc_DocumentTool
from OCP.gp import gp_Ax1, gp_Ax2, gp_Dir, gp_Pnt, gp_Trsf, gp_Vec

Z = gp_Dir(0, 0, 1)
ORIGIN = gp_Pnt(0, 0, 0)
PITCH = 41
ANGLES = [math.tau * i / 6 for i in range(6)]


def polygon(points):
    wire = BRepBuilderAPI_MakePolygon()
    for xyz in points:
        wire.Add(gp_Pnt(*xyz))
    wire.Close()
    return BRepBuilderAPI_MakeFace(wire.Wire()).Face()


def turned(profile):
    face = polygon((radius, 0, z) for radius, z in profile)
    return BRepPrimAPI_MakeRevol(face, gp_Ax1(ORIGIN, Z)).Shape()


def perforated(profile):
    part = turned(profile)
    for a in ANGLES:
        center = gp_Pnt(PITCH * math.cos(a), PITCH * math.sin(a), -1)
        tool = BRepPrimAPI_MakeCylinder(gp_Ax2(center, Z), 4.6, 15).Shape()
        part = BRepAlgoAPI_Cut(part, tool).Shape()
    return part


def screw():
    head = turned([
        (0, -25), (3.1, -25), (4, -24.1), (4, 0),
        (6.75, 0), (7.25, 0.5), (7.25, 6), (6.35, 6.9), (0, 6.9),
    ])
    socket = polygon((3.9 * math.cos(a), 3.9 * math.sin(a), 2.2) for a in ANGLES)
    tool = BRepPrimAPI_MakePrism(socket, gp_Vec(0, 0, 6)).Shape()
    return BRepAlgoAPI_Cut(head, tool).Shape()


def write(path):
    doc = TDocStd_Document(Text("BinXCAF"))
    shapes = XCAFDoc_DocumentTool.ShapeTool_s(doc.Main())
    colors = XCAFDoc_DocumentTool.ColorTool_s(doc.Main())

    def product(name, geometry=None, color=None):
        label = shapes.NewShape() if geometry is None else shapes.AddShape(geometry, False)
        TDataStd_Name.Set_s(label, Text(name))
        if color:
            rgb = Quantity_Color(*(v / 255 for v in color), Quantity_TOC_sRGB)
            colors.SetColor(label, rgb, XCAFDoc_ColorSurf)
        return label

    def place(parent, child, name, z, radius=0, angle=0, flip=False):
        transform = gp_Trsf()
        if flip:
            transform.SetRotation(gp_Ax1(ORIGIN, gp_Dir(1, 0, 0)), math.pi)
        else:
            transform.SetRotation(gp_Ax1(ORIGIN, Z), angle)
        transform.SetTranslationPart(gp_Vec(radius * math.cos(angle), radius * math.sin(angle), z))
        link = shapes.AddComponent(parent, child, TopLoc_Location(transform))
        TDataStd_Name.Set_s(link, Text(name))

    root = product("F6 flexible coupling")
    flange = [
        (14.8, 0), (53.5, 0), (55, 1.5), (55, 7.5), (53.5, 9),
        (29, 9), (26, 12), (26, 23), (25, 24), (15.2, 24),
        (14, 22.8), (14, 0.8),
    ]
    drive = product("Drive hub", perforated(flange), (45, 109, 161))
    driven = product("Driven hub", perforated(flange), (60, 77, 101))
    seal = product("Elastomer", perforated([
        (21, 0), (50.5, 0), (52, 1.5), (52, 4.5), (50.5, 6), (21, 6),
    ]), (255, 105, 23))
    place(root, drive, "Drive", 17)
    place(root, driven, "Output", -17, flip=True)
    place(root, seal, "Damping ring", -3)

    hardware = product("Socket screw set")
    bolt = product("M8 socket screw", screw(), (197, 212, 225))
    washer = product("Copper washer", turned([
        (4.25, 0), (8.25, 0), (8.65, 0.4), (8.65, 1.8), (8.25, 2.2), (4.25, 2.2),
    ]), (241, 148, 55))
    place(hardware, bolt, "Screw", 0)
    place(hardware, washer, "Washer", -17)
    for i, angle in enumerate(ANGLES):
        place(root, hardware, f"Fastener {i + 1}", 57, PITCH, angle)

    shapes.UpdateAssemblies()
    writer = STEPCAFControl_Writer()
    writer.SetColorMode(True)
    writer.SetNameMode(True)
    if not writer.Transfer(doc, STEPControl_AsIs) or writer.Write(str(path)) != IFSelect_RetDone:
        raise RuntimeError("could not write STEP assembly")


if __name__ == "__main__":
    write(Path(sys.argv[1] if len(sys.argv) > 1 else "coupling.step"))
