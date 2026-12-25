//! Word (`.docx` and legacy `.doc`) to PDF. The result is an in-memory PDF, same as an
//! opened image: closing an unedited document drops it, and edits must be saved as a new PDF.
//!
//! `dxpdf` only parses OOXML zip packages. Word 97–2003 `.doc` files are OLE compound
//! documents, so those bytes are promoted to `.docx` before the same renderer runs.

use std::path::Path;

/// OLE2 / CFB magic used by Word 97–2003 `.doc` files.
const OLE_MAGIC: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";

pub fn pdf_bytes(word: &[u8]) -> Result<Vec<u8>, String> {
    let promoted = promote_legacy_doc(word)?;
    let docx: &[u8] = promoted.as_deref().unwrap_or(word);

    #[cfg(target_os = "macos")]
    let rewritten = macos_fonts::remap_docx_fonts(docx);
    #[cfg(target_os = "macos")]
    let input: &[u8] = rewritten.as_deref().unwrap_or(docx);
    #[cfg(not(target_os = "macos"))]
    let input: &[u8] = docx;

    dxpdf::convert(input).map_err(|error| {
        format!(
            "{}{error}",
            crate::i18n::pick(
                "无法转换 Word 文档：",
                "Could not convert the Word document: "
            )
        )
    })
}

pub fn read_pdf_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|error| {
        format!(
            "{}{error}",
            crate::i18n::pick("无法读取 Word 文档：", "Could not read the Word document: ")
        )
    })?;
    pdf_bytes(&bytes)
}

/// Word 97–2003 files are OLE compound documents. Promote them to OOXML so `dxpdf`
/// can render them. Modern `.docx` bytes (ZIP) pass through unchanged.
fn promote_legacy_doc(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    if !bytes.starts_with(OLE_MAGIC) {
        return Ok(None);
    }
    let document = rwml::Document::open(bytes).map_err(|error| {
        format!(
            "{}{error}",
            crate::i18n::pick(
                "无法读取旧版 Word 文档（.doc）：",
                "Could not read the legacy Word document (.doc): "
            )
        )
    })?;
    let docx = document.to_docx();
    if !docx.starts_with(b"PK") {
        return Err(crate::i18n::pick(
            "无法把旧版 Word 文档（.doc）转换成 .docx",
            "Could not convert the legacy Word document (.doc) to .docx",
        )
        .into());
    }
    Ok(Some(docx))
}

/// On macOS, Skia's SkPDF backend downgrades CFF (`.otf`) and variable CJK
/// fonts — including Apple's default fallback `PingFang SC` — to 72 DPI Type3
/// bitmap glyphs. Remapping missing or Type3-bound CJK fonts in the DOCX XML
/// to the highest-priority installed vector-embeddable (`CIDFontType2`) CJK
/// font keeps converted Word documents crisp at any zoom level.
#[cfg(target_os = "macos")]
mod macos_fonts {
    use std::io::{Cursor, Read, Write};
    use std::sync::OnceLock;

    struct ResolvedCjkFonts {
        sans: &'static str,
        serif: &'static str,
        kai: &'static str,
    }

    /// Preferred CJK sans-serif order: user-installed static TrueType fonts
    /// first (MiSans -> HarmonyOS Sans -> Source Han Sans -> Source Han Serif),
    /// then macOS built-in CJK fonts. Each candidate is verified against
    /// `dxpdf::convert` so `.otf` / variable fonts that SkPDF turns into 72 DPI
    /// Type3 bitmaps are automatically skipped.
    const SANS_CANDIDATES: &[&str] = &[
        "MiSans",
        "HarmonyOS Sans SC",
        "HarmonyOS Sans",
        "Source Han Sans SC",
        "Source Han Sans CN",
        "Noto Sans CJK SC",
        "Noto Sans SC",
        "Source Han Serif SC",
        "Source Han Serif CN",
        "Noto Serif CJK SC",
        "Noto Serif SC",
        "Hiragino Sans GB",
        "STHeiti",
        "Heiti SC",
        "Songti SC",
        "STSong",
        "Arial Unicode MS",
    ];

