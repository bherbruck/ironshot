"""Private XCAF bridge. Input and result are streams, never user paths."""
import io
import os
import struct
import sys

# OCCT can write progress messages to the C runtime's stdout. Keep them
# separate from the binary channel even on a headless console.
wire = os.fdopen(os.dup(1), "wb")
with open(os.devnull, "wb") as quiet:
    os.dup2(quiet.fileno(), 1)

try:
    from OCP.BRep import BRep_Tool
    from OCP.BRepLib import BRepLib_ToolTriangulatedShape
    from OCP.BRepMesh import BRepMesh_IncrementalMesh
    from OCP.IFSelect import IFSelect_RetDone
    from OCP.Quantity import Quantity_ColorRGBA
    from OCP.STEPCAFControl import STEPCAFControl_Reader
    from OCP.STEPConstruct import STEPConstruct_ExternRefs
    from OCP.TCollection import TCollection_AsciiString, TCollection_ExtendedString
    from OCP.TDataStd import TDataStd_Name
    from OCP.TDF import TDF_Label, TDF_Tool
    from OCP.TDocStd import TDocStd_Document
    from OCP.TopAbs import TopAbs_FACE, TopAbs_REVERSED
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopLoc import TopLoc_Location
    from OCP.TopoDS import TopoDS
    from OCP.XCAFDoc import (
        XCAFDoc_ColorGen, XCAFDoc_ColorSurf, XCAFDoc_ColorTool,
        XCAFDoc_DocumentTool, XCAFDoc_ShapeTool as Shapes,
    )
    try:
        from OCP.collections import Sequence_TDF_Label as Labels
    except ImportError:  # OCP 7
        from OCP.TDF import TDF_LabelSequence as Labels
except ImportError as exc:
    sys.exit(f"Install cadquery-ocp in the configured Python environment ({exc})")

as_face = TopoDS.Face if hasattr(TopoDS, "Face") else TopoDS.Face_s
pack_vertex = struct.Struct("<3d3f").pack
pack_triangle = struct.Struct("<3I").pack


def text(value):
    data = value.encode("utf-8", errors="replace")
    if len(data) > 65536:
        raise ValueError("product name too long")
    wire.write(struct.pack("<I", len(data)))
    wire.write(data)


def entry(label):
    key = TCollection_AsciiString()
    TDF_Tool.Entry_s(label, key)
    return key.ToCString()


def name(label):
    attribute = TDataStd_Name()
    guid = TDataStd_Name.GetID_s()
    if label.IsAttribute(guid) and label.FindAttribute(guid, attribute):
        return attribute.Get().ToExtString().strip()
    return ""


def color(get, item):
    value = Quantity_ColorRGBA()
    for kind in (XCAFDoc_ColorSurf, XCAFDoc_ColorGen):
        if get(item, kind, value):
            rgb = value.GetRGB()
            return rgb.Red(), rgb.Green(), rgb.Blue(), value.Alpha()
    return None


def labels(sequence):
    for i in range(1, sequence.Length() + 1):
        yield sequence.Value(i)


def write_face(number, face):
    location = TopLoc_Location()
    tri = BRep_Tool.Triangulation_s(face, location)
    if tri is None or not tri.NbTriangles():
        raise ValueError(f"face {number} could not be triangulated")
    BRepLib_ToolTriangulatedShape.ComputeNormals_s(face, tri)
    if not tri.HasNormals():
        tri.ComputeNormals()
    transform = location.Transformation()
    reverse = face.Orientation() == TopAbs_REVERSED
    flip = reverse != transform.IsNegative()
    wire.write(struct.pack("<III", number, tri.NbNodes(), tri.NbTriangles()))
    for i in range(1, tri.NbNodes() + 1):
        p = tri.Node(i).Transformed(transform)
        n = tri.Normal(i).Transformed(transform)
        if reverse:
            n.Reverse()
        wire.write(pack_vertex(p.X(), p.Y(), p.Z(), n.X(), n.Y(), n.Z()))
    for i in range(1, tri.NbTriangles() + 1):
        a, b, c = tri.Triangle(i).Get()
        if flip:
            b, c = c, b
        wire.write(pack_triangle(a - 1, b - 1, c - 1))


