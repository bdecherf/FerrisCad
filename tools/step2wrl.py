#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10,<3.14"
# dependencies = ["cadquery-ocp>=7.7,<7.9"]
# ///
"""Convert a STEP file (.step / .stp) to a VRML 2.0 file (.wrl) that FerrisCad can show.

    uv run tools/step2wrl.py part.step                  # writes part.wrl next to it
    uv run tools/step2wrl.py part.step -o 3dmodels/C8445.wrl

The first run downloads the OpenCascade Python bindings (about 100 MB, once). Without uv:
`pip install "cadquery-ocp>=7.7,<7.9"` (Python 3.10 to 3.13), then `python3 tools/step2wrl.py part.step`.

Colours are kept. The output uses KiCad's unit (0.1 inch), which is what FerrisCad expects of
a .wrl file; pass --units mm to write millimetres instead (then click "Millimetres" in the
part's 3D model section). STEP and KiCad's VRML share the same axes: Z is up from the board.
Put the part's origin where you want it on the footprint (KiCad's models have it at pin 1 or
at the centre), or move the model afterwards in FerrisCad.
"""

import argparse
import sys
from collections import defaultdict
from pathlib import Path

from OCP.BRep import BRep_Tool
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.IFSelect import IFSelect_RetDone
from OCP.Quantity import Quantity_Color, Quantity_TOC_RGB
from OCP.STEPCAFControl import STEPCAFControl_Reader
from OCP.TCollection import TCollection_ExtendedString
from OCP.TDF import TDF_Label, TDF_LabelSequence
from OCP.TDocStd import TDocStd_Document
from OCP.TopAbs import TopAbs_FACE, TopAbs_REVERSED
from OCP.TopExp import TopExp_Explorer
from OCP.TopLoc import TopLoc_Location
from OCP.TopoDS import TopoDS
from OCP.XCAFApp import XCAFApp_Application
from OCP.XCAFDoc import XCAFDoc_ColorCurv, XCAFDoc_ColorGen, XCAFDoc_ColorSurf, XCAFDoc_DocumentTool

KICAD_UNIT_MM = 2.54  # one VRML unit of a KiCad model
GREY = (0.7, 0.7, 0.7)


def load(path):
    """The STEP file as an XDE document (shapes, assemblies and colours)."""
    app = XCAFApp_Application.GetApplication_s()
    doc = TDocStd_Document(TCollection_ExtendedString("XmlOcaf"))
    app.NewDocument(TCollection_ExtendedString("MDTV-XCAF"), doc)
    reader = STEPCAFControl_Reader()
    reader.SetColorMode(True)
    reader.SetNameMode(False)
    if reader.ReadFile(str(path)) != IFSelect_RetDone:
        sys.exit(f"{path}: not a readable STEP file")
    if not reader.Transfer(doc):
        sys.exit(f"{path}: the STEP file could not be read")
    return doc