    const SERIF_CANDIDATES: &[&str] = &[
        "Source Han Serif SC",
        "Source Han Serif CN",
        "Noto Serif CJK SC",
        "Noto Serif SC",
        "Songti SC",
        "STSong",
    ];

    const KAI_CANDIDATES: &[&str] = &["Kaiti SC", "STKaiti"];

    const SANS_REMAP_NAMES: &[&str] = &[
        "微软雅黑",
        "microsoft yahei",
        "microsoft yahei ui",
        "微软雅黑 light",
        "microsoft yahei light",
        "等线",
        "dengxian",
        "等线 light",
        "dengxian light",
        "黑体",
        "simhei",
        "pingfang sc",
        "pingfang tc",
        "苹方-简",
        "苹方-繁",
        "hiragino sans gb",
        "冬青黑体简体中文",
        "思源黑体",
        "source han sans sc",
        "source han sans cn",
        "noto sans sc",
        "noto sans cjk sc",
        "misans",
        "harmonyos sans sc",
        "harmonyos sans",
        "华文黑体",
        "幼圆",
        "youyuan",
    ];

    const SERIF_REMAP_NAMES: &[&str] = &[
        "宋体",
        "simsun",
        "新宋体",
        "nsimsun",
        "simsun-extb",
        "仿宋",
        "fangsong",
        "仿宋_gb2312",
        "fangsong_gb2312",
        "华文宋体",
        "华文仿宋",
        "思源宋体",
        "source han serif sc",
        "source han serif cn",
        "noto serif sc",
        "noto serif cjk sc",
    ];

    const KAI_REMAP_NAMES: &[&str] = &[
        "楷体",
        "kaiti",
        "楷体_gb2312",
        "kaiti_gb2312",
        "华文楷体",
        "标楷体",
        "dfkai-sb",
    ];

    static RESOLVED: OnceLock<ResolvedCjkFonts> = OnceLock::new();

    fn resolved_fonts() -> &'static ResolvedCjkFonts {
        RESOLVED.get_or_init(|| {
            let sans = pick_vector_font(SANS_CANDIDATES).unwrap_or("STHeiti");
            let serif = pick_vector_font(SERIF_CANDIDATES).unwrap_or(sans);
            let kai = pick_vector_font(KAI_CANDIDATES).unwrap_or(serif);
            log::debug!("[docx] macOS vector CJK mapping: sans={sans}, serif={serif}, kai={kai}");
            ResolvedCjkFonts { sans, serif, kai }
        })
    }

    fn pick_vector_font(candidates: &[&'static str]) -> Option<&'static str> {
        candidates
            .iter()
            .copied()
            .find(|&family| is_vector_embeddable(family))
    }

    fn is_vector_embeddable(family: &str) -> bool {
        let Some(probe) = build_probe_docx(family) else {
            return false;
        };
        let Ok(pdf) = dxpdf::convert(&probe) else {
            return false;
        };
        contains_bytes(&pdf, b"/Subtype /CIDFontType2") && !contains_bytes(&pdf, b"/Subtype /Type3")
    }

    fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    fn build_probe_docx(family: &str) -> Option<Vec<u8>> {
        let mut buf = Vec::with_capacity(1024);
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut buf));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);

        writer.start_file("[Content_Types].xml", opts).ok()?;
        writer
            .write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
            )
            .ok()?;

        writer.start_file("_rels/.rels", opts).ok()?;
        writer
            .write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
            )
            .ok()?;

        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="{family}" w:hAnsi="{family}" w:eastAsia="{family}"/></w:rPr><w:t>测试</w:t></w:r></w:p>
  </w:body>
