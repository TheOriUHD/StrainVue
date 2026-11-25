//! VTK XML UnstructuredGrid (.vtu) writer, readable by ParaView and VTK.
//!
//! Phase 0 writes ASCII for easy inspection. Large models will move to
//! VTKHDF (see PLAN.md §3, results formats).

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::Path;
use sv_mesh::Mesh;

/// VTK cell type id for a 10-node quadratic tetrahedron.
pub const VTK_QUADRATIC_TETRA: u8 = 24;

/// A nodal field to export. `components` values per node.
pub struct PointField<'a> {
    pub name: &'a str,
    pub components: usize,
    pub component_names: &'a [&'a str],
    pub data: &'a [f64],
}

pub fn write_vtu(path: &Path, mesh: &Mesh, fields: &[PointField<'_>]) -> io::Result<()> {
    let n_nodes = mesh.nodes.len();
    for f in fields {
        assert_eq!(f.data.len(), f.components * n_nodes, "field {} has the wrong length", f.name);
    }
    let mut s = String::with_capacity(64 * (n_nodes + mesh.tets.len()));
    let _ = writeln!(s, r#"<?xml version="1.0"?>"#);
    let _ = writeln!(
        s,
        r#"<VTKFile type="UnstructuredGrid" version="1.0" byte_order="LittleEndian" header_type="UInt64">"#
    );
    let _ = writeln!(s, "<UnstructuredGrid>");
    let _ = writeln!(s, r#"<Piece NumberOfPoints="{}" NumberOfCells="{}">"#, n_nodes, mesh.tets.len());

    let _ = writeln!(s, "<PointData>");
    for f in fields {
        let _ = write!(s, r#"<DataArray type="Float64" Name="{}" NumberOfComponents="{}""#, f.name, f.components);
        for (i, c) in f.component_names.iter().enumerate() {
            let _ = write!(s, r#" ComponentName{i}="{c}""#);
        }
        let _ = writeln!(s, r#" format="ascii">"#);
        for chunk in f.data.chunks(f.components) {
            for v in chunk {
                let _ = write!(s, "{v} ");
            }
            s.push('\n');
        }
        let _ = writeln!(s, "</DataArray>");
    }
    let _ = writeln!(s, "</PointData>");

    let _ = writeln!(s, "<Points>");
    let _ = writeln!(s, r#"<DataArray type="Float64" NumberOfComponents="3" format="ascii">"#);
    for p in &mesh.nodes {
        let _ = writeln!(s, "{} {} {}", p[0], p[1], p[2]);
    }
    let _ = writeln!(s, "</DataArray>\n</Points>");

    let _ = writeln!(s, "<Cells>");
    let _ = writeln!(s, r#"<DataArray type="Int64" Name="connectivity" format="ascii">"#);
    for t in &mesh.tets {
        for n in t {
            let _ = write!(s, "{n} ");
        }
        s.push('\n');
    }
    let _ = writeln!(s, "</DataArray>");
    let _ = writeln!(s, r#"<DataArray type="Int64" Name="offsets" format="ascii">"#);
    for i in 1..=mesh.tets.len() {
        let _ = write!(s, "{} ", 10 * i);
    }
    let _ = writeln!(s, "\n</DataArray>");
    let _ = writeln!(s, r#"<DataArray type="UInt8" Name="types" format="ascii">"#);
    for _ in &mesh.tets {
        let _ = write!(s, "{VTK_QUADRATIC_TETRA} ");
    }
    let _ = writeln!(s, "\n</DataArray>\n</Cells>");
    let _ = writeln!(s, "</Piece>\n</UnstructuredGrid>\n</VTKFile>");

    let mut f = io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(s.as_bytes())?;
    f.flush()
}
