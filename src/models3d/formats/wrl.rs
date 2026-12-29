//! VRML 2.0 (`.wrl`), the subset used by component libraries: `Transform` / `Group` trees of
//! `Shape`s holding an `IndexedFaceSet` and a material colour, with `DEF` / `USE`.

use crate::models3d::Vertex;
use std::collections::HashMap;
use std::rc::Rc;

const MAX_DEPTH: u32 = 48;
const MAX_TRIANGLES: usize = 400_000;

#[derive(Default)]
struct Node {
    kind: String,
    fields: HashMap<String, Value>,
}

#[derive(Default)]
struct Value {
    numbers: Vec<f32>,
    nodes: Vec<Rc<Node>>,
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
    defs: HashMap<String, Rc<Node>>,
}

impl<'a> Parser<'a> {
    /// The next word, bracket or quoted string (returned with its quotes). Spaces, commas and
    /// comments are skipped.
    fn next(&mut self) -> Option<&'a str> {
        let b = self.text.as_bytes();
        loop {
            match *b.get(self.at)? {
                b'#' => {
                    while b.get(self.at).map_or(false, |&c| c != b'\n') {
                        self.at += 1;
                    }
                }
                c if c.is_ascii_whitespace() || c == b',' => self.at += 1,
                _ => break,
            }
        }
        let start = self.at;
        if b[start] == b'"' {
            self.at += 1;
            while b.get(self.at).map_or(false, |&c| c != b'"') {
                self.at += if b[self.at] == b'\\' { 2 } else { 1 };
            }
            self.at = (self.at + 1).min(b.len());
        } else if matches!(b[start], b'{' | b'}' | b'[' | b']') {
            self.at += 1;
        } else {
            while b.get(self.at).map_or(false, |&c| !c.is_ascii_whitespace() && !b",{}[]#\"".contains(&c)) {
                self.at += 1;
            }
        }
        self.text.get(start..self.at)
    }

    fn peek(&mut self) -> Option<&'a str> {
        let at = self.at;
        let t = self.next();
        self.at = at;
        t
    }

    /// A node starting with the word `first` (`DEF name Type {…}`, `USE name` or `Type {…}`).
    fn node(&mut self, first: &str, depth: u32) -> Option<Rc<Node>> {
        if depth > MAX_DEPTH {
            return None;
        }
        if first == "USE" {
            let name = self.next()?;
            return self.defs.get(name).cloned();
        }
        let (name, kind) = if first == "DEF" { (Some(self.next()?), self.next()?) } else { (None, first) };
        if self.next()? != "{" {
            return None;
        }
        let mut n = Node { kind: kind.to_string(), fields: HashMap::new() };
        loop {
            let field = self.next()?;
            if field == "}" {
                break;
            }
            let v = self.value(depth)?;
            n.fields.insert(field.to_string(), v);
        }
        let n = Rc::new(n);
        if let Some(name) = name {
            self.defs.insert(name.to_string(), n.clone());
        }
        Some(n)
    }

    fn value(&mut self, depth: u32) -> Option<Value> {
        let mut v = Value::default();
        let first = self.next()?;
        if first == "[" {
            loop {
                let t = self.next()?;
                if t == "]" {
                    break;
                }
                match t.parse::<f32>() {
                    Ok(x) => v.numbers.push(x),
                    Err(_) if t.starts_with('"') => {}
                    Err(_) if t == "DEF" || t == "USE" || self.peek() == Some("{") => v.nodes.extend(self.node(t, depth + 1)),
                    Err(_) => {}
                }
            }
        } else if let Ok(x) = first.parse::<f32>() {
            v.numbers.push(x);
            while let Some(x) = self.peek().and_then(|t| t.parse::<f32>().ok()) {
                self.next();
                v.numbers.push(x);
            }
        } else if first == "DEF" || first == "USE" || self.peek() == Some("{") {
            v.nodes.extend(self.node(first, depth + 1));
        }
        // Anything else is a string, TRUE, FALSE or NULL: nothing to keep.
        Some(v)
    }
}

type V3 = [f32; 3];
/// Affine transform: three columns and a translation.
type Mat = [V3; 4];

const IDENTITY: Mat = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]];

