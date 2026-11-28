//! 3MF parts: the zip package a slicer or CAD tool writes, read into one surface in
//! millimetres, meshed like an STL.
//!
//! Handles the parts of the format that place geometry: the model's unit, every build
//! item with its transform, objects made of components (nested, with their own
//! transforms), and components kept in other model files of the package (the production
//! extension, as Bambu Studio and PrusaSlicer write them). Colours, materials, slices and
//! beam lattices are ignored; support objects are left out.

use crate::stl::{self, Surface};
use anyhow::{Context, Result, bail};
use quick_xml::events::{BytesStart, Event};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

/// 3×4 affine transform, 3MF order: a point (x, y, z) maps to
/// (x·m0 + y·m3 + z·m6 + m9, x·m1 + y·m4 + z·m7 + m10, x·m2 + y·m5 + z·m8 + m11).
type Transform = [f64; 12];

const IDENTITY: Transform = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

/// `a` applied first, then `b`.
fn then(a: &Transform, b: &Transform) -> Transform {
    let mut r = [0.0; 12];
    for i in 0..4 {
        for j in 0..3 {
            let mut v = if i == 3 { b[9 + j] } else { 0.0 };
            for k in 0..3 {
                v += a[3 * i + k] * b[3 * k + j];
            }
            r[3 * i + j] = v;
        }
    }
    r
}

fn apply(m: &Transform, p: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|j| p[0] * m[j] + p[1] * m[3 + j] + p[2] * m[6 + j] + m[9 + j])
}

#[derive(Default)]
struct Object {
    kind_model: bool,
    vertices: Vec<[f64; 3]>,
    triangles: Vec<[u32; 3]>,
    /// (model file, object id, transform)
    components: Vec<(String, u32, Transform)>,
}

#[derive(Default)]
struct Model {
    /// Millimetres per model unit.
    scale: f64,
    objects: HashMap<u32, Object>,
    /// (object id, transform)
    build: Vec<(u32, Transform)>,
}

/// Read a 3MF file into one welded surface in millimetres.
pub fn read(path: &Path) -> Result<Surface> {
    let file = std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).with_context(|| format!("{} is not a 3MF package", path.display()))?;
    let root = root_model(&mut zip).unwrap_or_else(|| "3D/3dmodel.model".into());
    let mut models: HashMap<String, Model> = HashMap::new();
    load(&mut zip, &root, &mut models)?;
    let mut tris: Vec<[[f32; 3]; 3]> = Vec::new();
    let build = models[&root].build.clone();
    if build.is_empty() {
        bail!("{} has nothing on its build plate", path.display());
    }
    let s = models[&root].scale;
    for (id, mut m) in build {
        for v in &mut m[9..] {
            *v *= s;
        }
        place(&mut zip, &mut models, &root, id, &m, 0, &mut tris)?;
    }
    if tris.is_empty() {
        bail!("{} has no triangles", path.display());
    }
    Ok(stl::weld(&tris))
}

/// Add the triangles of `id` in `file`, moved by `m`, in millimetres.
fn place<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    models: &mut HashMap<String, Model>,
    file: &str,
    id: u32,
    m: &Transform,
    depth: usize,
    out: &mut Vec<[[f32; 3]; 3]>,
) -> Result<()> {
    if depth > 32 {
        bail!("3MF components nest too deeply (a loop?)");
    }
    load(zip, file, models)?;
    let model = &models[file];
    let obj = model.objects.get(&id).with_context(|| format!("3MF object {id} is missing from {file}"))?;
    if !obj.kind_model {
        return Ok(());
    }
    // Every model file states its own unit: scale the geometry to millimetres before it
    // is moved (the transforms' offsets are scaled by their own file's unit).
    let s = model.scale;
    for t in &obj.triangles {
        let p = t.map(|i| {
            let v = obj.vertices[i as usize];
            apply(m, [v[0] * s, v[1] * s, v[2] * s]).map(|x| x as f32)
        });
        out.push(p);
    }
    let comps = obj.components.clone();
    for (f, cid, cm) in comps {
        let f = if f.is_empty() { file.to_string() } else { f };
        // Component offsets are in the unit of the file that holds the component.
        let mut cm = cm;
        for v in &mut cm[9..] {
            *v *= s;
        }
        place(zip, models, &f, cid, &then(&cm, m), depth + 1, out)?;
    }
    Ok(())
}