class Assembly:
    def __init__(self, document, linear, angular):
        self.shapes = XCAFDoc_DocumentTool.ShapeTool_s(document.Main())
        self.colors = XCAFDoc_DocumentTool.ColorTool_s(document.Main())
        self.linear = linear
        self.angular = angular
        self.assets = {}
        self.definitions = 0
        self.nodes = 0

    def define(self, label):
        shape = Shapes.GetShape_s(label)
        if shape.IsNull():
            raise ValueError("missing shape in STEP assembly")
        mesher = BRepMesh_IncrementalMesh(shape, self.linear, False, self.angular, False)
        if not mesher.IsDone():
            raise ValueError(f"meshing failed for {name(label)}")
        groups = {}
        faces = TopExp_Explorer(shape, TopAbs_FACE)
        number = 0
        while faces.More():
            face = as_face(faces.Current())
            override = color(self.colors.GetColor, face)
            groups.setdefault(override, []).append((number, face))
            number += 1
            if number > 1_000_000:
                raise ValueError("too many STEP faces")
            faces.Next()
        result = []
        for override, group in groups.items():
            wire.write(struct.pack("<cI", b"M", len(group)))
            for index, face in group:
                write_face(index, face)
            result.append((self.definitions, override))
            self.definitions += 1
        return result

    def visit(self, label, parent, path, stack, inherited):
        self.nodes += 1
        if self.nodes > 262144 or len(stack) >= 128:
            raise ValueError("STEP assembly is too deep or too large")
        if not XCAFDoc_ColorTool.IsVisible_s(label):
            return
        reference = Shapes.IsReference_s(label)
        target = label
        instance_color = None
        if reference:
            target = TDF_Label()
            if not Shapes.GetReferredShape_s(label, target):
                raise ValueError("unresolved product reference")
            if not XCAFDoc_ColorTool.IsVisible_s(target):
                return
            instance_color = color(XCAFDoc_ColorTool.GetColor_s, label)
            if not instance_color:
                instance_color = color(self.colors.GetInstanceColor, Shapes.GetShape_s(label))
        key = entry(target)
        if key in stack:
            raise ValueError("cyclic STEP assembly")
        product = name(target) or "Product " + key
        occurrence = name(label) if reference else ""
        if not occurrence or occurrence.isdecimal() or occurrence.startswith("=>"):
            occurrence = product
        path = (*path, occurrence)
        assembly = Shapes.IsAssembly_s(target)
        placement = parent
        if reference or assembly:
            placement = parent.Multiplied(Shapes.GetLocation_s(label))
        base = instance_color or color(XCAFDoc_ColorTool.GetColor_s, target) or inherited
        if assembly:
            children = Labels()
            Shapes.GetComponents_s(target, children, False)
            for child in labels(children):
                self.visit(child, placement, path, (*stack, key), base)
            return
        if key not in self.assets:
            self.assets[key] = self.define(target)
        tr = placement.Transformation()
        matrix = [tr.Value(i, j) for i in range(1, 4) for j in range(1, 5)]
        for index, face_color in self.assets[key]:
            rgba = instance_color or face_color or base or (0., 0., 0., -1.)
            wire.write(struct.pack("<cI12d4f", b"P", index, *matrix, *rgba))
            text(product)
            wire.write(struct.pack("<I", len(path)))
            for part in path:
                text(part)

    def write(self):
        roots = Labels()
        self.shapes.GetFreeShapes(roots)
        wire.write(b"ISSTEP01")
        for label in labels(roots):
            self.visit(label, TopLoc_Location(), (), (), None)
        wire.write(b"E")
        wire.flush()


def main():
    limit = 128 << 20
    data = sys.stdin.buffer.read(limit + 1)
    if len(data) > limit or b"END-ISO-10303-21;" not in data:
        raise ValueError("oversized or incomplete STEP file")
    reader = STEPCAFControl_Reader()
    reader.SetNameMode(True)
    reader.SetColorMode(True)
    source = io.BytesIO(data.removeprefix(b"\xef\xbb\xbf").lstrip())
    if reader.ReadStream("input.step", source) != IFSelect_RetDone:
        raise ValueError("Open CASCADE could not parse the STEP file")
    model = reader.Reader()
    # Reject multifile assemblies before XCAF's transfer resolves any links.
    refs = STEPConstruct_ExternRefs(model.WS())
    refs.LoadExternRefs()
    if refs.NbExternRefs():
        raise ValueError("supply a self-contained STEP assembly without external references")
    model.SetSystemLengthUnit(1.0)
    doc = TDocStd_Document(TCollection_ExtendedString("BinXCAF"))
    if not reader.Transfer(doc):
        raise ValueError("Open CASCADE could not transfer the STEP model")
    Assembly(doc, float(sys.argv[1]), float(sys.argv[2])).write()


try:
    main()
except Exception as exc:
    sys.exit(f"{type(exc).__name__}: {exc}")
