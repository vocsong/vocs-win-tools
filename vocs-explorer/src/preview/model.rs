//! 3D models, drawn here without the graphics card, so that they work everywhere.

use crate::sys::long;
use crate::sys::wic::Pixels;
use rayon::prelude::*;
mod threemf;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub points: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// The triangles look out of the thing the right way round, so their backs can be left out.
    low: [f32; 3],
    high: [f32; 3],
}

const LARGEST: u64 = 600 << 20;
/// More points or triangles than this are not kept. A model can have the same part in it again and
/// again, so this does not follow from the size of the file.
const MOST: usize = 40_000_000;

pub fn load(path: &Path, ending: &str) -> Option<Mesh> {
    if std::fs::metadata(long(path)).ok()?.len() > LARGEST {
        return None;
    }
    let bytes = std::fs::read(long(path)).ok()?;
    let (points, triangles) = match ending {
        "stl" => stl(&bytes)?,
        "obj" => obj(&bytes)?,
        "ply" => ply(&bytes)?,
        "glb" => glb(&bytes)?,
        "3mf" => threemf::read(&bytes)?,
        _ => return None,
    };
    Mesh::new(points, triangles, matches!(ending, "obj" | "glb"))
}

type Raw = (Vec<[f32; 3]>, Vec<[u32; 3]>);

impl Mesh {
    fn new(mut points: Vec<[f32; 3]>, mut triangles: Vec<[u32; 3]>, y_up: bool) -> Option<Self> {
        let count = points.len() as u32;
        points.iter_mut().for_each(|p| {
            if y_up {
                *p = [p[0], -p[2], p[1]];
            }
        });
        let fine = |i: u32| i < count && points[i as usize].iter().all(|c| c.is_finite());
        triangles.retain(|t| t.iter().all(|&i| fine(i)));
        if triangles.is_empty() {
            return None;
        }
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        for i in triangles.iter().flatten() {
            for (axis, v) in points[*i as usize].into_iter().enumerate() {
                low[axis] = low[axis].min(v);
                high[axis] = high[axis].max(v);
            }
        }
        Some(Self { points, triangles, low, high })
    }

    pub fn extent(&self) -> [f32; 3] {
        std::array::from_fn(|i| self.high[i] - self.low[i])
    }

    /// Seen from `turn` around and `tilt` above, both in radians. At a zoom of 1 it always fits.
    pub fn draw(&self, size: [usize; 2], turn: f32, tilt: f32, zoom: f32, ink: [u8; 3]) -> Pixels {
        let [w, h] = size.map(|n| n.max(1));
        let middle: [f32; 3] = std::array::from_fn(|i| (self.low[i] + self.high[i]) / 2.0);
        let radius = self.extent().iter().map(|e| e * e).sum::<f32>().sqrt().max(1e-9) / 2.0;
        let scale = w.min(h) as f32 / 2.0 / radius * 0.95 * zoom;
        let ((st, ct), (sp, cp)) = (turn.sin_cos(), tilt.sin_cos());
        // Right, down, and away from the eye.
        let view = |p: &[f32; 3]| {
            let [x, y, z]: [f32; 3] = std::array::from_fn(|i| p[i] - middle[i]);
            let (right, back) = (x * ct + y * st, -x * st + y * ct);
            let up = z * cp + back * sp;
            let depth = back * cp - z * sp;
            [w as f32 / 2.0 + right * scale, h as f32 / 2.0 - up * scale, depth * scale]
        };
        let seen: Vec<[f32; 3]> = self.points.par_iter().with_min_len(4096).map(view).collect();
        const BAND: usize = 32;
        // Sort triangles into bands first, so that every thread has a part of the picture alone.
        let bands = h.div_ceil(BAND);
        let mut inside: Vec<Vec<u32>> = vec![Vec::new(); bands];
        for (i, t) in self.triangles.iter().enumerate() {
            let y = t.map(|p| seen[p as usize][1]);
            let (top, bottom) = (y[0].min(y[1]).min(y[2]), y[0].max(y[1]).max(y[2]));
            if bottom < 0.0 || top >= h as f32 {
                continue;
            }
            let first = (top.max(0.0) as usize) / BAND;
            let last = (bottom as usize / BAND).min(bands - 1);
            inside[first..=last].iter_mut().for_each(|b| b.push(i as u32));
        }
        let mut rgba = vec![0u8; w * h * 4];
        rgba.par_chunks_mut(w * 4 * BAND).zip(inside).enumerate().for_each(
            |(band, (out, list))| {
                let rows = out.len() / (w * 4);
                let mut depth = vec![f32::MAX; w * rows];
                for i in list {
                    let [a, b, c] = self.triangles[i as usize].map(|p| seen[p as usize]);
                    fill([a, b, c], band * BAND, w, rows, ink, out, &mut depth);
                }
            },
        );
        Pixels { size: [w, h], rgba }
    }
}

