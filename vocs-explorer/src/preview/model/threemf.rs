//! The build is a list of instances. A mesh may be unused, repeated, or nested inside
//! components. Resolve production-part references within this package only.

use super::{LARGEST, Matrix, Raw, SAME, times};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};

type Key = (String, u32);
type Instance = (Key, Matrix);
enum Object {
    Mesh(Raw),
    Components(Vec<Instance>),
}

fn instance(node: Node<'_, '_>, part: &str, unit: f32) -> Option<Instance> {
    let id = node.attribute("objectid")?.parse().ok()?;
    let file = node.attributes().find(|a| a.name() == "path").map(|a| a.value()).unwrap_or(part);
    let mut transform = SAME;
    if let Some(text) = node.attribute("transform") {
        // 3MF stores three basis vectors followed by translation in model units.
        let mut numbers = text.split_ascii_whitespace();
        for row in &mut transform {
            for v in &mut row[..3] {
                *v = numbers.next()?.parse().ok()?;
                if !v.is_finite() {
                    return None;
                }
            }
        }
        if numbers.next().is_some() {
            return None;
        }
        for v in &mut transform[3][..3] {
            *v *= unit;
        }
    }
    Some(((file.trim_start_matches('/').to_owned(), id), transform))
}

fn mesh(node: Node<'_, '_>, unit: f32) -> Option<Raw> {
    let mut points = Vec::new();
    let mut triangles = Vec::new();
    let vertices = node.children().find(|n| n.has_tag_name("vertices"))?;
    for vertex in vertices.children().filter(|n| n.has_tag_name("vertex")) {
        let coord = |axis| Some(vertex.attribute(axis)?.parse::<f32>().ok()? * unit);
        points.push([coord("x")?, coord("y")?, coord("z")?]);
    }
    let faces = node.children().find(|n| n.has_tag_name("triangles"))?;
    for triangle in faces.children().filter(|n| n.has_tag_name("triangle")) {
        let index = |key| {
            triangle.attribute(key)?.parse::<u32>().ok().filter(|i| (*i as usize) < points.len())
        };
        triangles.push([index("v1")?, index("v2")?, index("v3")?]);
    }
    (!triangles.is_empty()).then_some((points, triangles))
}

fn parse(
    text: &str,
    part: &str,
    objects: &mut HashMap<Key, Object>,
    build: Option<&mut Vec<Instance>>,
) -> Option<()> {
    let opts = ParsingOptions { nodes_limit: 2_000_000, ..Default::default() };
    let doc = Document::parse_with_options(text, opts).ok()?;
    let model = doc.root_element();
    let unit = match model.attribute("unit").unwrap_or("millimeter") {
        "micron" => 0.001,
        "millimeter" => 1.,
        "centimeter" => 10.,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.,
        _ => return None,
    };
    for required in
        model.attribute("requiredextensions").unwrap_or_default().split_ascii_whitespace()
    {
        if !model.lookup_namespace_uri(Some(required))?.contains("/production/") {
            return None;
        }
    }
    let resources = model.children().find(|n| n.has_tag_name("resources"))?;
    for object in resources.children().filter(|n| n.has_tag_name("object")) {
        let id = object.attribute("id")?.parse().ok()?;
        let value = if let Some(node) = object.children().find(|n| n.has_tag_name("mesh")) {
            Object::Mesh(mesh(node, unit)?)
        } else {
            let group = object.children().find(|n| n.has_tag_name("components"))?;
            let components = group
                .children()
                .filter(|n| n.has_tag_name("component"))
                .map(|n| instance(n, part, unit))
                .collect::<Option<Vec<_>>>()?;
            if components.is_empty() {
                return None;
            }
            Object::Components(components)
        };
        if objects.insert((part.to_owned(), id), value).is_some() {
            return None;
        }
    }
    if let Some(build) = build {
        let items = model.children().find(|n| n.has_tag_name("build"))?;
        for item in items.children().filter(|n| n.has_tag_name("item")) {
            build.push(instance(item, part, unit)?);
        }
    }
    Some(())
}