fn apply(m: &Mat, p: V3) -> V3 {
    std::array::from_fn(|i| m[0][i] * p[0] + m[1][i] * p[1] + m[2][i] * p[2] + m[3][i])
}

fn compose(outer: &Mat, inner: &Mat) -> Mat {
    let t = apply(outer, inner[3]);
    let col = |c: V3| -> V3 { std::array::from_fn(|i| outer[0][i] * c[0] + outer[1][i] * c[1] + outer[2][i] * c[2]) };
    [col(inner[0]), col(inner[1]), col(inner[2]), t]
}

impl Node {
    fn numbers<const N: usize>(&self, field: &str, default: [f32; N]) -> [f32; N] {
        self.fields.get(field).and_then(|v| v.numbers.get(..N)?.try_into().ok()).unwrap_or(default)
    }

    fn child(&self, field: &str) -> Option<&Rc<Node>> {
        self.fields.get(field).and_then(|v| v.nodes.first())
    }

    /// Scale, then rotate (axis and angle), then translate.
    fn transform(&self) -> Mat {
        let s = self.numbers("scale", [1.0, 1.0, 1.0]);
        let t = self.numbers("translation", [0.0; 3]);
        let [x, y, z, a] = self.numbers("rotation", [0.0, 0.0, 1.0, 0.0]);
        let l = (x * x + y * y + z * z).sqrt();
        let (x, y, z) = if l > 1e-6 { (x / l, y / l, z / l) } else { (0.0, 0.0, 1.0) };
        let (sn, c) = a.sin_cos();
        let k = 1.0 - c;
        let r = [
            [c + x * x * k, y * x * k + z * sn, z * x * k - y * sn],
            [x * y * k - z * sn, c + y * y * k, z * y * k + x * sn],
            [x * z * k + y * sn, y * z * k - x * sn, c + z * z * k],
        ];
        [r[0].map(|v| v * s[0]), r[1].map(|v| v * s[1]), r[2].map(|v| v * s[2]), t]
    }
}

fn normal(a: V3, b: V3, c: V3) -> V3 {
    let u: V3 = std::array::from_fn(|i| b[i] - a[i]);
    let v: V3 = std::array::from_fn(|i| c[i] - a[i]);
    unit([u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]])
}