class Collector:
    """Walks the assembly and gathers the triangles of every face, grouped by colour."""

    def __init__(self, doc, linear, angular):
        self.doc = doc  # the labels below are only valid while the document lives
        main = doc.Main()
        self.shapes = XCAFDoc_DocumentTool.ShapeTool_s(main)
        self.colors = XCAFDoc_DocumentTool.ColorTool_s(main)
        self.linear, self.angular = linear, angular
        self.groups = defaultdict(lambda: ([], []))  # colour -> (points, triangles)

    def run(self):
        roots = TDF_LabelSequence()
        self.shapes.GetFreeShapes(roots)
        for i in range(1, roots.Length() + 1):
            self.walk(roots.Value(i), TopLoc_Location(), None)
        return self.groups

    def colour_of(self, shape, inherited):
        """The colour of a shape, else the one of the part that holds it."""
        c = Quantity_Color()
        for kind in (XCAFDoc_ColorSurf, XCAFDoc_ColorGen, XCAFDoc_ColorCurv):
            if self.colors.GetColor(shape, kind, c):
                return (c.Red(), c.Green(), c.Blue())
        return inherited

    def walk(self, label, loc, inherited):
        shape = self.shapes.GetShape_s(label)
        inherited = self.colour_of(shape, inherited)
        if self.shapes.IsAssembly_s(label):
            parts = TDF_LabelSequence()
            self.shapes.GetComponents_s(label, parts)
            for i in range(1, parts.Length() + 1):
                part = parts.Value(i)
                where = loc.Multiplied(self.shapes.GetLocation_s(part))
                target = part
                if self.shapes.IsReference_s(part):
                    target = TDF_Label()
                    self.shapes.GetReferredShape_s(part, target)
                self.walk(target, where, inherited)
            return
        BRepMesh_IncrementalMesh(shape, self.linear, False, self.angular, True)
        faces = TopExp_Explorer(shape, TopAbs_FACE)
        while faces.More():
            face = TopoDS.Face_s(faces.Current())
            self.add_face(face, loc, self.colour_of(face, inherited))
            faces.Next()

    def add_face(self, face, loc, colour):
        face_loc = TopLoc_Location()
        mesh = BRep_Tool.Triangulation_s(face, face_loc)
        if mesh is None:
            return
        move = loc.Multiplied(face_loc).Transformation()
        points, triangles = self.groups[colour if colour else GREY]
        first = len(points)
        for i in range(1, mesh.NbNodes() + 1):
            p = mesh.Node(i).Transformed(move)
            points.append((p.X(), p.Y(), p.Z()))
        flip = face.Orientation() == TopAbs_REVERSED
        for i in range(1, mesh.NbTriangles() + 1):
            a, b, c = mesh.Triangle(i).Get()
            a, b, c = first + a - 1, first + b - 1, first + c - 1
            triangles.append((a, c, b) if flip else (a, b, c))


def write(groups, path, scale, crease):
    out = ["#VRML V2.0 utf8", "# Converted from STEP by FerrisCad's step2wrl.py"]
    shapes = 0
    for colour, (points, triangles) in groups.items():
        if not triangles:
            continue
        shapes += 1
        out.append("Shape {")
        out.append("  appearance Appearance { material Material { diffuseColor %.3f %.3f %.3f } }" % colour)
        out.append("  geometry IndexedFaceSet {")
        out.append(f"    creaseAngle {crease}")
        out.append("    solid FALSE")
        out.append("    coord Coordinate { point [")
        out.append(",\n".join("      %.4f %.4f %.4f" % (x * scale, y * scale, z * scale) for x, y, z in points))
        out.append("    ] }")
        out.append("    coordIndex [")
        out.append(",\n".join("      %d, %d, %d, -1" % t for t in triangles))
        out.append("    ]")
        out.append("  }")
        out.append("}")
    if not shapes:
        sys.exit("the STEP file has no surfaces")
    Path(path).write_text("\n".join(out) + "\n", encoding="utf-8")
    return shapes, sum(len(t) for _, t in groups.values())


def main():
    ap = argparse.ArgumentParser(description="Convert a STEP file to VRML 2.0 (.wrl) for FerrisCad.")
    ap.add_argument("step", type=Path, help="the .step / .stp file")
    ap.add_argument("-o", "--output", type=Path, help="the .wrl file to write (default: next to the input)")
    ap.add_argument("--units", choices=["kicad", "mm"], default="kicad", help="unit of the output (default: kicad, 0.1 inch)")
    ap.add_argument("--deflection", type=float, default=0.03, help="largest gap, in mm, between a curved surface and its triangles (default 0.03)")
    ap.add_argument("--angle", type=float, default=0.3, help="largest angle, in radians, between neighbouring triangles on a curve (default 0.3)")
    ap.add_argument("--crease", type=float, default=0.5, help="edges flatter than this angle (radians) are drawn smooth (default 0.5)")
    args = ap.parse_args()
    if not args.step.is_file():
        sys.exit(f"{args.step}: no such file")
    out = args.output or args.step.with_suffix(".wrl")
    groups = Collector(load(args.step), args.deflection, args.angle).run()
    scale = 1.0 / KICAD_UNIT_MM if args.units == "kicad" else 1.0
    shapes, triangles = write(groups, out, scale, args.crease)
    print(f"{out}: {triangles} triangles, {shapes} colour(s), unit: {'0.1 inch (KiCad)' if args.units == 'kicad' else 'mm'}")


if __name__ == "__main__":
    main()