pub(super) fn read(bytes: &[u8]) -> Option<Raw> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let has_rels = zip.index_for_name("_rels/.rels").is_some();
    let mut remaining = LARGEST;
    let mut read_part = |name: &str| {
        let mut text = String::new();
        zip.by_name(name)
            .ok()?
            .take(remaining.min(128 << 20) + 1)
            .read_to_string(&mut text)
            .ok()?;
        if text.len() > 128 << 20 {
            return None;
        }
        remaining = remaining.checked_sub(text.len() as u64)?;
        Some(text)
    };
    let root = if has_rels {
        let text = read_part("_rels/.rels")?;
        let doc = Document::parse(&text).ok()?;
        let rel = doc.descendants().find(|node| {
            node.has_tag_name("Relationship")
                && node.attribute("Type").is_some_and(|kind| kind.ends_with("/3dmodel"))
        })?;
        rel.attribute("Target")?.trim_start_matches('/').to_owned()
    } else {
        "3D/3dmodel.model".to_owned()
    };
    let mut objects = HashMap::new();
    let mut build = Vec::new();
    parse(&read_part(&root)?, &root, &mut objects, Some(&mut build))?;
    let mut loaded = HashSet::from([root]);
    let mut pending: Vec<_> = build.into_iter().rev().map(|(key, m)| (key, m, 0)).collect();
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    // Limit expanded geometry as well as compressed input, and never accept a partial build.
    let mut budget = 100_000usize;
    while let Some((key, m, depth)) = pending.pop() {
        budget = budget.checked_sub(1)?;
        if depth > 48 {
            return None;
        }
        if loaded.insert(key.0.clone()) {
            parse(&read_part(&key.0)?, &key.0, &mut objects, None)?;
        }
        match objects.get(&key)? {
            Object::Components(group) => {
                if group.len() + pending.len() > budget {
                    return None;
                }
                pending
                    .extend(group.iter().rev().map(|(k, t)| (k.clone(), times(&m, t), depth + 1)));
            }
            Object::Mesh((vertices, faces)) => {
                if points.len() + vertices.len() > 5_000_000
                    || triangles.len() + faces.len() > 5_000_000
                {
                    return None;
                }
                let base = points.len() as u32;
                for p in vertices {
                    let v: [f32; 3] = std::array::from_fn(|r| {
                        m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r]
                    });
                    if !v.iter().all(|x| x.is_finite()) {
                        return None;
                    }
                    points.push(v);
                }
                triangles.extend(faces.iter().map(|t| t.map(|i| base + i)));
            }
        }
    }
    (!triangles.is_empty()).then_some((points, triangles))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn build_resolves_repeated_and_nested_parts_in_millimetres() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut add = |name: &str, xml: &str| {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        };
        add(
            "_rels/.rels",
            r#"<Relationships><Relationship Target="/3D/main.model" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#,
        );
        add(
            "3D/main.model",
            r#"<model unit="centimeter" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06">
            <resources><object id="2"><components><component p:path="/3D/body.model" objectid="1" transform="1 0 0 0 1 0 0 0 1 0 2 0"/></components></object></resources>
            <build><item objectid="2"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 2 0 0"/></build></model>"#,
        );
        let shape = r#"<mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="10" z="0"/><vertex x="0" y="0" z="10"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/><triangle v1="0" v2="3" v3="2"/><triangle v1="1" v2="2" v3="3"/></triangles></mesh>"#;
        add(
            "3D/body.model",
            &format!(
                r#"<model><resources><object id="1">{shape}</object><object id="3">{shape}</object></resources></model>"#
            ),
        );
        let (points, triangles) = read(zip.finish().unwrap().get_ref()).unwrap();
        let model = super::super::Mesh::new(points, triangles, false).unwrap();
        assert_eq!(model.extent(), [30., 10., 10.]);
        assert_eq!(model.low, [0., 20., 0.]);
        assert_eq!(model.triangles.len(), 8);
    }
}
