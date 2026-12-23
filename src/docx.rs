//! Builds a Word document that requests a token URL when it is opened.

use std::io::{Cursor, Write};

use zip::{ZipWriter, result::ZipResult, write::SimpleFileOptions};

/// Returns the bytes of a `.docx` file, which is a zip archive of XML files.
///
/// The document contains an almost invisible picture that is linked rather
/// than embedded, so the program opening it has to fetch it from `url`.
pub fn build(url: &str) -> ZipResult<Vec<u8>> {
    let footer = include_str!("docx/footer.xml").replace("TOKEN_URL", url);
    let links = include_str!("docx/links.xml").replace("TOKEN_URL", url);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in [
        (
            "[Content_Types].xml",
            include_str!("docx/content_types.xml"),
        ),
        ("_rels/.rels", include_str!("docx/package.xml")),
        ("word/document.xml", include_str!("docx/document.xml")),
        (
            "word/_rels/document.xml.rels",
            include_str!("docx/document_links.xml"),
        ),
        ("word/footer1.xml", &footer),
        ("word/_rels/footer1.xml.rels", &links),
    ] {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(content.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}