fn fill(
    [a, b, c]: [[f32; 3]; 3],
    top: usize,
    w: usize,
    rows: usize,
    ink: [u8; 3],
    out: &mut [u8],
    depth: &mut [f32],
) {
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() < 1e-9 {
        return;
    }
    // How much the surface faces the light, which stands to the upper left of the eye. Many files
    // have some triangles the wrong way round, so both sides are lit the same.
    let (u, v): ([f32; 3], [f32; 3]) =
        (std::array::from_fn(|i| b[i] - a[i]), std::array::from_fn(|i| c[i] - a[i]));
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let length = n.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-20);
    let side = if n[2] > 0.0 { -1.0 } else { 1.0 };
    let n = n.map(|c| c / length * side);
    let light = (n[0] * -0.42 + n[1] * -0.58 + n[2] * -0.70).max(0.0);
    let shade = 0.24 + 0.76 * light;
    let color = ink.map(|c| (f32::from(c) * shade) as u8);

    let x = [a[0], b[0], c[0]];
    let y = [a[1], b[1], c[1]];
    let least = |v: [f32; 3]| v[0].min(v[1]).min(v[2]);
    let most = |v: [f32; 3]| v[0].max(v[1]).max(v[2]);
    let (left, right) =
        (least(x).floor().max(0.0) as usize, most(x).ceil().clamp(0.0, w as f32) as usize);
    let (first, last) = (
        (least(y).floor().max(0.0) as usize).max(top),
        (most(y).ceil().max(0.0) as usize).min(top + rows),
    );
    for py in first..last {
        for px in left..right {
            let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
            let part = |p: [f32; 3], q: [f32; 3]| {
                ((q[0] - p[0]) * (cy - p[1]) - (q[1] - p[1]) * (cx - p[0])) / area
            };
            let (wc, wa) = (part(a, b), part(b, c));
            let wb = 1.0 - wa - wc;
            if wa < 0.0 || wb < 0.0 || wc < 0.0 {
                continue;
            }
            let z = wa * a[2] + wb * b[2] + wc * c[2];
            let i = (py - top) * w + px;
            if z < depth[i] {
                depth[i] = z;
                out[i * 4..i * 4 + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }
    }
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

fn stl(b: &[u8]) -> Option<Raw> {
    let mut points = Vec::new();
    let count = le32(b, 80).map(|n| n as usize);
    if let Some(n) =
        count.filter(|n| n.checked_mul(50).is_some_and(|s| s + 84 <= b.len()) && *n > 0)
    {
        for t in b[84..84 + n * 50].as_chunks::<50>().0 {
            for p in 0..3 {
                let at = |i: usize| {
                    f32::from_le_bytes(*t[12 + p * 12 + i * 4..].first_chunk().expect("50 bytes"))
                };
                points.push([at(0), at(1), at(2)]);
            }
        }
    } else {
        // Written as text.
        for line in std::str::from_utf8(b).ok()?.lines() {
            if let Some(rest) = line.trim_start().strip_prefix("vertex") {
                points.push(three(rest)?);
            }
        }
    }
    let triangles = (0..points.len() as u32 / 3).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect();
    Some((points, triangles))
}

fn three(text: &str) -> Option<[f32; 3]> {
    let mut n = text.split_ascii_whitespace().map(|n| n.parse().ok());
    Some([n.next()??, n.next()??, n.next()??])
}

/// Cuts a face with many corners into triangles.
fn fan(corners: &[u32], out: &mut Vec<[u32; 3]>) {
    out.extend((2..corners.len()).map(|i| [corners[0], corners[i - 1], corners[i]]));
}

fn obj(b: &[u8]) -> Option<Raw> {
    let text = String::from_utf8_lossy(b);
    let (mut points, mut triangles, mut corners) = (Vec::new(), Vec::new(), Vec::new());
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("v ") {
            points.push(three(rest)?);
        } else if let Some(rest) = line.strip_prefix("f ") {
            corners.clear();
            for c in rest.split_ascii_whitespace() {
                let i: i64 = c.split('/').next()?.parse().ok()?;
                // They count from one, or back from the last.
                corners.push(if i < 0 { points.len() as i64 + i } else { i - 1 }.try_into().ok()?);
            }
            fan(&corners, &mut triangles);
        }
    }
    Some((points, triangles))
}

fn ply(b: &[u8]) -> Option<Raw> {
    let end = memchr::memmem::find(b, b"end_header")?;
    let head = std::str::from_utf8(&b[..end]).ok()?;
    if !head.starts_with("ply") {
        return None;
    }
    let data = &b[end + memchr::memchr(b'\n', &b[end..])? + 1..];
    let (mut points, mut triangles, mut corners) = (Vec::new(), Vec::new(), Vec::new());
    let mut elements: Vec<(&str, usize, Vec<Vec<&str>>)> = Vec::new();
    for line in head.lines() {
        let words: Vec<&str> = line.split_ascii_whitespace().collect();
        match words[..] {
            ["element", name, n] => elements.push((name, n.parse().ok()?, Vec::new())),
            ["property", ..] => elements.last_mut()?.2.push(words[1..].to_vec()),
            _ => {}
        }
    }
    let axis = |props: &[Vec<&str>], name: &str| props.iter().position(|p| p.last() == Some(&name));
    if head.contains("format ascii") {
        let mut lines = std::str::from_utf8(data).ok()?.lines();
        for (name, n, props) in &elements {
            let at = [axis(props, "x"), axis(props, "y"), axis(props, "z")];
            for _ in 0..*n {
                let v: Vec<f32> =
                    lines.next()?.split_ascii_whitespace().filter_map(|n| n.parse().ok()).collect();
                if *name == "vertex" {
                    points.push([*v.get(at[0]?)?, *v.get(at[1]?)?, *v.get(at[2]?)?]);
                } else if *name == "face" {
                    corners.clear();
                    corners.extend(v.get(1..=*v.first()? as usize)?.iter().map(|&c| c as u32));
                    fan(&corners, &mut triangles);
                }
            }
        }
        return Some((points, triangles));
    }
    let little = head.contains("binary_little_endian");
    let mut at = 0;
    let mut read = |kind: &str| -> Option<f64> {
        let size = match kind {
            "char" | "uchar" | "int8" | "uint8" => 1,
            "short" | "ushort" | "int16" | "uint16" => 2,
            "double" | "float64" => 8,
            _ => 4,
        };
        let mut v = [0u8; 8];
        v[..size].copy_from_slice(data.get(at..at + size)?);
        at += size;
        if !little {
            v[..size].reverse();
        }
        let whole = u64::from_le_bytes(v);
        Some(match kind {
            "float" | "float32" => f64::from(f32::from_bits(whole as u32)),
            "double" | "float64" => f64::from_bits(whole),
            "char" | "int8" => f64::from(whole as i8),
            "short" | "int16" => f64::from(whole as i16),
            "int" | "int32" => f64::from(whole as i32),
            _ => whole as f64,
        })
    };
    // Without a property, nothing would be read, however many there are said to be.
    for (name, n, props) in elements.iter().filter(|e| !e.2.is_empty()) {
        let xyz = [axis(props, "x"), axis(props, "y"), axis(props, "z")];
        for _ in 0..*n {
            let mut p = [0.0; 3];
            for (i, prop) in props.iter().enumerate() {
                if prop[0] == "list" {
                    let count = read(prop.get(1)?)? as usize;
                    corners.clear();
                    for _ in 0..count {
                        corners.push(read(prop.get(2)?)? as u32);
                    }
                    if *name == "face" && prop.last().is_some_and(|n| n.starts_with("vertex_ind")) {
                        fan(&corners, &mut triangles);
                    }
                } else {
                    let v = read(prop[0])?;
                    if let Some(axis) = xyz.iter().position(|a| *a == Some(i)) {
                        p[axis] = v as f32;
                    }
                }
            }
            if *name == "vertex" {
                points.push(p);
            }
        }
    }
    Some((points, triangles))
}

type Matrix = [[f32; 4]; 4];

fn times(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|c| std::array::from_fn(|r| (0..4).map(|k| a[k][r] * b[c][k]).sum()))
}