fn unit(n: V3) -> V3 {
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if l > 1e-12 {
        n.map(|v| v / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn shape(n: &Node, m: &Mat, out: &mut Vec<Vertex>) {
    let Some(g) = n.child("geometry").filter(|g| g.kind == "IndexedFaceSet") else { return };
    let Some(points) = g.child("coord").and_then(|c| c.fields.get("point")) else { return };
    let points: Vec<V3> = points.numbers.chunks_exact(3).map(|p| apply(m, [p[0], p[1], p[2]])).collect();
    let material = n.child("appearance").and_then(|a| a.child("material"));
    let rgb = material.map_or([0.7; 3], |mt| mt.numbers("diffuseColor", [0.8; 3]));
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u8;
    let color = [byte(rgb[0]), byte(rgb[1]), byte(rgb[2]), 255];
    // Faces are index lists ended by -1; split each into a fan of triangles.
    let index = g.fields.get("coordIndex").map_or(&[][..], |v| &v.numbers);
    let mut tris: Vec<[usize; 3]> = vec![];
    for face in index.split(|&i| i < 0.0) {
        for k in 1..face.len().saturating_sub(1) {
            let t = [face[0] as usize, face[k] as usize, face[k + 1] as usize];
            if t.iter().all(|&i| i < points.len()) && out.len() / 3 + tris.len() < MAX_TRIANGLES {
                tris.push(t);
            }
        }
    }
    let normals: Vec<V3> = tris.iter().map(|t| normal(points[t[0]], points[t[1]], points[t[2]])).collect();
    // Smooth the edges flatter than the crease angle, keep the others sharp.
    let min_dot = g.numbers("creaseAngle", [0.0])[0].min(std::f32::consts::PI).cos();
    let mut around: Vec<Vec<usize>> = vec![vec![]; points.len()];
    for (f, t) in tris.iter().enumerate() {
        t.iter().for_each(|&i| around[i].push(f));
    }
    for (f, t) in tris.iter().enumerate() {
        for &i in t {
            let mut s = [0.0; 3];
            // A vertex shared by very many faces (the centre of a disc) stays flat.
            if around[i].len() <= 64 {
                for &other in &around[i] {
                    let (a, b) = (normals[f], normals[other]);
                    if other == f || a[0] * b[0] + a[1] * b[1] + a[2] * b[2] >= min_dot {
                        s = std::array::from_fn(|k| s[k] + b[k]);
                    }
                }
            } else {
                s = normals[f];
            }
            out.push(Vertex { pos: points[i], normal: unit(s), color });
        }
    }
}

fn walk(n: &Node, m: &Mat, depth: u32, out: &mut Vec<Vertex>) {
    if depth > MAX_DEPTH || out.len() / 3 >= MAX_TRIANGLES {
        return;
    }
    if n.kind == "Shape" {
        shape(n, m, out);
        return;
    }
    let m = if n.kind == "Transform" { compose(m, &n.transform()) } else { *m };
    for child in n.fields.get("children").map_or(&[][..], |v| &v.nodes) {
        walk(child, &m, depth + 1, out);
    }
}

/// The triangles of a VRML file, in its own units and axes.
pub fn read(text: &str) -> Result<Vec<Vertex>, String> {
    if !text.starts_with("#VRML") {
        return Err("not a VRML file".into());
    }
    let mut p = Parser { text, at: 0, defs: HashMap::new() };
    let mut out = vec![];
    while let Some(t) = p.next() {
        if t == "DEF" || t == "USE" || p.peek() == Some("{") {
            let n = p.node(t, 0).ok_or("the VRML file is damaged")?;
            walk(&n, &IDENTITY, 0, &mut out);
        }
    }
    if out.is_empty() {
        return Err("the VRML file has no surfaces".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "#VRML V2.0 utf8\n# comment\n\
        Shape { appearance Appearance { material DEF RED Material { diffuseColor 1 0 0 } }\n\
        geometry IndexedFaceSet { coordIndex [0,1,2,3,-1] coord Coordinate { point [0 0 0, 1 0 0, 1 1 0, 0 1 0] } } }\n\
        Transform { translation 0 0 5 rotation 0 0 1 1.5707963 children [ Shape {\n\
        appearance Appearance { material USE RED }\n\
        geometry IndexedFaceSet { solid FALSE coordIndex [0 1 2 -1] coord Coordinate { point [1 0 0 2 0 0 1 1 0] } } } ] }";

    #[test]
    fn reads_shapes_materials_and_transforms() {
        let v = read(FILE).unwrap();
        assert_eq!(v.len(), 9);
        assert!(v.iter().all(|x| x.color == [255, 0, 0, 255]));
        let p = v[6].pos;
        assert!(p[0].abs() < 1e-4 && (p[1] - 1.0).abs() < 1e-4 && (p[2] - 5.0).abs() < 1e-4, "{:?}", p);
    }

    /// Text fields (`title "…"`, `info ["…"]`) come before the shapes in many exports.
    #[test]
    fn text_fields_and_assemblies_are_skipped() {
        let file = "#VRML V2.0 utf8\r\nWorldInfo\r\n{\r\n\tinfo [\"Generated by a tool\", \"x\"]\r\n\ttitle \"My } Assembly\"\r\n}\r\n\
            DEF Assembly Group\r\n{\r\n\tchildren\r\n\t[\r\n\t\tShape { appearance Appearance { material Material { diffuseColor 0.8 0.8 0.7 } }\r\n\
            \t\tgeometry IndexedFaceSet { creaseAngle 0.5 solid TRUE coord Coordinate { point [ 0 0 0, 1 0 0, 0 1 0 ] } coordIndex [ 0, 1, 2, -1 ] } }\r\n\t]\r\n}\r\n";
        assert_eq!(read(file).unwrap().len(), 3);
    }

    #[test]
    fn damaged_files_are_errors_not_panics() {
        for t in ["", "<html>", "#VRML V2.0 utf8\nShape {", "#VRML V2.0 utf8\n\"unclosed", "#VRML V2.0 utf8\n\"a\\"] {
            assert!(read(t).is_err());
        }
        let deep = format!("#VRML V2.0 utf8\n{}", "Group { children [ ".repeat(5000));
        assert!(read(&deep).is_err());
        for cut in 0..FILE.len() {
            let _ = read(&FILE[..cut]);
        }
    }
}
