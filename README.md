# FerrisCad

**An electronics design tool — schematic, PCB layout and 3D view — written in Rust, with a built-in AI assistant that helps you debug your circuit.**

FerrisCad checks your circuit while you draw it (wiring rules, board rules and a DC simulation), explains problems in plain language, and lets an AI propose fixes you apply with one click. It opens KiCad projects, finds parts in the official KiCad libraries and the JLCPCB catalogue, and prepares the files to order your board.

![FerrisCad schematic editor with the AI assistant](docs/images/schematic.png)

> Status: early version. It works on real projects, but expect rough edges. Feedback and issues are welcome.

---

## Features

### Design
- **Schematic editor**: built-in parts (resistors, capacitors, diodes, LEDs, transistors, MOSFETs, op-amps, regulators, microcontroller, battery, switch, connectors, power symbols), wires, net labels, rotate, duplicate, undo/redo, and a **No connect** tool (Q) to mark a pin left open on purpose.
- **Schematic annotations**: **Line** (I) to separate the sections of a circuit, **Text box** (B) to frame a section or write notes, and **Text** (T) for titles. Choose colour, text size, dashed or filled; drag the handles to resize. They never connect anything, are read by the AI assistant, and are imported from and exported to KiCad.
- **Via size**: set the diameter and hole of new vias under *New vias* in the board view (presets 0.8/0.4, 0.6/0.3 and 0.45/0.2 mm, or any value), resize the existing ones with one button, or select vias to change only those. Check your manufacturer's minimums before using small sizes. Vias can also be **filled & capped**, so they can sit in a solder pad.
- **Board layout**: footprints, 45° track routing, vias, ratsnest, board outline, **2 to 16 copper layers** with per-layer visibility, filled copper zones.
- **Copper zones**: draw a pour with the **Copper zone** tool (Z): click the corners, double-click or Enter closes it. Pick its net and layer, drag corners or the whole zone, double-click an edge to add a corner, right-click a corner to remove it. Zones imported from KiCad are shown with their outline and net. Zones you draw join their own net in the checks, and the Gerbers carve the board clearance around every other net (KiCad recalculates the exact fill with B).
- **Footprint picker**: select a part, then *Change…* next to *Footprint* in the properties panel. Pick a common package (0402, 0603, SOIC-8, TO-92…), type a `Library:Name` from the KiCad libraries, browse the libraries, or give the path of a `.kicad_mod` file. Pads are matched to the part's pins by number; *Back to the original footprint* undoes it. The choice is saved with the project and goes to the Gerbers and the KiCad export.
- **Reusable blocks** (Edit › Blocks…): select the parts of a circuit (say an nRF52840 with its decoupling), save them as a block, and insert it in any project later. The block carries its schematic (wires, labels, power symbols) and its layout (placement, tracks, vias, zones, texts). An inserted block is an independent copy you can edit freely; references are renumbered and the block arrives selected, ready to drag into place. **Edit** opens a saved block in the editor (schematic, board, checks, everything) while your project is put aside; *Save block* writes it back (a new name saves a new block), *Close* brings your project back untouched.
- **Mounting holes**: pick **Mounting hole** (H) in the board view and click, or use *Add a hole in each corner* at a chosen distance from the edges. Presets for M2, M2.5, M3 and M4 screws (or any size), with a keep-clear circle for the screw head. Select a hole to change its size or type its exact position. Holes are non-plated; the checks report copper or parts in their way, the manufacturing files get a separate `-NPTH.drl` drill file, and they go to and come from KiCad.
- **Board text**: write text on the front or back silkscreen or on any copper layer (back-side text is mirrored automatically). Part references are printed on the silkscreen too.
- **3D view**: board, pads, tracks, silkscreen and the parts; orbit, zoom and pan with the mouse. Parts show their **real 3D model** from the official KiCad libraries when there is one (downloaded once, then cached), and a simple shape otherwise. You can use your own models too: see [Your own 3D models](#your-own-3d-models).
- **Multiple selection**: box selection, Shift/Ctrl+click and Ctrl+A. Moving a group keeps wires and tracks connected.
- **Groups**: select parts and texts (schematic text, boxes and lines; board texts), then press **Ctrl+G** (or *Group* in the properties panel or the Edit menu), for example to keep a legend with its component. Grouped items are then selected, moved, rotated and deleted together; a part's group applies on the schematic and on the board, and wiring or tracks that only join parts of the group travel with them. Double-click an item to edit it alone (moving or rotating it still takes the group). **Ctrl+Shift+G** ungroups. Groups are saved with the project (a KiCad export keeps only the grouping between parts).

### Checks while you work
- **ERC**: unconnected pins, unpowered supply pins, shorted supplies, outputs fighting, LEDs without a resistor, missing decoupling capacitors, and more.
- **DRC**: copper connectivity (including filled zones), shorts, unrouted connections, clearance (read from your KiCad project), parts outside the board, open vias in surface-mount pads, filled vias with a hole too wide to fill (over 0.5 mm), and copper or parts in the way of mounting holes.
- **SPICE simulation** (*📈 Simulate*, needs [ngspice](https://ngspice.sourceforge.io/): `sudo apt install ngspice`): DC operating point or voltages over time with a graph. Built-in parts use generic models. For a real part, select it, open **Simulation model**, choose the maker's `.lib`/`.mod` file, pick the model and match the pins; this is saved as KiCad's `Sim.Library`, `Sim.Name` and `Sim.Pins`. Model files are looked for at the given path, then in `<project>/spice/`, `~/.config/ferriscad/spice/` and the folders added in the window's settings. Files containing commands are refused. Parts without a usable model are listed and left out. KiCad's own `Sim.Device` models are not read.
- **DC simulation**: voltage on every net, plus current and power in every part (resistors, diodes, LEDs, BJTs, MOSFETs, op-amps, regulators). It catches burnt LEDs, overheating resistors and regulators in dropout, and suggests a fix.

### AI assistant
- Uses **Claude Code** if it's installed on your computer (no API key needed), or a **Claude API key**, **Ollama** / any OpenAI-compatible model, or just the built-in checker.
- Sees your whole circuit: parts, nets, check results, simulated voltages, part and board positions.
- **Proposes changes as one-click buttons**: change a value, add a part (including exact parts from the KiCad library), connect pins, move, place, route, change the layer count. Everything can be undone.
- Optional, opt-in: **read-only access to folders you choose** (datasheets, your project) and **web search** for datasheets and part references.

### Parts and manufacturing
- **KiCad import** (KiCad 6 to 9): hierarchical sheets, symbols, wires and labels, footprints (including filled copper shapes such as printed antennas), tracks, vias, zones, inner layers, board outline, LCSC/JLCPCB part numbers.
- **KiCad export** (File › Export to KiCad…): writes `.kicad_pro`, `.kicad_sch` and `.kicad_pcb` (KiCad 8 format, opened by KiCad 8 and 9) with symbols, wires, labels, footprints, pads, tracks, vias, zones, layers and part numbers, plus a `FerrisCad` symbol library, footprint library (`FerrisCad.pretty`) and the library tables, so KiCad's ERC/DRC and netlist see exactly the connections drawn in FerrisCad. Wires are split at pins, labels and junctions, as KiCad requires.
- **Online KiCad library**: search the official KiCad symbol libraries and add a part with its real symbol and footprint (cached locally).
- **JLCPCB**: search their parts catalogue (stock, price, Basic/Extended), fill part numbers automatically, and generate **Gerbers + drill (ZIP), BOM and placement (CPL)** in their format, then open their order page.
- **Pin 1 marks**: a silkscreen dot next to pin 1 (or the A1 corner of a ball grid) of polarized parts, diodes, connectors and parts with more than two pads, shown in the board view and printed in the Gerbers. The export notes any part with no free spot for its dot.

---

## Screenshots

| Board layout | 3D view |
|---|---|
| ![Board layout](docs/images/board.png) | ![3D view](docs/images/3d.png) |
| **Multi-layer boards** | **JLCPCB manufacturing** |
| ![Four copper layers](docs/images/layers.png) | ![JLCPCB window](docs/images/jlcpcb.png) |
| **Online KiCad library** | |
| ![Online part search](docs/images/online-library.png) | |

---

## Install

### Linux (AppImage)
Download `FerrisCad-x86_64.AppImage` from the releases page, then:

```sh
chmod +x FerrisCad-x86_64.AppImage
./FerrisCad-x86_64.AppImage                         # opens the example circuit
./FerrisCad-x86_64.AppImage ~/my-board/board.kicad_pro   # opens a KiCad project
```

Needs Linux x86_64 with glibc 2.34 or newer (Ubuntu 22.04+, Debian 12+, Fedora 35+). OpenGL, Wayland/X11 and fonts come from your system.

### Build from source

You need [Rust](https://rustup.rs) (stable).

```sh
cargo build --release                 # program: target/release/ferriscad
./target/release/ferriscad
sh packaging/build-appimage.sh        # AppImage: dist/FerrisCad-x86_64.AppImage
```

The AppImage script downloads `appimagetool` the first time it runs.

### Open a project at startup

The first argument is optional: the project to open, as a `.fcad` file, a KiCad file (`.kicad_pro`, `.kicad_sch` or `.kicad_pcb`) or a KiCad project folder. Without it, FerrisCad starts on the example circuit.

```sh
ferriscad path/to/project.fcad
./dist/FerrisCad-x86_64.AppImage path/to/kicad-folder
```

### Connect an AI
On first start, FerrisCad uses **Claude Code** automatically if it is installed and signed in, otherwise a local **Ollama** model if one is running. Otherwise, click **Connect an AI…** in the assistant panel to choose a provider or paste an API key. When you ask a question, a text description of your circuit is sent to the AI you chose.

---

## Using FerrisCad

| Action | How |
|---|---|
| Place a part | Pick it in the left panel, click on the sheet (R rotates) |
| Draw a wire | W, click to start and bend, click a pin to finish |
| Fill a via | Tick **Filled & capped** for new or selected vias. Choose it as the via covering when ordering; KiCad export keeps it in a group named "FerrisCad filled vias" |
| Edit a value | Double-click the part |
| Select several items | Drag on empty space · Shift/Ctrl+click · Ctrl+A |
| Group / ungroup parts and texts | Ctrl+G / Ctrl+Shift+G |
| Route a track | X, click a pad, click to bend, click the target pad |
| Find a part (selected and centred) | Ctrl+F or 🔍 Find, type its reference (C25) or value, Enter |
| Add a mounting hole | H, then click on the board |
| Write text on the board | T (or "Add text" in the left panel), type the text, pick the layer and size, click on the board |
| Change layer while routing | PageUp / PageDown (drops a via) · V |
| Zoom / pan | Mouse wheel · right- or middle-drag |
| Undo / redo | Ctrl+Z / Ctrl+Y |
| Open / save | Ctrl+O / Ctrl+S (projects are `.fcad` files; KiCad projects open directly) |
| Reload the open file | Ctrl+R or F5. FerrisCad also notices when the file is changed by another program (e.g. Claude) and reloads it, or asks first if you have unsaved edits |

---

## Your own 3D models

For a part the KiCad libraries don't have, put a VRML file (`.wrl`) in a `3dmodels` folder next to your project file (the 3D panel shows the exact path and can create the folder).

1. Name the file after the part's **JLCPCB/LCSC number** (`C8445.wrl`) or its **footprint name** (`PinHeader_1x02_P2.54mm_Vertical.wrl`); case doesn't matter. A file of yours wins over the library model.
2. Click **Reload models** in the 3D panel.
3. If the model is too big, too small or in the wrong place, select the part, open **3D model** in its properties and set **Move**, **Turn** and **Size**. *Millimetres* is for files drawn in mm (KiCad's own are in units of 0.1 inch), *Center on pads* and *Put on the board* do the rest. The settings are saved with the project and shared by every part using the same file.

Only `.wrl` files are read. Check the licence of a model before you share a project containing it.

**Got a STEP file?** Convert it with the script in `tools/`:

```sh
uv run tools/step2wrl.py part.step -o 3dmodels/C8445.wrl
```

[uv](https://docs.astral.sh/uv/) downloads the OpenCascade bindings the first time (about 100 MB). Colours are kept, and the output uses KiCad's units, so no resizing is needed (`--units mm` writes millimetres). Without uv: `pip install "cadquery-ocp>=7.7,<7.9"` (Python 3.10 to 3.13) and run it with `python3`.

---

## Documentation

- **[Architecture](docs/ARCHITECTURE.md)** (in French): modules, data model, connectivity, checks, simulator, AI integration, KiCad import, online library, JLCPCB export, 3D view, build and packaging.

## Project layout

```
src/
  main.rs       entry point, command-line options
  app.rs        window, panels, menus, AI chat, undo/redo
  model.rs      parts library, components, wires, tracks, layers, netlist
  sch.rs        schematic editor        pcb.rs      board editor
  view3d.rs     3D view                 multisel.rs multiple selection
  render3d.rs   OpenGL drawing          models3d/   part models and their sources
  annot.rs      schematic annotations    font.rs     board text font
  grouping.rs   groups                   blocks.rs   reusable blocks
  fpick.rs      footprint picker         reload.rs   reload a file changed on disk
  checks.rs     ERC / DRC / copper connectivity
  find.rs       find a part (Ctrl+F)
  sim.rs        DC operating-point simulator
  spice.rs      SPICE (ngspice) engine   spiceui.rs  simulation window and models
  ai.rs         AI providers, circuit report, change actions
  aiedit.rs     applying the AI's changes
  kicad.rs      KiCad import             online.rs   online KiCad library
  kicad_export.rs  KiCad export
  jlc.rs        JLCPCB catalogue and manufacturing files
  jlcui.rs      JLCPCB window            filedlg.rs  file dialogs
docs/           documentation and screenshots
packaging/      AppImage files and build script
```

## Known limitations
- 3D models: only VRML (`.wrl`) files are read. Parts with no KiCad library model and no file of yours are simple shapes, and model files referenced by your own KiCad project aren't read.
- KiCad export writes a new, single-sheet project (sub-sheets are flattened); each part gets its own symbol drawn as in FerrisCad rather than a link to KiCad's standard libraries.
- Board text uses FerrisCad's built-in single-line font (KiCad files keep the text, but KiCad redraws it with its own font).
- The JLCPCB part search uses their public website catalogue, which may change without notice. JLCPCB doesn't allow other apps to place orders, so you upload the generated files on their site.
- The built-in DC simulation doesn't simulate over time (use the SPICE simulation, with ngspice, for that), and neither simulation knows what your microcontroller firmware does.

## Credits
- Built with [egui / eframe](https://github.com/emilk/egui).
- Parts and 3D models downloaded from the [official KiCad libraries](https://gitlab.com/kicad/libraries) are under CC-BY-SA 4.0 with an exception for use in your designs.
- FerrisCad is an independent project, not affiliated with KiCad or JLCPCB.

## License
FerrisCad is released under the [MIT License](LICENSE).

The license covers FerrisCad's own code. Its dependencies keep their own licenses, and the symbols, footprints and 3D models downloaded from the KiCad libraries keep theirs (see [Credits](#credits)).
