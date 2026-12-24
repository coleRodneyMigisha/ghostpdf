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
    assemble(name, &objects)
}

/// Two pages: the first has the word "Ghost", a link to page 2 and a web link;
/// the outline has one entry for page 2.
pub fn write_rich(name: &str) -> Temp {
    let draw = "BT /F1 20 Tf 40 50 Td (Ghost) Tj ET";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /Outlines 8 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 5 0 R \
         /Resources << /Font << /F1 6 0 R >> >> /Annots [ \
         << /Type /Annot /Subtype /Link /Rect [10 10 30 20] /Dest [4 0 R /Fit] >> \
         << /Type /Annot /Subtype /Link /Rect [40 10 60 20] \
            /A << /S /URI /URI (https://example.org/) >> >> ] >>"
            .to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >>".to_string(),
        format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        "<< /Title (Second) /Parent 8 0 R /Dest [4 0 R /Fit] >>".to_string(),
        "<< /Type /Outlines /First 7 0 R /Last 7 0 R /Count 1 >>".to_string(),
    ];
    assemble(name, &objects)
}

/// One page with a text field, a tick box and a drop-down list.
pub fn write_form(name: &str) -> Temp {
    let on = "0 0 0 rg 2 2 10 10 re f";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R 6 0 R] \
         /DR << /Font << /Helv 7 0 R >> >> /DA (/Helv 0 Tf 0 g) >> >>"
            .to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R 5 0 R 6 0 R] >>"
            .to_string(),
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /Rect [20 150 180 170] /P 3 0 R \
         /DA (/Helv 12 Tf 0 g) >>"
            .to_string(),
        "<< /Type /Annot /Subtype /Widget /FT /Btn /T (agree) /Rect [20 110 34 124] /P 3 0 R \
         /V /Off /AS /Off /AP << /N << /Yes 8 0 R /Off 9 0 R >> >> >>"
            .to_string(),
        "<< /Type /Annot /Subtype /Widget /FT /Ch /Ff 131072 /T (town) /Rect [20 70 120 90] \
         /P 3 0 R /Opt [(Gulu) (Kampala)] /DA (/Helv 12 Tf 0 g) >>"
            .to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 14 14] /Length {} >>\nstream\n{on}\nendstream",
            on.len()
        ),
        "<< /Type /XObject /Subtype /Form /BBox [0 0 14 14] /Length 0 >>\nstream\n\nendstream"
            .to_string(),
    ];
    assemble(name, &objects)
}

/// Two pages and a form whose one field lists itself as its child.
pub fn write_damaged_form(name: &str) -> Temp {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R] >> >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Annots [5 0 R] >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] >>".to_string(),
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Kids [5 0 R] /Rect [1 1 9 9] >>"
            .to_string(),
    ];
    assemble(name, &objects)
}

/// Two pages; a widget on the first has parents that lead back to itself.
pub fn write_looped_parents(name: &str) -> Temp {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Annots [5 0 R] >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] >>".to_string(),
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Parent 6 0 R /Rect [1 1 9 9] >>"
            .to_string(),
        "<< /Parent 5 0 R /T (b) >>".to_string(),
    ];
    assemble(name, &objects)
}

/// Three pages with page labels (i, ii, 1), a text field on the first and on the
/// second, an attached file, and a language.
pub fn write_catalogued(name: &str) -> Temp {
    let field = |value: &str, page: usize| {
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T ({value}) /V ({value}) \
             /Rect [10 10 90 30] /P {page} 0 R /DA (/Helv 12 Tf 0 g) >>"
        )
    };
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /Lang (en-UG) \
         /AcroForm << /Fields [6 0 R 7 0 R] >> \
         /PageLabels << /Nums [0 << /S /r >> 2 << /S /D >>] >> \
         /Names << /EmbeddedFiles << /Names [(a.txt) 8 0 R] >> >> >>"
            .to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Annots [6 0 R] >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Annots [7 0 R] >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] >>".to_string(),
        field("stays", 3),
        field("goes", 4),
        "<< /Type /Filespec /F (a.txt) >>".to_string(),
    ];
    assemble(name, &objects)
}