/// The package's main model, named in _rels/.rels.
fn root_model<R: Read + std::io::Seek>(zip: &mut zip::ZipArchive<R>) -> Option<String> {
    let mut text = String::new();
    zip.by_name("_rels/.rels").ok()?.read_to_string(&mut text).ok()?;
    let mut r = quick_xml::Reader::from_str(&text);
    loop {
        match r.read_event().ok()? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"Relationship" => {
                let ty = attr(&e, b"Type").unwrap_or_default();
                if ty.ends_with("/3dmodel") {
                    return attr(&e, b"Target").map(|t| t.trim_start_matches('/').to_string());
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

#[allow(deprecated)] // normalized_value needs the document's XML version; 3MF is XML 1.0 with plain values
fn attr(e: &BytesStart, name: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name).and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

fn num(e: &BytesStart, name: &[u8]) -> Result<f64> {
    attr(e, name).and_then(|v| v.trim().parse().ok()).with_context(|| format!("3MF value '{}' is missing", String::from_utf8_lossy(name)))
}

fn transform(e: &BytesStart) -> Result<Transform> {
    let Some(t) = attr(e, b"transform") else { return Ok(IDENTITY) };
    let v: Vec<f64> = t.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    if v.len() != 12 {
        bail!("3MF transform '{t}' does not have 12 numbers");
    }
    Ok(v.try_into().unwrap())
}

fn unit_scale(unit: &str) -> Result<f64> {
    Ok(match unit {
        "micron" => 1e-3,
        "millimeter" | "" => 1.0,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        u => bail!("unknown 3MF unit '{u}'"),
    })
}

/// Parse one model file of the package (once).
fn load<R: Read + std::io::Seek>(zip: &mut zip::ZipArchive<R>, file: &str, models: &mut HashMap<String, Model>) -> Result<()> {
    if models.contains_key(file) {
        return Ok(());
    }
    let mut text = String::new();
    zip.by_name(file)
        .with_context(|| format!("the 3MF package has no {file}"))?
        .read_to_string(&mut text)
        .with_context(|| format!("reading {file} from the 3MF package"))?;
    let mut model = Model { scale: 1.0, ..Default::default() };
    let mut r = quick_xml::Reader::from_str(&text);
    let mut current: Option<(u32, Object)> = None;
    loop {
        let ev = r.read_event().with_context(|| format!("{file} is not valid XML"))?;
        let (e, empty) = match &ev {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) => {
                if e.local_name().as_ref() == b"object"
                    && let Some((id, o)) = current.take()
                {
                    model.objects.insert(id, o);
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        match e.local_name().as_ref() {
            b"model" => model.scale = unit_scale(attr(e, b"unit").unwrap_or_default().as_str())?,
            b"object" => {
                let id = num(e, b"id")? as u32;
                let ty = attr(e, b"type").unwrap_or_else(|| "model".into());
                let o = Object { kind_model: ty == "model" || ty == "solidsupport", ..Default::default() };
                if empty {
                    model.objects.insert(id, o);
                } else {
                    current = Some((id, o));
                }
            }
            b"vertex" => {
                if let Some((_, o)) = &mut current {
                    o.vertices.push([num(e, b"x")?, num(e, b"y")?, num(e, b"z")?]);
                }
            }
            b"triangle" => {
                if let Some((_, o)) = &mut current {
                    let t = [num(e, b"v1")? as u32, num(e, b"v2")? as u32, num(e, b"v3")? as u32];
                    if t.iter().any(|&i| i as usize >= o.vertices.len()) {
                        bail!("3MF triangle in {file} points past the vertex list");
                    }
                    o.triangles.push(t);
                }
            }
            b"component" => {
                if let Some((_, o)) = &mut current {
                    let path = attr(e, b"path").map(|p| p.trim_start_matches('/').to_string()).unwrap_or_default();
                    o.components.push((path, num(e, b"objectid")? as u32, transform(e)?));
                }
            }
            b"item" => model.build.push((num(e, b"objectid")? as u32, transform(e)?)),
            _ => {}
        }
    }
    models.insert(file.to_string(), model);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn package(files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sv-3mf-test-{}-{}", std::process::id(), files.len()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("part.3mf");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        for (name, body) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        p
    }

    const CUBE: &str = r#"<mesh><vertices>
        <vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="1" y="1" z="0"/><vertex x="0" y="1" z="0"/>
        <vertex x="0" y="0" z="1"/><vertex x="1" y="0" z="1"/><vertex x="1" y="1" z="1"/><vertex x="0" y="1" z="1"/>
        </vertices><triangles>
        <triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/>
        <triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/>
        <triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/>
        </triangles></mesh>"#;

    fn bounds(s: &Surface) -> ([f32; 3], [f32; 3]) {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for v in &s.vertices {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
        (lo, hi)
    }

    /// A cube in centimetres, kept in a second model file (as slicers write them), placed
    /// by a component offset and a build item: read in millimetres where it was placed.
    #[test]
    fn units_components_and_sub_files_place_the_part() {
        let rels = r#"<Relationships><Relationship Target="/3D/3dmodel.model" Id="r0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;
        let root = r#"<model unit="centimeter" xmlns:p="p"><resources>
            <object id="2" type="model"><components><component p:path="/3D/Objects/a.model" objectid="1" transform="1 0 0 0 1 0 0 0 1 1 0 0"/></components></object>
            </resources><build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 0 0 5"/></build></model>"#;
        let sub = format!(r#"<model unit="centimeter"><resources><object id="1" type="model">{CUBE}</object></resources></model>"#);
        let p = package(&[("_rels/.rels", rels), ("3D/3dmodel.model", root), ("3D/Objects/a.model", &sub)]);
        let s = read(&p).unwrap();
        assert_eq!(s.triangles(), 12);
        assert_eq!(s.vertices.len(), 8);
        let (lo, hi) = bounds(&s);
        // 10 mm cube, moved 10 mm in x by the component and 50 mm up by the build item.
        assert_eq!(lo, [10.0, 0.0, 50.0]);
        assert_eq!(hi, [20.0, 10.0, 60.0]);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    /// Two build items of the same object give two parts; support objects are left out.
    #[test]
    fn every_build_item_counts_and_supports_do_not() {
        let root = format!(
            r#"<model unit="millimeter"><resources><object id="1">{CUBE}</object><object id="3" type="support">{CUBE}</object></resources>
            <build><item objectid="1"/><item objectid="1" transform="0 1 0 -1 0 0 0 0 1 5 0 0"/><item objectid="3"/></build></model>"#
        );
        let p = package(&[("3D/3dmodel.model", &root)]);
        let s = read(&p).unwrap();
        assert_eq!(s.triangles(), 24);
        let (lo, hi) = bounds(&s);
        assert_eq!(lo, [0.0, 0.0, 0.0]);
        assert_eq!(hi, [5.0, 1.0, 1.0]);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
