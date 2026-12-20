//! "ترجم الملف": a Word or PDF file translated whole (port of the Electron app's translate.js).
//! - Word (.docx): every paragraph's text is replaced in the document's own XML (body, tables,
//!   headers, footers, footnotes), so styles, tables, pictures and layout stay. Arabic output is
//!   marked right-to-left (w:bidi on the paragraph, w:rtl on the runs).
//! - PDF: the page reads the text of each page (pdf.js); it is split into paragraphs here and the
//!   translation is written page for page as a new Word file (Word keeps the right-to-left text and
//!   opens/prints it as PDF). Pictures and the exact layout of a PDF cannot be kept.
//! The page translates the pieces with the local model (parse -> units, then build).

use regex::Regex;
use std::collections::VecDeque;
use std::io::{Cursor, Read, Write};
use std::sync::{Mutex, OnceLock};

pub const MAX_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_UNITS: usize = 6000;
const RTL_LANGS: [&str; 4] = ["ar", "fa", "ur", "he"];

pub enum Job {
    Docx { bytes: Vec<u8>, parts: Vec<Part> },
    Pdf { layout: Vec<Vec<usize>> },
}

pub struct Part {
    name: String,
    xml: String,
    paras: Vec<(usize, usize, usize)>, // start, end, unit
}

struct Jobs(Mutex<VecDeque<(String, String, Job)>>); // id, file name, job — the last few only

fn jobs() -> &'static Jobs {
    static J: OnceLock<Jobs> = OnceLock::new();
    J.get_or_init(|| Jobs(Mutex::new(VecDeque::new())))
}

fn re(s: &'static str) -> &'static Regex {
    // A small cache keyed by the pattern's address (all patterns are constants).
    static CACHE: OnceLock<Mutex<Vec<(usize, &'static Regex)>>> = OnceLock::new();
    let c = CACHE.get_or_init(|| Mutex::new(vec![]));
    let mut g = c.lock().unwrap();
    if let Some((_, r)) = g.iter().find(|(k, _)| *k == s.as_ptr() as usize) {
        return r;
    }
    let r: &'static Regex = Box::leak(Box::new(Regex::new(s).unwrap()));
    g.push((s.as_ptr() as usize, r));
    r
}

const PARA: &str = r"<w:p(?:\s[^>]*)?>(?s:.*?)</w:p>";
const TEXT: &str = r"<w:t(?:\s[^>]*)?>((?s:.*?))</w:t>|<w:t\s*/>";
const PARA_OPEN: &str = r"<w:p[\s>]";

fn letter(s: &str) -> bool {
    s.chars().any(char::is_alphabetic)
}

pub fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}
pub fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn paragraph_text(xml: &str) -> String {
    re(TEXT).captures_iter(xml).map(|c| c.get(1).map(|m| unescape_xml(m.as_str())).unwrap_or_default()).collect()
}

fn is_part(n: &str) -> bool {
    let Some(rest) = n.strip_prefix("word/").and_then(|r| r.strip_suffix(".xml")) else { return false };
    let num = |p: &str| rest.strip_prefix(p).is_some_and(|d| d.chars().all(|c| c.is_ascii_digit()));
    rest == "document" || rest == "footnotes" || rest == "endnotes" || num("header") || num("footer")
}

pub fn parse_docx(bytes: Vec<u8>) -> Result<(Job, Vec<String>), String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).map_err(|e| format!("file-unreadable: {e}"))?;
    let mut names: Vec<String> = zip.file_names().filter(|n| is_part(n)).map(String::from).collect();
    if !names.iter().any(|n| n == "word/document.xml") {
        return Err("file-unreadable: no document.xml".into());
    }
    names.sort_by(|a, b| (a != "word/document.xml").cmp(&(b != "word/document.xml")).then(a.cmp(b)));
    let mut parts = vec![];
    let mut units = vec![];
    for name in names {
        let mut xml = String::new();
        zip.by_name(&name).map_err(|e| e.to_string())?.read_to_string(&mut xml).map_err(|e| format!("file-unreadable: {e}"))?;
        let mut paras = vec![];
        for m in re(PARA).find_iter(&xml) {
            let body = m.as_str();
            // Not <w:p/> (empty); a paragraph holding another one (a text box) is left as it is.
            if body.starts_with("<w:p/") || re(PARA_OPEN).is_match(&body[4..]) {
                continue;
            }
            let text = paragraph_text(body);
            if !letter(&text) {
                continue;
            }
            paras.push((m.start(), m.end(), units.len()));
            units.push(text);
        }
        parts.push(Part { name, xml, paras });
    }
    Ok((Job::Docx { bytes, parts }, units))
}