/// One page with a note that has a popup and a reply, as other editors write them.
pub fn write_note_thread(name: &str) -> Temp {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Annots [4 0 R 5 0 R 6 0 R] >>"
            .to_string(),
        "<< /Type /Annot /Subtype /Text /Rect [1 1 20 20] /Contents (private) /Popup 5 0 R >>"
            .to_string(),
        "<< /Type /Annot /Subtype /Popup /Rect [1 1 9 9] /Parent 4 0 R >>".to_string(),
        "<< /Type /Annot /Subtype /Text /Rect [30 1 50 20] /Contents (reply) /IRT 4 0 R >>"
            .to_string(),
    ];
    assemble(name, &objects)
}

/// Two pages: a button and a reply on the first point at the second and at a
/// note on it.
pub fn write_pointing_back(name: &str) -> Temp {
    let draw = "BT (SECONDPAGE) Tj ET";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Annots [6 0 R 7 0 R] >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents 5 0 R /Annots [8 0 R] >>"
            .to_string(),
        format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()),
        "<< /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (go) /Rect [1 1 9 9] \
         /A << /S /GoTo /D [4 0 R /Fit] >> >>"
            .to_string(),
        "<< /Type /Annot /Subtype /Text /Rect [20 1 30 9] /Contents (reply) /IRT 8 0 R >>"
            .to_string(),
        "<< /Type /Annot /Subtype /Text /Rect [1 1 9 9] /Contents (private) /P 4 0 R >>"
            .to_string(),
    ];
    assemble(name, &objects)
}

/// Two pages, with one byte wrong at the start of an object the second uses.
pub fn write_one_bad_object(name: &str) -> Temp {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99]";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_string(),
        format!("{page} >>"),
        format!("{page} /Extra 5 0 R >>"),
        "<< /Damaged true >>".to_string(),
    ];
    let file = assemble(name, &objects);
    let mut bytes = std::fs::read(&file.0).expect("read test pdf");
    let at = bytes
        .windows(7)
        .position(|w| w == b"5 0 obj")
        .expect("object 5");
    bytes[at + 7] = 0xcd;
    std::fs::write(&file.0, bytes).expect("write test pdf");
    file
}

/// One page with the given `/Rotate`.
pub fn write_turned(name: &str, rotate: i32) -> Temp {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Rotate {rotate} >>"),
    ];
    assemble(name, &objects)
}

/// One page with `n` notes and `n` outline entries, all sharing one 1 MB string.
pub fn write_shared_text(name: &str, n: usize) -> Temp {
    let notes: Vec<String> = (0..n).map(|i| format!("{} 0 R", 6 + 2 * i)).collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Annots [{}] >>",
            notes.join(" ")
        ),
        "<< /Type /Outlines /First 7 0 R >>".to_string(),
        format!("({})", "a".repeat(1 << 20)),
    ];
    for i in 0..n {
        objects.push("<< /Type /Annot /Subtype /Text /Rect [1 1 20 20] /Contents 5 0 R >>".into());
        let next = if i + 1 < n {
            format!("/Next {} 0 R", 9 + 2 * i)
        } else {
            String::new()
        };
        objects.push(format!("<< /Title 5 0 R /Parent 4 0 R {next} >>"));
    }
    assemble(name, &objects)
}

/// An 8 x 4 PNG: the left half opaque black, the right half transparent.
pub fn half_black_png() -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        !data.iter().fold(!0u32, |c, &b| {
            (0..8).fold(c ^ u32::from(b), |c, _| (c >> 1) ^ (0xedb8_8320 * (c & 1)))
        })
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        let sum = crc(&out[start..]);
        out.extend(sum.to_be_bytes());
    }
    let row: Vec<u8> = std::iter::once(0)
        .chain((0..8).flat_map(|x| [0, 0, 0, if x < 4 { 255 } else { 0 }]))
        .collect();
    let raw = row.repeat(4);
    // A zlib stream holding the bytes uncompressed.
    let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), &x| {
        let a = (a + u32::from(x)) % 65521;
        (a, (b + a) % 65521)
    });
    let len = raw.len() as u16;
    let mut z = vec![0x78, 0x01, 0x01];
    z.extend(len.to_le_bytes());
    z.extend((!len).to_le_bytes());
    z.extend(&raw);
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &[0, 0, 0, 8, 0, 0, 0, 4, 8, 6, 0, 0, 0]);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn assemble(name: &str, objects: &[String]) -> Temp {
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
