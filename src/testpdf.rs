//! Tiny hand-written PDFs for tests, so no binary fixtures live in the repo.

use std::path::PathBuf;

/// A temporary file, removed on drop.
pub struct Temp(pub PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn temp(name: &str) -> Temp {
    Temp(std::env::temp_dir().join(format!("ghostpdf-{name}-{}.pdf", std::process::id())))
}

/// One page per size (in points), each with a red square at its bottom left.
pub fn write(name: &str, sizes: &[(f32, f32)]) -> Temp {
    let kids: Vec<String> = (0..sizes.len())
        .map(|i| format!("{} 0 R", 3 + i * 2))
        .collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            sizes.len()
        ),
    ];
    for (i, (w, h)) in sizes.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R >>",
            4 + i * 2
        ));
        let draw = "1 0 0 rg 0 0 20 20 re f";
        objects.push(format!(
            "<< /Length {} >>\nstream\n{draw}\nendstream",
            draw.len()
        ));
    }
    let mut out = String::from("%PDF-1.7\n");
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out += &format!("{} 0 obj\n{body}\nendobj\n", i + 1);
    }
    let xref = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        out += &format!("{offset:010} 00000 n \n");
    }
    out += &format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    );
    let file = temp(name);
    std::fs::write(&file.0, out).expect("write test pdf");
    file
}
