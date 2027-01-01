//! Deterministic two-page sample. Only the three built-in revisions reach this writer.
use std::fmt::Write;

pub fn survey(revision: &str) -> String {
    let total = match revision {
        "R0" => 14,
        "R1" => 16,
        "R2" => 18,
        _ => unreachable!("unknown fixture revision"),
    };
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [4 0 R 6 0 R] /Count 2 >>".to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    for (page, marker, title, note, color) in [
        (
            1,
            "HERON",
            "Survey summary",
            format!("{total} nesting sites recorded"),
            "0.06 0.35 0.32",
        ),
        (
            2,
            "REED",
            "Field counts",
            format!("East bank: 8    /    West bank: {}", total - 8),
            "0.23 0.27 0.52",
        ),
    ] {
        let content = format!(
            "{color} rg 0 608 612 184 re f\n\
            1 1 1 rg BT /F 16 Tf 44 740 Td (SALT MARSH SURVEY    /    {revision}    /    TRANSECT 04) Tj ET\n\
            BT /F 38 Tf 44 660 Td ({title}) Tj ET\n\
            {color} rg BT /F 26 Tf 44 536 Td ({marker}     /     PAGE {page} OF 2) Tj ET\n\
            BT /F 22 Tf 44 460 Td ({note}) Tj ET\n\
            BT /F 16 Tf 44 80 Td (Synthetic sample    /    Review exercise only) Tj ET\n"
        );
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F 3 0 R >> >> /Contents {} 0 R >>",
            objects.len() + 2
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}endstream",
            content.len()
        ));
    }
    let mut pdf = "%PDF-1.4\n%xxxx\n".to_string();
    let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for (index, object) in objects.iter().enumerate() {
        writeln!(xref, "{:010} 00000 n ", pdf.len()).unwrap();
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1).unwrap();
    }
    let start = pdf.len();
    writeln!(
        pdf,
        "{xref}trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF",
        objects.len() + 1
    )
    .unwrap();
    pdf
}