const SAME: Matrix = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];

fn glb(b: &[u8]) -> Option<Raw> {
    glb_up_to(b, MOST)
}

fn glb_up_to(b: &[u8], most: usize) -> Option<Raw> {
    if !b.starts_with(b"glTF") {
        return None;
    }
    let length = le32(b, 12)? as usize;
    let json: serde_json::Value =
        serde_json::from_slice(b.get(20..20usize.checked_add(length)?)?).ok()?;
    let data = b.get(20 + length + 8..)?;
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    // Every number of one accessor, one after the other.
    let numbers = |index: &serde_json::Value, parts: usize| -> Option<Vec<f32>> {
        let a = &json["accessors"][index.as_u64()? as usize];
        let v = &json["bufferViews"][a["bufferView"].as_u64()? as usize];
        let start = (v["byteOffset"].as_u64().unwrap_or(0) + a["byteOffset"].as_u64().unwrap_or(0))
            as usize;
        let kind = a["componentType"].as_u64()?;
        let size = match kind {
            5121 => 1,
            5123 => 2,
            _ => 4,
        };
        // No less, or all of them could lie in the same place.
        let step = (v["byteStride"].as_u64().unwrap_or(0) as usize).max(size * parts);
        let mut out = Vec::new();
        for i in 0..a["count"].as_u64()? as usize {
            for p in 0..parts {
                let c = data.get(start + i * step + p * size..)?;
                out.push(match kind {
                    5121 => f32::from(*c.first()?),
                    5123 => f32::from(u16::from_le_bytes(*c.first_chunk()?)),
                    5126 => f32::from_le_bytes(*c.first_chunk()?),
                    // Too large for a float to hold exactly, so keep the bits.
                    _ => f32::from_bits(u32::from_le_bytes(*c.first_chunk()?)),
                });
            }
        }
        Some(out)
    };
    let whole = |index: &serde_json::Value| -> Option<Vec<u32>> {
        let kind = json["accessors"][index.as_u64()? as usize]["componentType"].as_u64()?;
        let n = numbers(index, 1)?;
        Some(n.into_iter().map(|n| if kind == 5125 { n.to_bits() } else { n as u32 }).collect())
    };
    let scene = &json["scenes"][json["scene"].as_u64().unwrap_or(0) as usize]["nodes"];
    // Each part counts as often as it is used.
    const PARTS: usize = 500_000;
    let nodes = scene.as_array()?.iter().take(PARTS);
    let mut nodes: Vec<(u64, Matrix, u8)> =
        nodes.filter_map(|n| Some((n.as_u64()?, SAME, 0))).collect();
    let mut seen = 0;
    while let Some((i, above, depth)) = nodes.pop() {
        seen += 1;
        if seen > PARTS {
            break;
        }
        let node = &json["nodes"][i as usize];
        let list = |name: &str| -> Option<Vec<f32>> {
            node[name]
                .as_array()
                .map(|a| a.iter().map(|n| n.as_f64().unwrap_or(0.0) as f32).collect())
        };
        let own = if let Some(m) = list("matrix").filter(|m| m.len() == 16) {
            std::array::from_fn(|c| std::array::from_fn(|r| m[c * 4 + r]))
        } else {
            let s = list("scale").filter(|s| s.len() == 3).unwrap_or(vec![1.0; 3]);
            let t = list("translation").filter(|t| t.len() == 3).unwrap_or(vec![0.0; 3]);
            let q = list("rotation").filter(|q| q.len() == 4).unwrap_or(vec![0.0, 0.0, 0.0, 1.0]);
            let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
            [
                [
                    (1. - 2. * (y * y + z * z)) * s[0],
                    2. * (x * y + z * w) * s[0],
                    2. * (x * z - y * w) * s[0],
                    0.,
                ],
                [
                    2. * (x * y - z * w) * s[1],
                    (1. - 2. * (x * x + z * z)) * s[1],
                    2. * (y * z + x * w) * s[1],
                    0.,
                ],
                [
                    2. * (x * z + y * w) * s[2],
                    2. * (y * z - x * w) * s[2],
                    (1. - 2. * (x * x + y * y)) * s[2],
                    0.,
                ],
                [t[0], t[1], t[2], 1.],
            ]
        };
        let matrix = times(&above, &own);
        // Files that go round in circles would never end.
        if depth < 32 && nodes.len() < 100_000 {
            let children = node["children"].as_array().into_iter().flatten().take(PARTS);
            nodes.extend(children.filter_map(|c| Some((c.as_u64()?, matrix, depth + 1))));
        }
        let Some(mesh) = node["mesh"].as_u64() else { continue };
        for part in json["meshes"][mesh as usize]["primitives"].as_array().into_iter().flatten() {
            if points.len() > most || triangles.len() > most {
                break;
            }
            if part["mode"].as_u64().unwrap_or(4) != 4 {
                continue;
            }
            // Packed in ways that need a decoder of their own.
            let Some(places) = numbers(&part["attributes"]["POSITION"], 3) else { continue };
            let base = points.len() as u32;
            points.extend(places.as_chunks::<3>().0.iter().map(|p| -> [f32; 3] {
                std::array::from_fn(|r| {
                    matrix[0][r] * p[0] + matrix[1][r] * p[1] + matrix[2][r] * p[2] + matrix[3][r]
                })
            }));
            let order =
                whole(&part["indices"]).unwrap_or_else(|| (0..places.len() as u32 / 3).collect());
            triangles
                .extend(order.as_chunks::<3>().0.iter().map(|t| t.map(|i| base.saturating_add(i))));
        }
    }
    Some((points, triangles))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// One triangle in the plane of the screen, seen from the front.
    const CORNERS: [[f32; 3]; 3] = [[0., 0., 0.], [10., 0., 0.], [0., 0., 10.]];

    fn is_corner(raw: Option<Raw>) {
        let (p, t) = raw.unwrap();
        assert_eq!((p.as_slice(), t.as_slice()), (&CORNERS[..], &[[0, 1, 2]][..]));
    }

    #[test]
    fn every_format_gives_the_same_triangle() {
        let mut b = vec![0; 80];
        b.extend(1u32.to_le_bytes());
        b.extend([0; 12]);
        CORNERS.iter().flatten().for_each(|c| b.extend(c.to_le_bytes()));
        b.extend([0, 0]);
        is_corner(stl(&b));
        is_corner(stl(b"solid x\nfacet normal 0 0 0\nouter loop\nvertex 0 0 0\nvertex 10 0 0\n vertex 0 0 1e1\nendloop"));
        is_corner(obj(b"v 0 0 0\nv 10 0 0\nv 0 0 10\nf 1/1/1 2 -1\n"));
        is_corner(ply(b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n10 0 0\n0 0 10\n3 0 1 2\n"));
        let mut b = b"ply\nformat binary_little_endian 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty uchar red\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n".to_vec();
        for [x, y, z] in CORNERS {
            b.extend(x.to_le_bytes());
            b.extend(y.to_le_bytes());
            b.push(7);
            b.extend(z.to_le_bytes());
        }
        b.push(3);
        [0i32, 1, 2].iter().for_each(|i| b.extend(i.to_le_bytes()));
        is_corner(ply(&b));

        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("3D/3dmodel.model", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(br#"<model><resources><object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="0" z="10"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#).unwrap();
        is_corner(threemf::read(zip.finish().unwrap().get_ref()));

        let mut json = br#"{"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0,"scale":[2,2,2]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}],"accessors":[{"bufferView":0,"componentType":5126,"count":3},{"bufferView":1,"componentType":5123,"count":3}],"bufferViews":[{"byteLength":36},{"byteOffset":36,"byteLength":6}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut b = b"glTF\x02\0\0\0\0\0\0\0".to_vec();
        b.extend((json.len() as u32).to_le_bytes());
        b.extend(b"JSON");
        b.extend(json);
        b.extend([0; 8]);
        CORNERS.iter().flatten().for_each(|c| b.extend((c / 2.0).to_le_bytes()));
        [0u16, 1, 2].iter().for_each(|i| b.extend(i.to_le_bytes()));
        is_corner(glb(&b));
    }

    #[test]
    fn the_nearest_surface_is_seen() {
        // A small square in front of a large one, both facing the viewer.
        let square = |s: f32, y: f32| [[-s, y, -s], [s, y, -s], [s, y, s], [-s, y, s]];
        let points = [square(10., 5.), square(2., -5.)].concat();
        let triangles = vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
        let mut mesh = Mesh::new(points, triangles, false).unwrap();
        let p = mesh.draw([101, 101], 0.0, 0.0, 1.0, [200, 200, 200]);
        let alpha = |x: usize, y: usize| p.rgba[(y * 101 + x) * 4 + 3];
        assert_eq!((alpha(50, 50), alpha(0, 0)), (255, 0));
        // Lean the small one, so that it has another shade.
        for i in 4..8 {
            mesh.points[i][1] += mesh.points[i][0] * 0.8;
        }
        let q = mesh.draw([101, 101], 0.0, 0.0, 1.0, [200, 200, 200]);
        let at = |p: &Pixels, x: usize| p.rgba[(50 * 101 + x) * 4];
        assert_ne!(at(&q, 50), at(&q, 25), "the small one covers the large one");
        assert_eq!(mesh.extent()[0], 20.0);
        assert!(Mesh::new(vec![[0.; 3]], vec![[0, 1, 2]], false).is_none());
    }

    fn packed(json: &str, data: &[u8]) -> Vec<u8> {
        let mut b = b"glTF\x02\0\0\0\0\0\0\0".to_vec();
        b.extend((json.len() as u32).to_le_bytes());
        b.extend(b"JSON");
        b.extend(json.as_bytes());
        b.extend([0; 8]);
        b.extend(data);
        b
    }

    /// Whatever a file says, a few bytes must not become millions of points.
    #[test]
    fn a_model_costs_only_what_is_in_it() {
        let points = |raw: Option<Raw>| raw.map_or(0, |(points, _)| points.len());
        let empty = b"ply\nformat binary_little_endian 1.0\nelement vertex 3000000\nend_header\n";
        assert_eq!(points(ply(empty)), 0, "points without a place");

        let model = |nodes: &str, count: u32| {
            let json = format!(
                r#"{{"scenes":[{{"nodes":[0]}}],"nodes":[{nodes}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":{count}}}],"bufferViews":[{{"byteStride":0}}]}}"#
            );
            points(glb(&packed(&json, &[0; 36])))
        };
        assert_eq!(model(r#"{"mesh":0}"#, 3), 3);
        assert_eq!(model(r#"{"mesh":0}"#, 3_000_000), 0, "all of them at the same place");
        // Every part has the next one in it twice, so there are a million of the last.
        let parts = (1..=20).map(|i| format!(r#"{{"children":[{i},{i}]}}"#));
        let nested: Vec<String> = parts.chain([r#"{"mesh":0}"#.to_owned()]).collect();
        let all = model(&nested.join(","), 3);
        assert!(all < 2_000_000, "{all} points");

        // A hundred parts with three points each, and all with the same thousand triangles.
        let part = r#"{"attributes":{"POSITION":0},"indices":1}"#;
        let json = format!(
            r#"{{"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{}]}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3}},{{"bufferView":1,"componentType":5121,"count":3000}}],"bufferViews":[{{}},{{"byteOffset":36}}]}}"#,
            [part; 100].join(",")
        );
        let file = packed(&json, &[0; 3036]);
        assert_eq!(glb(&file).unwrap().1.len(), 100_000);
        assert_eq!(glb_up_to(&file, 5_000).unwrap().1.len(), 6_000, "one part more at most");
    }
}