// Word checks the order of these elements (ECMA-376 CT_PPr / CT_RPr), so w:bidi and w:rtl go
// before the first element that must follow them.
const AFTER_BIDI: &str = r"<w:(adjustRightInd|snapToGrid|spacing|ind|contextualSpacing|mirrorIndents|suppressOverlap|jc|textDirection|textAlignment|textboxTightWrap|outlineLvl|divId|cnfStyle|rPr|sectPr|pPrChange)[\s/>]";
const AFTER_RTL: &str = r"<w:(cs|em|lang|eastAsianLayout|specVanish|oMath|rPrChange)[\s/>]";

fn insert_ordered(inner: &str, tag: &str, after: &'static str) -> String {
    match re(after).find(inner) {
        Some(m) => format!("{}<w:{tag}/>{}", &inner[..m.start()], &inner[m.start()..]),
        None => format!("{inner}<w:{tag}/>"),
    }
}

pub fn set_direction(body: &str, rtl: bool) -> String {
    let out = re(r#"<w:bidi(?:\s+w:val="[^"]*")?\s*/>"#).replace_all(body, "");
    let mut out = re(r#"<w:rtl(?:\s+w:val="[^"]*")?\s*/>"#).replace_all(&out, "").into_owned();
    if !rtl {
        return out;
    }
    // The paragraph: w:bidi in its pPr (made when missing; pPr is the first child).
    out = re(r"<w:pPr\s*/>").replace(&out, "<w:pPr></w:pPr>").into_owned();
    if !out.contains("<w:pPr>") {
        out = re(r"^(<w:p\b[^>]*>)").replace(&out, "$1<w:pPr></w:pPr>").into_owned();
    }
    out = re(r"(?s)<w:pPr>(.*?)</w:pPr>").replace(&out, |c: &regex::Captures| format!("<w:pPr>{}</w:pPr>", insert_ordered(&c[1], "bidi", AFTER_BIDI))).into_owned();
    // Each run: w:rtl in its rPr (rPr is the run's first child).
    out = re(r"<w:r>|<w:r\s[^>]*>").replace_all(&out, "$0\u{0}").into_owned();
    out = out.replace("\u{0}<w:rPr>", "<w:rPr>").replace('\u{0}', "<w:rPr></w:rPr>");
    out = re(r"<w:rPr\s*/>").replace_all(&out, "<w:rPr></w:rPr>").into_owned();
    re(r"(?s)<w:rPr>(.*?)</w:rPr>").replace_all(&out, |c: &regex::Captures| format!("<w:rPr>{}</w:rPr>", insert_ordered(&c[1], "rtl", AFTER_RTL))).into_owned()
}

fn translate_paragraph(body: &str, text: &str, rtl: bool) -> String {
    let mut first = true;
    let out = re(TEXT).replace_all(body, |_: &regex::Captures| {
        if !std::mem::take(&mut first) {
            return "<w:t></w:t>".to_string();
        }
        format!("<w:t xml:space=\"preserve\">{}</w:t>", escape_xml(text))
    });
    // The tabs and line breaks of the original would land in odd places.
    let out = re(r"<w:tab\s*/>|<w:br\s*/>").replace_all(&out, "");
    set_direction(&out, rtl)
}

fn build_docx(bytes: &[u8], parts: &[Part], tr: &[String], rtl: bool) -> Result<Vec<u8>, String> {
    let mut changed = std::collections::HashMap::new();
    for p in parts {
        let mut xml = p.xml.clone();
        for &(s, e, u) in p.paras.iter().rev() {
            let Some(t) = tr.get(u).map(|t| t.trim()).filter(|t| !t.is_empty()) else { continue };
            xml = format!("{}{}{}", &xml[..s], translate_paragraph(&xml[s..e], t, rtl), &xml[e..]);
        }
        changed.insert(p.name.clone(), xml);
    }
    let mut src = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for i in 0..src.len() {
        let f = src.by_index_raw(i).map_err(|e| e.to_string())?;
        let name = f.name().to_string();
        if let Some(xml) = changed.get(&name) {
            drop(f);
            w.start_file(name, opts).map_err(|e| e.to_string())?;
            w.write_all(xml.as_bytes()).map_err(|e| e.to_string())?;
        } else {
            w.raw_copy_file(f).map_err(|e| e.to_string())?;
        }
    }
    Ok(w.finish().map_err(|e| e.to_string())?.into_inner())
}

/// Lines of a page into paragraphs: a paragraph ends at a blank line, after a line that ends a
/// sentence, or after a clearly short line.
pub fn paragraphs(page: &str) -> Vec<String> {
    let lines: Vec<&str> = page.split('\n').map(str::trim).collect();
    let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0).max(1) as f64;
    let mut out = vec![];
    let mut cur: Vec<&str> = vec![];
    for line in lines {
        if line.is_empty() {
            if !cur.is_empty() {
                out.push(cur.join(" "));
                cur.clear();
            }
            continue;
        }
        cur.push(line);
        let ends = line.ends_with(['.', '!', '?', '؟', ':', '։', '。']);
        if ends || (line.chars().count() as f64) < longest * 0.6 {
            out.push(cur.join(" "));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        out.push(cur.join(" "));
    }
    out.into_iter().filter(|p| letter(p)).collect()
}

pub fn parse_pdf_pages(pages: &[String]) -> Result<(Job, Vec<String>), String> {
    let mut units = vec![];
    let layout = pages.iter().map(|p| paragraphs(p).into_iter().map(|t| { units.push(t); units.len() - 1 }).collect()).collect();
    if units.is_empty() {
        return Err("file-no-text".into());
    }
    Ok((Job::Pdf { layout }, units))
}

/// A new Word file: one paragraph per translated piece, a page break between pages.
fn build_pdf_docx(layout: &[Vec<usize>], tr: &[String], rtl: bool, lang: &str) -> Result<Vec<u8>, String> {
    let (bidi, rtl_run) = if rtl { ("<w:bidi/>", "<w:rtl/>") } else { ("", "") };
    let mut body = String::new();
    for (i, page) in layout.iter().enumerate() {
        for (k, &u) in page.iter().enumerate() {
            let brk = if i > 0 && k == 0 { "<w:r><w:br w:type=\"page\"/></w:r>" } else { "" };
            let text = escape_xml(tr.get(u).map(|t| t.trim()).unwrap_or(""));
            body += &format!("<w:p><w:pPr>{bidi}<w:spacing w:after=\"160\" w:line=\"360\" w:lineRule=\"auto\"/></w:pPr>{brk}<w:r><w:rPr><w:rFonts w:ascii=\"Segoe UI\" w:hAnsi=\"Segoe UI\" w:cs=\"Segoe UI\"/>{rtl_run}<w:lang w:val=\"{lang}\" w:bidi=\"{lang}\"/></w:rPr><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>");
        }
    }
    let doc = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1020\" w:right=\"907\" w:bottom=\"1020\" w:left=\"907\" w:header=\"0\" w:footer=\"0\" w:gutter=\"0\"/>{}</w:sectPr></w:body></w:document>", if rtl { "<w:bidi/>" } else { "" });
    let files = [
        ("[Content_Types].xml", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>".to_string()),
        ("_rels/.rels", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>".to_string()),
        ("word/document.xml", doc),
    ];
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (n, c) in files {
        w.start_file(n, opts).map_err(|e| e.to_string())?;
        w.write_all(c.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(w.finish().map_err(|e| e.to_string())?.into_inner())
}

/// Keeps the job; returns its id.
pub fn remember(name: &str, job: Job) -> String {
    let id = crate::util::random_hex(8);
    let mut g = jobs().0.lock().unwrap();
    g.push_back((id.clone(), name.chars().take(200).collect(), job));
    while g.len() > 4 {
        g.pop_front();
    }
    id
}

pub fn check_units(units: &[String]) -> Result<(), String> {
    if units.len() > MAX_UNITS {
        return Err(format!("file-too-big: {} paragraphs", units.len()));
    }
    if units.is_empty() {
        return Err("file-no-text".into());
    }
    Ok(())
}

pub fn safe_name(s: &str, max: usize) -> String {
    s.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 0x20 { '_' } else { c }).take(max).collect()
}

/// (file name for the save box, extension, bytes). The job is used up.
pub fn build(id: &str, translations: &[String], lang: &str, suffix: &str) -> Result<(String, Vec<u8>), String> {
    let mut g = jobs().0.lock().unwrap();
    let at = g.iter().position(|j| j.0 == id).ok_or("file-unreadable: expired")?;
    let (_, name, job) = g.remove(at).unwrap();
    drop(g);
    let tr: Vec<String> = translations.iter().map(|t| t.chars().take(20000).collect()).collect();
    let code = if lang.len() == 2 && lang.chars().all(|c| c.is_ascii_lowercase()) { lang } else { "ar" };
    let rtl = RTL_LANGS.contains(&code);
    let lower = name.to_lowercase();
    let base = if lower.ends_with(".docx") || lower.ends_with(".pdf") { &name[..name.rfind('.').unwrap()] } else { &name[..] };
    let suffix = safe_name(if suffix.trim().is_empty() { code } else { suffix }, 30).replace('_', "");
    let file = format!("{} ({suffix}).docx", safe_name(base, 80));
    let out = match &job {
        Job::Docx { bytes, parts } => build_docx(bytes, parts, &tr, rtl)?,
        Job::Pdf { layout } => build_pdf_docx(layout, &tr, rtl, code)?,
    };
    Ok((file, out))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn sample_docx() -> Vec<u8> {
        let doc = r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Hello </w:t></w:r><w:r><w:t xml:space="preserve">world &amp; friends</w:t></w:r></w:p><w:p/><w:p><w:r><w:t>123</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p w14:paraId="1"><w:r><w:t>In a table</w:t><w:tab/></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#;
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        for (n, c) in [("[Content_Types].xml", "<Types/>"), ("word/document.xml", doc), ("word/header1.xml", r#"<w:hdr><w:p><w:r><w:t>Head</w:t></w:r></w:p></w:hdr>"#), ("word/media/x.bin", "PIC")] {
            w.start_file(n, o).unwrap();
            w.write_all(c.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn read(bytes: &[u8], name: &str) -> String {
        let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut s = String::new();
        z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    }

    #[test]
    fn docx_round_trip_rtl() {
        let (job, units) = parse_docx(sample_docx()).unwrap();
        assert_eq!(units, vec!["Hello world & friends", "In a table", "Head"]);
        let id = remember("تقرير.docx", job);
        let (file, out) = build(&id, &["مرحبا بالعالم <و> الأصدقاء".into(), "في جدول".into(), "رأس".into()], "ar", "العربية").unwrap();
        assert_eq!(file, "تقرير (العربية).docx");
        let doc = read(&out, "word/document.xml");
        assert!(doc.contains("<w:pPr><w:bidi/><w:jc w:val=\"left\"/></w:pPr>"), "{doc}");
        assert!(doc.contains("<w:rPr><w:b/><w:rtl/></w:rPr><w:t xml:space=\"preserve\">مرحبا بالعالم &lt;و&gt; الأصدقاء</w:t>"), "{doc}");
        assert!(doc.contains("<w:r><w:rPr><w:rtl/></w:rPr><w:t></w:t></w:r>"), "{doc}");
        assert!(doc.contains("<w:t>123</w:t>") && !doc.contains("<w:tab/>"));
        assert!(read(&out, "word/header1.xml").contains("رأس"));
        assert_eq!(read(&out, "word/media/x.bin"), "PIC");
        // Parsed again: the translations are the new text.
        let (_, again) = parse_docx(out).unwrap();
        assert_eq!(again[1], "في جدول");
        assert!(build(&id, &[], "ar", "").is_err(), "a job is used once");
    }

    #[test]
    fn ltr_removes_direction() {
        let p = r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl w:val="1"/></w:rPr><w:t>x</w:t></w:r></w:p>"#;
        assert_eq!(set_direction(p, false), "<w:p><w:pPr></w:pPr><w:r><w:rPr></w:rPr><w:t>x</w:t></w:r></w:p>");
    }

    #[test]
    fn pdf_paragraphs_and_pages() {
        let page = "This is a long line of text that goes on\nand ends here.\nShort\n\n12 34\nAnother long line of text that goes on and on";
        assert_eq!(paragraphs(page), vec!["This is a long line of text that goes on and ends here.", "Short", "Another long line of text that goes on and on"]);
        let (job, units) = parse_pdf_pages(&["أولاً.\nثانياً.".into(), "Page two.".into()]).unwrap();
        assert_eq!(units.len(), 3);
        let id = remember("x.pdf", job);
        let (file, out) = build(&id, &["First.".into(), "Second.".into(), "صفحة.".into()], "en", "English").unwrap();
        assert_eq!(file, "x (English).docx");
        let doc = read(&out, "word/document.xml");
        assert!(doc.contains("w:type=\"page\"") && doc.contains("Second.") && !doc.contains("<w:bidi/>"));
        assert!(parse_pdf_pages(&["12 34".into()]).is_err());
    }
}
