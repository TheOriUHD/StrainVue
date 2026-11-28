//! Portable builds carry Gmsh inside the program: set STRAINVUE_EMBED_GMSH to a gzip of
//! the gmsh executable and it is built in (unpacked on first use, see `find_gmsh`).
fn main() {
    println!("cargo:rustc-check-cfg=cfg(embedded_gmsh)");
    println!("cargo:rerun-if-env-changed=STRAINVUE_EMBED_GMSH");
    if let Ok(p) = std::env::var("STRAINVUE_EMBED_GMSH")
        && !p.is_empty()
    {
        let p = std::path::Path::new(&p).canonicalize().expect("STRAINVUE_EMBED_GMSH: file not found");
        println!("cargo:rerun-if-changed={}", p.display());
        println!("cargo:rustc-cfg=embedded_gmsh");
        println!("cargo:rustc-env=SV_EMBED_GMSH={}", p.display());
    }
}