</w:document>"#
        );
        writer.start_file("word/document.xml", opts).ok()?;
        writer.write_all(doc_xml.as_bytes()).ok()?;
        writer.finish().ok()?;
        Some(buf)
    }

    pub(super) fn remap_docx_fonts(docx: &[u8]) -> Option<Vec<u8>> {
        let mut archive = zip::ZipArchive::new(Cursor::new(docx)).ok()?;
        let mut entries = Vec::with_capacity(archive.len());
        let mut has_cjk = false;

        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).ok()?;
            let name = entry.name().to_string();
            let compression = entry.compression();
            let is_dir = entry.is_dir();
            let mut data = Vec::with_capacity(entry.size() as usize);
            if !is_dir {
                entry.read_to_end(&mut data).ok()?;
                if !has_cjk
                    && is_font_xml_part(&name)
                    && let Ok(xml) = std::str::from_utf8(&data)
                {
                    has_cjk = xml.chars().any(is_cjk_char);
                }
            }
            entries.push((name, compression, is_dir, data));
        }

        if !has_cjk {
            return None;
        }

        let fonts = resolved_fonts();
        let mut out = Vec::with_capacity(docx.len() + 512);
        let mut changed = false;

        {
            let mut writer = zip::ZipWriter::new(Cursor::new(&mut out));
            for (name, compression, is_dir, data) in entries {
                let opts = zip::write::SimpleFileOptions::default().compression_method(compression);
                if is_dir {
                    writer.add_directory(&name, opts).ok()?;
                    continue;
                }
                if is_font_xml_part(&name)
                    && let Ok(xml) = std::str::from_utf8(&data)
                {
                    let rewritten = rewrite_xml_fonts(&name, xml, fonts);
                    if rewritten != xml {
                        changed = true;
                        writer.start_file(&name, opts).ok()?;
                        writer.write_all(rewritten.as_bytes()).ok()?;
                        continue;
                    }
                }
                writer.start_file(&name, opts).ok()?;
                writer.write_all(&data).ok()?;
            }
            writer.finish().ok()?;
        }

        changed.then_some(out)
    }

    fn is_cjk_char(ch: char) -> bool {
        matches!(
            ch as u32,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
        )
    }

    fn is_font_xml_part(name: &str) -> bool {
        if !name.starts_with("word/") || !name.ends_with(".xml") {
            return false;
        }
        matches!(
            name,
            "word/document.xml"
                | "word/styles.xml"
                | "word/footnotes.xml"
                | "word/endnotes.xml"
                | "word/numbering.xml"
                | "word/comments.xml"
        ) || name.starts_with("word/theme/")
            || name.starts_with("word/header")
            || name.starts_with("word/footer")
    }

    fn rewrite_xml_fonts(name: &str, xml: &str, fonts: &ResolvedCjkFonts) -> String {
        if name.starts_with("word/theme/") {
            return rewrite_theme_xml(xml, fonts);
        }
        let mut out = rewrite_rfonts_tags(xml, fonts);
        if name == "word/styles.xml"
            && let Some(pos) = out.find("<w:rPrDefault><w:rPr>")
        {
            let insert_at = pos + "<w:rPrDefault><w:rPr>".len();
            if !out[insert_at..].starts_with("<w:rFonts") {
                out.insert_str(
                    insert_at,
                    &format!(
                        "<w:rFonts w:ascii=\"{0}\" w:hAnsi=\"{0}\" w:eastAsia=\"{0}\"/>",
                        fonts.sans
                    ),
                );
            }
        }
        out
    }

    fn rewrite_theme_xml(xml: &str, fonts: &ResolvedCjkFonts) -> String {
        let mut out = String::with_capacity(xml.len() + 64);
        let mut cursor = 0;

        while let Some(rel) = xml[cursor..].find("typeface=\"") {
            let attr_start = cursor + rel;
            let val_start = attr_start + "typeface=\"".len();
            let Some(val_rel) = xml[val_start..].find('"') else {
                break;
            };
            let val_end = val_start + val_rel;
            let value = &xml[val_start..val_end];

            let tag_open = xml[..attr_start].rfind('<').unwrap_or(0);
            let tag_prefix = &xml[tag_open..attr_start];
            let is_latin_or_ea = tag_prefix.starts_with("<a:latin ")
                || tag_prefix.starts_with("<a:ea ")
                || (tag_prefix.starts_with("<a:font ")
                    && (tag_prefix.contains("script=\"Hans\"")
                        || tag_prefix.contains("script=\"Hant\"")));

            out.push_str(&xml[cursor..val_start]);
            if is_latin_or_ea {
                let mapped = map_font_name(value, fonts).unwrap_or_else(|| {
                    if is_serif_latin_name(value) {
                        fonts.serif
                    } else {
                        fonts.sans
                    }
                });
                out.push_str(mapped);
            } else {
                out.push_str(value);
            }
            out.push('"');
            cursor = val_end + 1;
        }
        out.push_str(&xml[cursor..]);
        out
    }

    /// Rewrites every `<w:rFonts .../>` tag so `dxpdf` (which picks
    /// `ascii > hAnsi > eastAsia > cs` as a single font per run) resolves to a
    /// vector-embeddable CJK font instead of falling back via CoreText to
    /// 72 DPI `PingFang SC` Type3 bitmaps.
    fn rewrite_rfonts_tags(xml: &str, fonts: &ResolvedCjkFonts) -> String {
        let mut out = String::with_capacity(xml.len() + 128);
        let mut cursor = 0;
        const TAG: &str = "<w:rFonts";

        while let Some(rel) = xml[cursor..].find(TAG) {
            let start = cursor + rel;
            let after_name = start + TAG.len();
            if !xml[after_name..]
                .starts_with(|ch: char| ch.is_whitespace() || ch == '/' || ch == '>')
            {
                out.push_str(&xml[cursor..after_name]);
                cursor = after_name;
                continue;
            }
            let Some(end_rel) = xml[start..].find('>') else {
                break;
            };
            let end = start + end_rel;
            let tag_body = &xml[start..end];
            let self_closing = tag_body.ends_with('/');

            let chosen = pick_cjk_for_rfonts(tag_body, fonts);
            out.push_str(&xml[cursor..start]);
            out.push_str("<w:rFonts w:ascii=\"");
            out.push_str(chosen);
            out.push_str("\" w:hAnsi=\"");
            out.push_str(chosen);
            out.push_str("\" w:eastAsia=\"");
            out.push_str(chosen);
            out.push('"');
            if self_closing {
                out.push('/');
            }
            out.push('>');
            cursor = end + 1;
        }
        out.push_str(&xml[cursor..]);
        out
    }

    fn pick_cjk_for_rfonts(tag_body: &str, fonts: &ResolvedCjkFonts) -> &'static str {
        for attr in ["w:eastAsia=\"", "w:ascii=\"", "w:hAnsi=\"", "w:cs=\""] {
            if let Some(val) = extract_attr(tag_body, attr)
                && let Some(mapped) = map_font_name(val, fonts)
            {
                return mapped;
            }
        }
        for attr in ["w:ascii=\"", "w:hAnsi=\""] {
            if let Some(val) = extract_attr(tag_body, attr)
                && is_serif_latin_name(val)
            {
                return fonts.serif;
            }
        }
        fonts.sans
    }

    fn extract_attr<'a>(tag: &'a str, attr_prefix: &str) -> Option<&'a str> {
        let start = tag.find(attr_prefix)? + attr_prefix.len();
        let end = start + tag[start..].find('"')?;
        Some(&tag[start..end])
    }

    fn is_serif_latin_name(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        lower.contains("times new roman")
            || lower.contains("cambria")
            || lower.contains("georgia")
            || lower.contains("garamond")
            || lower.contains("palatino")
    }

    fn map_font_name(value: &str, fonts: &ResolvedCjkFonts) -> Option<&'static str> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lower = trimmed.to_lowercase();
        if SANS_REMAP_NAMES.contains(&lower.as_str()) {
            return Some(fonts.sans);
        }
        if SERIF_REMAP_NAMES.contains(&lower.as_str()) {
            return Some(fonts.serif);
        }
        if KAI_REMAP_NAMES.contains(&lower.as_str()) {
            return Some(fonts.kai);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn converts_a_minimal_docx_into_a_pdf() {
        let pdf =
            super::pdf_bytes(include_bytes!("../../fixtures/hello.docx")).expect("docx converts");
        assert!(pdf.starts_with(b"%PDF"), "output is not a PDF");
    }

    #[test]
    fn converts_a_docx_with_object_and_unknown_run_tags_into_a_pdf() {
        // Issue #58: dxpdf 0.8.1 rejected the whole package on unknown run
        // children such as `<w:object>` (embedded equations / OLE / charts).
        let bytes = include_bytes!("../../fixtures/hello-object.docx");
        let pdf = super::pdf_bytes(bytes).expect("docx with w:object converts");
        assert!(pdf.starts_with(b"%PDF"), "output is not a PDF");
        let document = dxpdf::docx::parse(bytes).expect("docx with w:object parses");
        let text = document_plain_text(&document);
        for needle in [
            "BeforeObject",
            "AfterObject",
            "BeforeUnknown",
            "AfterUnknown",
        ] {
            assert!(
                text.contains(needle),
                "converted document lost surrounding text {needle:?}: {text:?}"
            );
        }
    }

    fn document_plain_text(document: &dxpdf::docx::model::Document) -> String {
        let mut out = String::new();
        for block in &document.body {
            collect_block_text(block, &mut out);
        }
        out
    }

    fn collect_block_text(block: &dxpdf::docx::model::Block, out: &mut String) {
        match block {
            dxpdf::docx::model::Block::Paragraph(p) => {
                for inline in &p.content {
                    collect_inline_text(inline, out);
                }
            }
            dxpdf::docx::model::Block::Table(table) => {
                for row in &table.rows {
                    for cell in &row.cells {
                        for nested in &cell.content {
                            collect_block_text(nested, out);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn collect_inline_text(inline: &dxpdf::docx::model::Inline, out: &mut String) {
        match inline {
            dxpdf::docx::model::Inline::TextRun(run) => {
                for element in &run.content {
                    if let dxpdf::docx::model::RunElement::Text(text) = element {
                        out.push_str(text);
                    }
                }
            }
            dxpdf::docx::model::Inline::Hyperlink(link) => {
                for nested in &link.content {
                    collect_inline_text(nested, out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn converts_a_legacy_doc_into_a_pdf() {
        let bytes = include_bytes!("../../fixtures/hello.doc");
        assert!(
            bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]),
            "fixture is not a Word 97–2003 compound document"
        );
        let pdf = super::pdf_bytes(bytes).expect("doc converts");
        assert!(pdf.starts_with(b"%PDF"), "output is not a PDF");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn remaps_windows_cjk_fonts_to_vector_pdf_on_macos() {
        use std::io::{Cursor, Read, Write};

        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="微软雅黑"/></w:rPr><w:t>Calibri + 微软雅黑 测试清晰度</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:eastAsia="等线"/></w:rPr><w:t>Arial + 等线 测试清晰度</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:eastAsia="宋体"/></w:rPr><w:t>Times + 宋体 测试清晰度</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:eastAsia="楷体"/></w:rPr><w:t>楷体 测试清晰度</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="PingFang SC" w:eastAsia="PingFang SC"/></w:rPr><w:t>PingFang SC 测试</w:t></w:r></w:p>
  </w:body>
</w:document>"#;

        let base = include_bytes!("../../fixtures/hello.docx");
        let mut zin = zip::ZipArchive::new(Cursor::new(base.as_slice())).unwrap();
        let mut docx = Vec::new();
        {
            let mut zout = zip::ZipWriter::new(Cursor::new(&mut docx));
            let opts = zip::write::SimpleFileOptions::default();
            for i in 0..zin.len() {
                let mut f = zin.by_index(i).unwrap();
                let name = f.name().to_string();
                zout.start_file(&name, opts).unwrap();
                if name == "word/document.xml" {
                    zout.write_all(doc_xml.as_bytes()).unwrap();
                } else {
                    let mut buf = Vec::new();
                    f.read_to_end(&mut buf).unwrap();
                    zout.write_all(&buf).unwrap();
                }
            }
            zout.finish().unwrap();
        }

        let pdf = super::pdf_bytes(&docx).expect("cjk docx converts");
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/Subtype /CIDFontType2"),
            "expected vector CIDFontType2 fonts"
        );
        assert!(
            !text.contains("/Subtype /Type3"),
            "unexpected 72-DPI Type3 bitmap font in converted PDF"
        );
    }
}
