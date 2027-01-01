//! Comprehensive unit & headless NSH Desktop/Mobile UI tests for multi-format file previews.

use super::*;
use std::io::Write;
use std::sync::Arc;

fn build_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zw.start_file(*name, opts).expect("start zip entry");
            zw.write_all(data).expect("write zip entry");
        }
        zw.finish().expect("finish zip");
    }
    cursor.into_inner()
}

fn build_fixture_xlsx_bytes() -> Vec<u8> {
    let content_types = br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>
</Types>"#;
    let rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;
    let wb_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
</Relationships>"#;
    let workbook = br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="HonorRoll" sheetId="1" r:id="rId1"/>
    <sheet name="Subjects" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#;
    let shared_strings = br#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="8" uniqueCount="8">
  <si><t>Student</t></si>
  <si><t>Score</t></si>
  <si><t>Award</t></si>
  <si><t>Lin Zhixia</t></si>
  <si><t>Top Scholar</t></si>
  <si><t>Zhou Yubai</t></si>
  <si><t>Merit Star</t></si>
  <si><t>SubjectSummary</t></si>
</sst>"#;
    let sheet1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="B1" t="s"><v>1</v></c>
      <c r="C1" t="s"><v>2</v></c>
    </row>
    <row r="2">
      <c r="A2" t="s"><v>3</v></c>
      <c r="B2"><v>98.5</v></c>
      <c r="C2" t="s"><v>4</v></c>
    </row>
    <row r="3">
      <c r="A3" t="s"><v>5</v></c>
      <c r="B3"><v>95</v></c>
      <c r="C3" t="s"><v>6</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    let sheet2 = br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>7</v></c>
      <c r="B1" t="s"><v>1</v></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>Mathematics</t></is></c>
      <c r="B2"><v>100</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    build_zip_bytes(&[
        ("[Content_Types].xml", content_types),
        ("_rels/.rels", rels),
        ("xl/_rels/workbook.xml.rels", wb_rels),
        ("xl/workbook.xml", workbook),
        ("xl/sharedStrings.xml", shared_strings),
        ("xl/worksheets/sheet1.xml", sheet1),
        ("xl/worksheets/sheet2.xml", sheet2),
    ])
}

fn build_fixture_docx_bytes() -> Vec<u8> {
    let styles = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style>
  <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/></w:style>
</w:styles>"#;
    let doc = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Semester Evaluation Plan</w:t></w:r></w:p>
    <w:p><w:r><w:t>Balanced grading combines academic performance and growth.</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Award Weights</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/></w:numPr></w:pPr><w:r><w:t>Top Scholar: 1 student per class</w:t></w:r></w:p>
    <w:tbl>
      <w:tr><w:tc><w:p><w:r><w:t>Dimension</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Weight</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>Academics</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>85%</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
  </w:body>
</w:document>"#;
    build_zip_bytes(&[("word/styles.xml", styles), ("word/document.xml", doc)])
}

fn build_fixture_pptx_bytes() -> Vec<u8> {
    let pres_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
</Relationships>"#;
    let pres = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId1"/>
    <p:sldId id="257" r:id="rId2"/>
  </p:sldIdLst>
  <p:sldSz cx="12192000" cy="6858000"/>
</p:presentation>"#;
    let slide1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp><p:nvSpPr><p:nvPr><p:ph type="ctrTitle"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>Parent Meeting Deck</a:t></a:r></a:p></p:txBody></p:sp>
    <p:sp><p:txBody><a:p><a:r><a:t>Autumn term highlights and roadmap</a:t></a:r></a:p></p:txBody></p:sp>
  </p:spTree></p:cSld>
</p:sld>"#;
    let slide1_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/>
</Relationships>"#;
    let notes1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Welcome parents and review term progress.</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld>
</p:notes>"#;
    let slide2 = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>Key Metrics Overview</a:t></a:r></a:p></p:txBody></p:sp>
    <p:sp><p:txBody><a:p><a:r><a:t>92.4% homework completion rate</a:t></a:r></a:p></p:txBody></p:sp>
  </p:spTree></p:cSld>
</p:sld>"#;
    build_zip_bytes(&[
        ("ppt/_rels/presentation.xml.rels", pres_rels),
        ("ppt/presentation.xml", pres),
        ("ppt/slides/slide1.xml", slide1),
        ("ppt/slides/_rels/slide1.xml.rels", slide1_rels),
        ("ppt/notesSlides/notesSlide1.xml", notes1),
        ("ppt/slides/slide2.xml", slide2),
    ])
}

/// Builds a minimal valid 2-page PDF document with exact xref offsets for hayro.
fn build_fixture_pdf_bytes() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = vec![0usize];

    let objects: &[&[u8]] = &[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n",
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] /Contents 5 0 R >>\nendobj\n",
        b"4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] /Contents 5 0 R >>\nendobj\n",
        b"5 0 obj\n<< /Length 36 >>\nstream\n0.17 0.36 0.52 rg\n20 320 260 40 re f\nendstream\nendobj\n",
    ];
    for obj in objects {
        offsets.push(out.len());
        out.extend_from_slice(obj);
    }
    let xref_pos = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
    for off in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            offsets.len()
        )
        .as_bytes(),
    );
    out
}

#[test]
fn parsers_decode_all_expanded_formats_and_enforce_security_bounds() {
    // 1. Multi-sheet XLSX
    let xlsx = decode_file_preview(
        "honor_roll.xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        build_fixture_xlsx_bytes(),
    )
    .expect("xlsx must decode");
    match xlsx {
        ParsedFilePreview::Spreadsheet(sp) => {
            assert_eq!(sp.sheets.len(), 2);
            assert_eq!(sp.sheets[0].name, "HonorRoll");
            assert_eq!(sp.sheets[0].headers, vec!["Student", "Score", "Award"]);
            assert_eq!(sp.sheets[0].rows.len(), 2);
            assert_eq!(sp.sheets[0].rows[0][0], "Lin Zhixia");
            assert_eq!(sp.sheets[0].rows[0][1], "98.5");
            assert!(sp.sheets[0].numeric_cols[1]);
            assert_eq!(sp.sheets[1].name, "Subjects");
            assert_eq!(sp.sheets[1].rows[0][0], "Mathematics");
        }
        other => panic!("expected Spreadsheet, got {other:?}"),
    }

    // 2. CSV & JSONL delimited tables
    let csv = decode_file_preview(
        "scores.csv",
        "text/csv",
        b"Name,Score\n\"Lin, Zhixia\",98.5\nZhou,95\n".to_vec(),
    )
    .expect("csv must decode");
    match csv {
        ParsedFilePreview::Spreadsheet(sp) => {
            assert!(sp.raw_source.is_some());
            assert_eq!(sp.sheets[0].rows[0][0], "Lin, Zhixia");
            assert!(sp.sheets[0].numeric_cols[1]);
        }
        other => panic!("expected Spreadsheet for CSV, got {other:?}"),
    }

    // 3. Word DOCX (headings -> TOC + list + table)
    let docx = decode_file_preview(
        "plan.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        build_fixture_docx_bytes(),
    )
    .expect("docx must decode");
    match docx {
        ParsedFilePreview::WordDoc(doc) => {
            assert_eq!(doc.toc.len(), 2);
            assert_eq!(doc.toc[0].title, "Semester Evaluation Plan");
            assert_eq!(doc.table_count, 1);
            assert!(doc.word_count >= 12);
        }
        other => panic!("expected WordDoc, got {other:?}"),
    }

    // 4. RTF document
    let rtf = decode_file_preview(
        "memo.rtf",
        "application/rtf",
        br#"{\rtf1\ansi{\fonttbl\f0 Helvetica;}Hello OarChat\par Second line}"#.to_vec(),
    )
    .expect("rtf must decode");
    match rtf {
        ParsedFilePreview::WordDoc(doc) => {
            assert!(doc.plain_text.contains("Hello OarChat"));
            assert!(doc.plain_text.contains("Second line"));
        }
        other => panic!("expected WordDoc for RTF, got {other:?}"),
    }

    // 5. PowerPoint PPTX (2 slides + speaker notes)
    let pptx = decode_file_preview(
        "meeting.pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        build_fixture_pptx_bytes(),
    )
    .expect("pptx must decode");
    match pptx {
        ParsedFilePreview::SlideDeck(deck) => {
            assert_eq!(deck.slides.len(), 2);
            assert_eq!(deck.slides[0].title, "Parent Meeting Deck");
            assert!(deck.slides[0].notes.contains("Welcome parents"));
            assert_eq!(deck.slides[1].title, "Key Metrics Overview");
        }
        other => panic!("expected SlideDeck, got {other:?}"),
    }

    // 6. PDF via Pure Rust hayro
    let pdf = decode_file_preview("spec.pdf", "application/pdf", build_fixture_pdf_bytes())
        .expect("pdf must decode");
    match pdf {
        ParsedFilePreview::Pdf(doc) => {
            assert_eq!(doc.page_count, 2);
            let bmp = doc.first_page.expect("first PDF page rasterized");
            assert!(bmp.width > 100 && bmp.height > 100);
            assert_eq!(bmp.rgba.len(), (bmp.width * bmp.height * 4) as usize);
        }
        other => panic!("expected Pdf, got {other:?}"),
    }

    // 7. Archive ZIP (strips path traversal + in-memory sub-file preview!)
    let arch_bytes = build_zip_bytes(&[
        ("../../etc/passwd", b"root:x:0:0"),
        ("docs/README.md", b"# Archive Notes\nLocal inspect works."),
        ("data/scores.csv", b"Name,Score\nAlice,99\n"),
    ]);
    let arch =
        decode_file_preview("bundle.zip", "application/zip", arch_bytes).expect("zip must decode");
    match arch {
        ParsedFilePreview::Archive(a) => {
            assert_eq!(a.entries.len(), 2, "path traversal entry must be stripped");
            assert!(a.entries.iter().all(|e| !e.path.contains("..")));
            let sub = parsers::decode_archive_subfile(
                Arc::clone(&a.raw_bytes),
                a.kind,
                "data/scores.csv",
            )
            .expect("inline csv sub-preview inside zip must decode");
            assert!(matches!(sub, ParsedFilePreview::Spreadsheet(_)));
        }
        other => panic!("expected Archive, got {other:?}"),
    }

    // 8. Vector SVG via resvg (blocks external file href!)
    let svg_raw = br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="64" height="64" viewBox="0 0 64 64"><rect width="64" height="64" rx="12" fill="steelblue"/><image xlink:href="/etc/passwd" width="32" height="32"/></svg>"#;
    let svg = decode_file_preview("logo.svg", "image/svg+xml", svg_raw.to_vec())
        .expect("svg must rasterize cleanly");
    match svg {
        ParsedFilePreview::Svg(sdoc) => {
            assert!(sdoc.bitmap.width > 0 && sdoc.bitmap.height > 0);
            assert_eq!(sdoc.viewbox_w, 64.0);
        }
        other => panic!("expected Svg, got {other:?}"),
    }

    // 9. Structured JSON & Unified Diff
    let json = decode_file_preview(
        "config.json",
        "application/json",
        br#"{"service":"oarchat","limits":{"rows":10000}}"#.to_vec(),
    )
    .expect("json must decode");
    match json {
        ParsedFilePreview::Structured(sd) => {
            assert!(sd.valid);
            assert_eq!(sd.format_label, "JSON");
            assert!(sd.key_count >= 3);
        }
        other => panic!("expected Structured, got {other:?}"),
    }

    let diff = decode_file_preview(
        "fix.patch",
        "text/x-diff",
        b"--- a/foo.rs\n+++ b/foo.rs\n@@ -1,2 +1,3 @@\n fn a() {}\n-old\n+new1\n+new2\n".to_vec(),
    )
    .expect("diff must decode");
    match diff {
        ParsedFilePreview::Diff(d) => {
            assert_eq!(d.files_changed, 1);
            assert_eq!(d.additions, 2);
            assert_eq!(d.deletions, 1);
        }
        other => panic!("expected Diff, got {other:?}"),
    }

    // 10. Friendly type labels & unsupported binary rejection
    assert_eq!(
        friendly_format_label_key("OarChat-2.4.dmg", "application/x-apple-diskimage"),
        "fileTypeDiskImage"
    );
    assert_eq!(
        decode_file_preview(
            "OarChat.dmg",
            "application/x-apple-diskimage",
            vec![1, 2, 3]
        ),
        Err(FilePreviewDecodeError::Unsupported)
    );
}

fn multi_format_preview_fixture_view(
    mobile: bool,
    width: f32,
) -> impl nsh_core::prelude::IntoElement {
    use crate::state::{ActiveOverlay, ClientStore};
    use nsh_core::prelude::*;
    use oarchat_ui::{ViewportProfile, WindowChromeInsets};
    use uuid::Uuid;

    let xlsx_p = Arc::new(
        decode_file_preview("honor_roll.xlsx", "", build_fixture_xlsx_bytes())
            .expect("fixture xlsx"),
    );
    let docx_p = Arc::new(
        decode_file_preview("plan.docx", "", build_fixture_docx_bytes()).expect("fixture docx"),
    );
    let pptx_p = Arc::new(
        decode_file_preview("meeting.pptx", "", build_fixture_pptx_bytes()).expect("fixture pptx"),
    );
    let pdf_p = Arc::new(
        decode_file_preview("spec.pdf", "application/pdf", build_fixture_pdf_bytes())
            .expect("fixture pdf"),
    );
    let arch_p = Arc::new(
        decode_file_preview(
            "bundle.zip",
            "application/zip",
            build_zip_bytes(&[("README.md", b"# Hello Zip"), ("data.csv", b"A,B\n1,2\n")]),
        )
        .expect("fixture zip"),
    );

    let store = ClientStore::init_with_fixture(Some("chat_light"));
    store.viewport.set(ViewportProfile {
        width,
        is_touch: mobile,
        text_scale: 1.0,
        reduce_motion: true,
        chrome: if mobile {
            WindowChromeInsets {
                safe_top: 44.0,
                safe_bottom: 34.0,
                ..WindowChromeInsets::linux_ssd()
            }
        } else {
            WindowChromeInsets::macos_windowed(69.0)
        },
    });

    let fid_xlsx = Uuid::from_u128(101);
    let fid_csv = Uuid::from_u128(102);
    let fid_docx = Uuid::from_u128(103);
    let fid_pptx = Uuid::from_u128(104);
    let fid_pdf = Uuid::from_u128(105);
    let fid_zip = Uuid::from_u128(106);
    let fid_svg = Uuid::from_u128(107);
    let fid_json = Uuid::from_u128(108);
    let fid_diff = Uuid::from_u128(109);
    let fid_dmg = Uuid::from_u128(110);

    let xp = Arc::clone(&xlsx_p);
    let dp = Arc::clone(&docx_p);
    let pp = Arc::clone(&pptx_p);
    let fp = Arc::clone(&pdf_p);
    let ap = Arc::clone(&arch_p);

    view()
        .w_full()
        .h_full()
        .flex_col()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(2.0))
                .child(
                    view()
                        .test_id("open-xlsx")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((fid_xlsx, Arc::clone(&xp))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_xlsx),
                                name: "honor_roll.xlsx".into(),
                                mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".into(),
                                size_bytes: 9420,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("xlsx")),
                )
                .child(
                    view()
                        .test_id("open-csv")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_content.set(Some((fid_csv, "Name,Score\nAlice,99\nBob,94\n".into())));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_csv),
                                name: "scores.csv".into(),
                                mime: "text/csv".into(),
                                size_bytes: 64,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("csv")),
                )
                .child(
                    view()
                        .test_id("open-docx")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((fid_docx, Arc::clone(&dp))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_docx),
                                name: "plan.docx".into(),
                                mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
                                size_bytes: 14800,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("docx")),
                )
                .child(
                    view()
                        .test_id("open-pptx")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((fid_pptx, Arc::clone(&pp))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_pptx),
                                name: "meeting.pptx".into(),
                                mime: "application/vnd.openxmlformats-officedocument.presentationml.presentation".into(),
                                size_bytes: 34000,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("pptx")),
                )
                .child(
                    view()
                        .test_id("open-pdf")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((fid_pdf, Arc::clone(&fp))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_pdf),
                                name: "spec.pdf".into(),
                                mime: "application/pdf".into(),
                                size_bytes: 2048,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("pdf")),
                )
                .child(
                    view()
                        .test_id("open-zip")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((fid_zip, Arc::clone(&ap))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_zip),
                                name: "bundle.zip".into(),
                                mime: "application/zip".into(),
                                size_bytes: 1024,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("zip")),
                )
                .child(
                    view()
                        .test_id("open-svg")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_content.set(Some((
                                fid_svg,
                                r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><rect width="64" height="64" fill="steelblue"/></svg>"#.into(),
                            )));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_svg),
                                name: "icon.svg".into(),
                                mime: "image/svg+xml".into(),
                                size_bytes: 180,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("svg")),
                )
                .child(
                    view()
                        .test_id("open-json")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_content.set(Some((
                                fid_json,
                                r#"{"service":"oarchat","enabled":true}"#.into(),
                            )));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_json),
                                name: "config.json".into(),
                                mime: "application/json".into(),
                                size_bytes: 120,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("json")),
                )
                .child(
                    view()
                        .test_id("open-diff")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_content.set(Some((
                                fid_diff,
                                "--- a/a.rs\n+++ b/a.rs\n@@ -1,1 +1,2 @@\n-old\n+new\n".into(),
                            )));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_diff),
                                name: "fix.diff".into(),
                                mime: "text/x-diff".into(),
                                size_bytes: 96,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("diff")),
                )
                .child(
                    view()
                        .test_id("open-dmg")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(fid_dmg),
                                name: "OarChat-2.4.dmg".into(),
                                mime: "application/x-apple-diskimage".into(),
                                size_bytes: 68_000_000,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("dmg")),
                ),
        )
        .child(crate::panels::active_overlay_layer(store))
}

#[nsh_core::prelude::component]
fn DesktopMultiFormatPreviewFixture() -> impl nsh_core::prelude::IntoElement {
    multi_format_preview_fixture_view(false, 1280.0)
}

#[nsh_core::prelude::component]
fn MobileMultiFormatPreviewFixture() -> impl nsh_core::prelude::IntoElement {
    multi_format_preview_fixture_view(true, 390.0)
}

#[test]
fn desktop_and_mobile_multi_format_previews_render_interactively_without_overflow() {
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    // ── Desktop (1280x800) full interactive walkthrough ──────────────────────
    let mut cfg = EngineConfig::new(windowed_root::<DesktopMultiFormatPreviewFixture>());
    cfg.environment.os = nsh_core::platform::Os::MacOs;
    cfg.viewport = Size::new(Points(1280.0), Points(800.0));
    let mut app = Headless::start(cfg).expect("start desktop multi-format fixture");

    // 1. XLSX multi-sheet + DataTable real geometry + sheet tab switch
    app.wait_for("id:open-xlsx")
        .expect("desktop fixture mounted");
    app.press("id:open-xlsx").expect("open xlsx");
    app.wait_for("id:file-preview-spreadsheet")
        .expect("xlsx mounts spreadsheet viewer");
    let tbl_rect = app
        .screen()
        .layout("id:file-preview-spreadsheet-table")
        .unwrap()
        .expect("DataTable layout");
    assert!(
        tbl_rect.bounds.size.width.0 >= 700.0 && tbl_rect.bounds.size.height.0 >= 300.0,
        "desktop spreadsheet DataTable must fill modal height cleanly: {:?}",
        tbl_rect.bounds
    );
    app.wait_for("id:file-preview-sheet-tab-0")
        .expect("sheet 0 tab visible");
    app.press("id:file-preview-sheet-tab-1")
        .expect("switch to sheet 1");
    app.wait_for("Subjects").expect("sheet 1 active");
    app.press("id:file-preview-close").expect("close xlsx");

    // 2. CSV Table <-> Source toggle
    app.press("id:open-csv").expect("open csv");
    app.wait_for("id:file-preview-spreadsheet")
        .expect("csv defaults to table mode");
    app.press("id:file-preview-tab-source")
        .expect("switch csv to source");
    app.wait_for("id:file-preview-wrap-toggle")
        .expect("csv source mode shows wrap toggle");
    app.press("id:file-preview-close").expect("close csv");

    // 3. Word DOCX + collapsible TOC
    app.press("id:open-docx").expect("open docx");
    app.wait_for("id:file-preview-word-doc")
        .expect("docx renders document view");
    app.wait_for("id:file-preview-word-toc")
        .expect("desktop docx shows TOC sidebar");
    app.press("id:file-preview-toc-toggle")
        .expect("collapse docx TOC");
    app.wait_for("Semester Evaluation Plan")
        .expect("docx heading still rendered");
    assert!(
        app.screen()
            .layout("id:file-preview-word-toc")
            .unwrap()
            .is_none(),
        "TOC toggle must hide sidebar"
    );
    app.press("id:file-preview-close").expect("close docx");

    // 4. PowerPoint PPTX + slide stepping + notes toggle
    app.press("id:open-pptx").expect("open pptx");
    app.wait_for("id:file-preview-slide-deck")
        .expect("pptx mounts slide deck");
    app.wait_for("Parent Meeting Deck").expect("slide 1 title");
    app.wait_for("id:file-preview-slide-notes")
        .expect("slide 1 speaker notes visible");
    app.press("id:file-preview-slide-next")
        .expect("advance to slide 2");
    app.wait_for("Key Metrics Overview").expect("slide 2 title");
    app.press("id:file-preview-close").expect("close pptx");

    // 5. PDF multi-page viewer + zoom
    app.press("id:open-pdf").expect("open pdf");
    app.wait_for("id:file-preview-pdf")
        .expect("pdf mounts multi-page viewer");
    app.press("id:file-preview-pdf-zoom-in")
        .expect("zoom in pdf");
    app.wait_for("125%").expect("pdf zoom updates to 125%");
    app.press("id:file-preview-close").expect("close pdf");

    // 6. ZIP archive tree + sub-preview pane
    app.press("id:open-zip").expect("open zip");
    app.wait_for("id:file-preview-archive")
        .expect("zip mounts archive explorer");
    app.wait_for("id:file-preview-archive-subpreview")
        .expect("desktop zip mounts right sub-preview pane");
    app.press("id:file-preview-close").expect("close zip");

    // 7. SVG vector render + Source switch
    app.press("id:open-svg").expect("open svg");
    app.wait_for("id:file-preview-svg")
        .expect("svg mounts vector previewer");
    app.press("id:file-preview-tab-source")
        .expect("switch svg to XML source");
    app.wait_for("id:file-preview-wrap-toggle")
        .expect("svg source shows wrap toggle");
    app.press("id:file-preview-close").expect("close svg");

    // 8. JSON structured tree + Source switch
    app.press("id:open-json").expect("open json");
    app.wait_for("id:file-preview-structured")
        .expect("json defaults to structured tree");
    app.press("id:file-preview-tab-source")
        .expect("switch json to source");
    app.wait_for("id:file-preview-wrap-toggle")
        .expect("json source shows wrap toggle");
    app.press("id:file-preview-close").expect("close json");

    // 9. Unified Diff view
    app.press("id:open-diff").expect("open diff");
    app.wait_for("id:file-preview-diff")
        .expect("diff mounts semantic diff viewer");
    app.press("id:file-preview-close").expect("close diff");

    // 10. Refined DMG fallback (friendly label, zero raw MIME string!)
    app.press("id:open-dmg").expect("open dmg");
    app.wait_for("id:file-preview-info-card")
        .expect("unsupported dmg renders refined fallback card");
    let tree_dump = format!("{:?}", app.screen());
    assert!(
        !tree_dump.contains("application/x-apple-diskimage"),
        "refined fallback card must not expose raw technical MIME string"
    );
    app.press("id:file-preview-close").expect("close dmg");

    // ── Mobile (390x780) Excel full-bleed layout & geometry check ────────────
    let mut mcfg = EngineConfig::new(windowed_root::<MobileMultiFormatPreviewFixture>());
    mcfg.environment.os = nsh_core::platform::Os::Ios;
    mcfg.viewport = Size::new(Points(390.0), Points(780.0));
    let mut mob = Headless::start(mcfg).expect("start mobile multi-format fixture");
    mob.wait_for("id:open-xlsx")
        .expect("mobile fixture mounted");
    mob.press("id:open-xlsx").expect("open mobile xlsx");
    mob.wait_for("id:file-preview-spreadsheet")
        .expect("mobile xlsx mounts spreadsheet");
    let m_dlg = mob
        .screen()
        .layout("id:dialog-file-preview")
        .unwrap()
        .expect("mobile dialog bounds");
    assert!(
        m_dlg.bounds.origin.x.0 + m_dlg.bounds.size.width.0 <= 390.5,
        "mobile file preview must not overflow 390px viewport: {:?}",
        m_dlg.bounds
    );
    let m_tbl = mob
        .screen()
        .layout("id:file-preview-spreadsheet-table")
        .unwrap()
        .expect("mobile spreadsheet table bounds");
    assert!(
        m_tbl.bounds.size.height.0 >= 380.0,
        "mobile spreadsheet DataTable must fill full-bleed reading height: {:?}",
        m_tbl.bounds
    );
    mob.press("id:file-preview-close")
        .expect("close mobile xlsx");
}

fn build_fixture_banner_xlsx_bytes() -> Vec<u8> {
    let content_types = br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#;
    let rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;
    let wb_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;
    let workbook = br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="BannerSheet" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#;
    let sheet1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Class 2608 Honor Roll</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>Student</t></is></c>
      <c r="B2" t="inlineStr"><is><t>Score</t></is></c>
      <c r="C2" t="inlineStr"><is><t>Award</t></is></c>
    </row>
    <row r="3">
      <c r="A3" t="inlineStr"><is><t>Lin Zhixia</t></is></c>
      <c r="B3"><v>99.5</v></c>
      <c r="C3" t="inlineStr"><is><t>Gold Star</t></is></c>
    </row>
    <row r="4">
      <c r="A4" t="inlineStr"><is><t>Zhou Yubai</t></is></c>
      <c r="B4"><v>96</v></c>
      <c r="C4" t="inlineStr"><is><t>Silver Star</t></is></c>
    </row>
  </sheetData>
</worksheet>"#;
    build_zip_bytes(&[
        ("[Content_Types].xml", content_types),
        ("_rels/.rels", rels),
        ("xl/_rels/workbook.xml.rels", wb_rels),
        ("xl/workbook.xml", workbook),
        ("xl/worksheets/sheet1.xml", sheet1),
    ])
}

fn build_fixture_mixed_runs_docx_bytes() -> Vec<u8> {
    let styles = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style>
  <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/></w:style>
</w:styles>"#;
    let doc = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Release Overview</w:t></w:r></w:p>
    <w:p>
      <w:r><w:t>Run </w:t></w:r>
      <w:r><w:rPr><w:b/></w:rPr><w:t>zero-peek</w:t></w:r>
      <w:r><w:rPr><w:i/></w:rPr><w:t> local</w:t></w:r>
      <w:r><w:rPr><w:rFonts w:ascii="Consolas"/></w:rPr><w:t> decode()</w:t></w:r>
    </w:p>
    <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Verification Checklist</w:t></w:r></w:p>
  </w:body>
</w:document>"#;
    build_zip_bytes(&[("word/styles.xml", styles), ("word/document.xml", doc)])
}

#[test]
fn parsers_handle_banner_rows_gbk_csv_deep_yaml_and_mixed_docx_runs() {
    // 1. Excel merged single-cell title banner Row 1 promoted out of headers
    let banner_xlsx = decode_file_preview(
        "class_2608.xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        build_fixture_banner_xlsx_bytes(),
    )
    .expect("banner xlsx must decode");
    match banner_xlsx {
        ParsedFilePreview::Spreadsheet(sp) => {
            let sh = &sp.sheets[0];
            assert_eq!(sh.title_banner.as_deref(), Some("Class 2608 Honor Roll"));
            assert_eq!(sh.headers, vec!["Student", "Score", "Award"]);
            assert_eq!(sh.first_data_row_num, 3);
            assert_eq!(sh.rows.len(), 2);
            assert_eq!(sh.rows[0][0], "Lin Zhixia");
            assert!(sh.numeric_cols[1]);
        }
        other => panic!("expected Spreadsheet, got {other:?}"),
    }

    // 2. GBK/GB18030 Chinese CSV decoded cleanly without mojibake
    let cjk_csv = "\u{59D3}\u{540D},\u{6210}\u{7EE9},\u{7B49}\u{7EA7}\n\u{6797}\u{77E5}\u{590F},98.5,\u{4F18}\u{79C0}\n";
    let (gbk_bytes, _, had_err) = encoding_rs::GB18030.encode(cjk_csv);
    assert!(!had_err, "GB18030 test encode must succeed");
    let gbk_csv = decode_file_preview("export_gbk.csv", "text/csv", gbk_bytes.into_owned())
        .expect("GBK CSV must decode");
    match gbk_csv {
        ParsedFilePreview::Spreadsheet(sp) => {
            let sh = &sp.sheets[0];
            assert_eq!(sh.headers[0], "\u{59D3}\u{540D}");
            assert_eq!(sh.headers[1], "\u{6210}\u{7EE9}");
            assert_eq!(sh.rows[0][0], "\u{6797}\u{77E5}\u{590F}");
            assert_eq!(sh.rows[0][1], "98.5");
            assert!(sh.numeric_cols[1]);
            assert!(
                !sh.rows[0][0].contains('\u{FFFD}'),
                "GBK decode must not contain replacement characters"
            );
        }
        other => panic!("expected Spreadsheet for GBK CSV, got {other:?}"),
    }

    // 3. 4-level deeply nested YAML preserves hierarchy
    let nested_yaml = b"service:\n  name: oarchat\n  storage:\n    pool:\n      max_conn: 32\n      replicas:\n        - primary\n        - standby\n";
    let yaml_doc = decode_file_preview("deploy.yaml", "application/yaml", nested_yaml.to_vec())
        .expect("nested yaml must decode");
    match yaml_doc {
        ParsedFilePreview::Structured(sd) => {
            assert!(sd.valid);
            assert_eq!(sd.format_label, "YAML");
            let StructuredValue::Object(root_map) = &sd.root.value else {
                panic!("expected root YAML object");
            };
            let svc = root_map
                .iter()
                .find(|n| n.key == "service")
                .expect("service key");
            let StructuredValue::Object(svc_map) = &svc.value else {
                panic!("expected nested service object");
            };
            let storage = svc_map
                .iter()
                .find(|n| n.key == "storage")
                .expect("storage key");
            let StructuredValue::Object(st_map) = &storage.value else {
                panic!("expected nested storage object");
            };
            let pool = st_map.iter().find(|n| n.key == "pool").expect("pool key");
            let StructuredValue::Object(pool_map) = &pool.value else {
                panic!("expected nested pool object");
            };
            let replicas = pool_map
                .iter()
                .find(|n| n.key == "replicas")
                .expect("replicas key");
            let StructuredValue::Array(items) = &replicas.value else {
                panic!("expected replicas array, got {:?}", replicas.value);
            };
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].value, StructuredValue::String("primary".into()));
            assert_eq!(items[1].value, StructuredValue::String("standby".into()));
        }
        other => panic!("expected Structured for YAML, got {other:?}"),
    }

    // 4. Mixed bold/italic/code runs preserved in DOCX paragraphs
    let mixed_docx = decode_file_preview(
        "mixed.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        build_fixture_mixed_runs_docx_bytes(),
    )
    .expect("mixed docx must decode");
    match mixed_docx {
        ParsedFilePreview::WordDoc(doc) => {
            let para = doc
                .blocks
                .iter()
                .find_map(|b| match b {
                    DocBlock::Paragraph { runs } => Some(runs),
                    _ => None,
                })
                .expect("mixed paragraph present");
            assert_eq!(para.len(), 4);
            assert!(!para[0].bold && !para[0].italic && !para[0].code);
            assert!(para[1].bold);
            assert!(para[2].italic);
            assert!(para[3].code);
        }
        other => panic!("expected WordDoc, got {other:?}"),
    }
}

fn audit_regression_fixture_view(mobile: bool, width: f32) -> impl nsh_core::prelude::IntoElement {
    use crate::state::{ActiveOverlay, ClientStore};
    use nsh_core::prelude::*;
    use oarchat_ui::{ViewportProfile, WindowChromeInsets};
    use uuid::Uuid;

    let banner_xlsx = Arc::new(
        decode_file_preview("banner.xlsx", "", build_fixture_banner_xlsx_bytes())
            .expect("banner xlsx"),
    );
    let mixed_docx = Arc::new(
        decode_file_preview("mixed.docx", "", build_fixture_mixed_runs_docx_bytes())
            .expect("mixed docx"),
    );
    let pptx_p = Arc::new(
        decode_file_preview("meeting.pptx", "", build_fixture_pptx_bytes()).expect("pptx"),
    );
    let pdf_p = Arc::new(
        decode_file_preview("spec.pdf", "application/pdf", build_fixture_pdf_bytes()).expect("pdf"),
    );
    let bad_pdf = Arc::new(ParsedFilePreview::Pdf(ParsedPdfDoc {
        raw_bytes: Arc::new(b"corrupt-pdf-bytes".to_vec()),
        page_count: 2,
        page_sizes: vec![(300.0, 400.0), (300.0, 400.0)],
        first_page: None,
        truncated: false,
    }));
    let nested_xlsx_bytes = build_fixture_xlsx_bytes();
    let zip_with_xlsx = Arc::new(
        decode_file_preview(
            "nested_bundle.zip",
            "application/zip",
            build_zip_bytes(&[
                ("README.md", b"# Root Note\nInspect nested workbook."),
                ("reports/honor.xlsx", &nested_xlsx_bytes),
            ]),
        )
        .expect("zip with nested xlsx"),
    );

    let store = ClientStore::init_with_fixture(Some("chat_light"));
    store.viewport.set(ViewportProfile {
        width,
        is_touch: mobile,
        text_scale: 1.0,
        reduce_motion: true,
        chrome: if mobile {
            WindowChromeInsets {
                safe_top: 44.0,
                safe_bottom: 34.0,
                ..WindowChromeInsets::linux_ssd()
            }
        } else {
            WindowChromeInsets::macos_windowed(69.0)
        },
    });

    let f1 = Uuid::from_u128(201);
    let f2 = Uuid::from_u128(202);
    let f3 = Uuid::from_u128(203);
    let f4 = Uuid::from_u128(204);
    let f5 = Uuid::from_u128(205);
    let f6 = Uuid::from_u128(206);
    let f7 = Uuid::from_u128(207);

    view()
        .w_full()
        .h_full()
        .flex_col()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(2.0))
                .child(
                    view()
                        .test_id("aud-banner-xlsx")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((f1, Arc::clone(&banner_xlsx))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f1),
                                name: "banner.xlsx".into(),
                                mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".into(),
                                size_bytes: 4096,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("bx")),
                )
                .child(
                    view()
                        .test_id("aud-mixed-docx")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((f2, Arc::clone(&mixed_docx))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f2),
                                name: "mixed.docx".into(),
                                mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
                                size_bytes: 4096,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("md")),
                )
                .child(
                    view()
                        .test_id("aud-pptx")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((f3, Arc::clone(&pptx_p))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f3),
                                name: "meeting.pptx".into(),
                                mime: "application/vnd.openxmlformats-officedocument.presentationml.presentation".into(),
                                size_bytes: 4096,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("pp")),
                )
                .child(
                    view()
                        .test_id("aud-pdf")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((f4, Arc::clone(&pdf_p))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f4),
                                name: "spec.pdf".into(),
                                mime: "application/pdf".into(),
                                size_bytes: 2048,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("pf")),
                )
                .child(
                    view()
                        .test_id("aud-bad-pdf")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((f5, Arc::clone(&bad_pdf))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f5),
                                name: "corrupt.pdf".into(),
                                mime: "application/pdf".into(),
                                size_bytes: 64,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("bp")),
                )
                .child(
                    view()
                        .test_id("aud-zip-xlsx")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_parsed.set(Some((f6, Arc::clone(&zip_with_xlsx))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f6),
                                name: "nested_bundle.zip".into(),
                                mime: "application/zip".into(),
                                size_bytes: 8192,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("zx")),
                )
                .child(
                    view()
                        .test_id("aud-svg")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_content.set(Some((
                                f7,
                                r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><rect width="64" height="64" fill="steelblue"/></svg>"#.into(),
                            )));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f7),
                                name: "badge.svg".into(),
                                mime: "image/svg+xml".into(),
                                size_bytes: 180,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("sv")),
                ),
        )
        .child(crate::panels::active_overlay_layer(store))
}

#[nsh_core::prelude::component]
fn DesktopAuditRegressionFixture() -> impl nsh_core::prelude::IntoElement {
    audit_regression_fixture_view(false, 1280.0)
}

#[nsh_core::prelude::component]
fn MobileAuditRegressionFixture() -> impl nsh_core::prelude::IntoElement {
    audit_regression_fixture_view(true, 390.0)
}

#[test]
fn audit_regressions_banner_zip_substate_pdf_failure_toc_and_mobile_walkthrough() {
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    // ── Desktop audit regressions (1280x800) ─────────────────────────────────
    let mut cfg = EngineConfig::new(windowed_root::<DesktopAuditRegressionFixture>());
    cfg.environment.os = nsh_core::platform::Os::MacOs;
    cfg.viewport = Size::new(Points(1280.0), Points(800.0));
    let mut app = Headless::start(cfg).expect("start desktop audit fixture");
    app.wait_for("id:aud-banner-xlsx").expect("mounted");

    // 1. Excel merged single-cell banner renders above DataTable
    app.press("id:aud-banner-xlsx").expect("open banner xlsx");
    app.wait_for("id:file-preview-sheet-banner")
        .expect("title banner strip mounts above DataTable");
    app.wait_for("Class 2608 Honor Roll")
        .expect("banner text visible");
    app.press("id:file-preview-close")
        .expect("close banner xlsx");

    // 2. DOCX TOC highlights heading cleanly WITHOUT polluting search input
    app.press("id:aud-mixed-docx").expect("open mixed docx");
    app.wait_for("id:file-preview-word-toc")
        .expect("desktop TOC visible");
    app.press("id:file-preview-toc-item-1")
        .expect("select heading 2 in TOC");
    app.wait_for("Verification Checklist")
        .expect("heading 2 rendered");
    assert!(
        app.screen()
            .layout("id:file-preview-search-clear")
            .unwrap()
            .is_none(),
        "clicking TOC item must not overwrite search_query"
    );
    app.press("id:file-preview-close")
        .expect("close mixed docx");

    // 3. ZIP sub-preview preserves interactive state across sheet tab switch!
    app.press("id:aud-zip-xlsx").expect("open nested zip");
    app.wait_for("id:file-preview-archive")
        .expect("archive mounted");
    // Entry 1 is reports/honor.xlsx (entries sorted alphabetically: README.md, reports/honor.xlsx)
    app.wait_for("id:file-preview-archive-entry-1")
        .expect("nested xlsx entry present");
    app.press("id:file-preview-archive-entry-1")
        .expect("open nested xlsx inside zip");
    app.wait_for("id:file-preview-spreadsheet")
        .expect("nested xlsx renders spreadsheet viewer inside zip");
    app.wait_for("id:file-preview-sheet-tab-1")
        .expect("nested xlsx has second sheet tab");
    app.press("id:file-preview-sheet-tab-1")
        .expect("switch nested xlsx to sheet 2");
    app.wait_for("Subjects")
        .expect("nested xlsx stays on sheet 2");
    // Switching back to README.md resets sub-signals cleanly
    app.press("id:file-preview-archive-entry-0")
        .expect("switch back to README.md inside zip");
    app.wait_for("Inspect nested workbook.")
        .expect("README.md renders inside zip");
    app.press("id:file-preview-close")
        .expect("close nested zip");

    // 4. PDF async page 2 + corrupt PDF fails gracefully without infinite retry
    app.press("id:aud-pdf").expect("open valid pdf");
    app.wait_for("id:file-preview-pdf").expect("pdf mounted");
    app.press("id:file-preview-pdf-next")
        .expect("step to page 2");
    app.wait_for("2 / 2").expect("page 2 indicator");
    app.press("id:file-preview-close").expect("close valid pdf");

    app.press("id:aud-bad-pdf").expect("open corrupt pdf");
    app.wait_for("id:file-preview-pdf-page-error")
        .expect("corrupt PDF page transitions to cached error card without retrying forever");
    app.press("id:file-preview-close")
        .expect("close corrupt pdf");

    // ── Mobile (390x780) full multi-format interactive walkthrough ───────────
    let mut mcfg = EngineConfig::new(windowed_root::<MobileAuditRegressionFixture>());
    mcfg.environment.os = nsh_core::platform::Os::Ios;
    mcfg.viewport = Size::new(Points(390.0), Points(780.0));
    let mut mob = Headless::start(mcfg).expect("start mobile audit fixture");
    mob.wait_for("id:aud-banner-xlsx").expect("mobile mounted");

    let assert_mobile_in_bounds = |m: &Headless, label: &str| {
        let r = m
            .screen()
            .layout("id:dialog-file-preview")
            .unwrap()
            .expect("mobile dialog layout");
        assert!(
            r.bounds.origin.x.0 + r.bounds.size.width.0 <= 390.5,
            "mobile {label} must not overflow 390px viewport: {:?}",
            r.bounds
        );
    };

    // Mobile XLSX with banner
    mob.press("id:aud-banner-xlsx")
        .expect("mobile open banner xlsx");
    mob.wait_for("id:file-preview-sheet-banner")
        .expect("mobile xlsx banner visible");
    assert_mobile_in_bounds(&mob, "xlsx");
    mob.press("id:file-preview-close")
        .expect("close mobile xlsx");

    // Mobile DOCX + collapsible TOC drawer
    mob.press("id:aud-mixed-docx").expect("mobile open docx");
    mob.wait_for("id:file-preview-word-doc")
        .expect("mobile docx mounted");
    assert!(
        mob.screen()
            .layout("id:file-preview-word-toc")
            .unwrap()
            .is_none(),
        "mobile TOC should start closed"
    );
    mob.wait_for("id:file-preview-mobile-toc-toggle")
        .expect("mobile TOC button visible in footer");
    mob.press("id:file-preview-mobile-toc-toggle")
        .expect("open mobile TOC drawer");
    mob.wait_for("id:file-preview-word-toc")
        .expect("mobile TOC drawer opens");
    assert_mobile_in_bounds(&mob, "docx-toc");
    mob.press("id:file-preview-toc-item-1")
        .expect("tap TOC heading on mobile");
    mob.wait_for("Verification Checklist")
        .expect("heading visible after mobile TOC tap");
    assert!(
        mob.screen()
            .layout("id:file-preview-word-toc")
            .unwrap()
            .is_none(),
        "tapping mobile TOC heading should auto-close TOC drawer"
    );
    mob.press("id:file-preview-close")
        .expect("close mobile docx");

    // Mobile PPTX slide stepping
    mob.press("id:aud-pptx").expect("mobile open pptx");
    mob.wait_for("Parent Meeting Deck").expect("mobile slide 1");
    mob.press("id:file-preview-slide-next")
        .expect("mobile step to slide 2");
    mob.wait_for("Key Metrics Overview")
        .expect("mobile slide 2 visible");
    assert_mobile_in_bounds(&mob, "pptx");
    mob.press("id:file-preview-close")
        .expect("close mobile pptx");

    // Mobile PDF page stepping
    mob.press("id:aud-pdf").expect("mobile open pdf");
    mob.wait_for("id:file-preview-pdf").expect("mobile pdf");
    mob.press("id:file-preview-pdf-next")
        .expect("mobile step pdf page 2");
    mob.wait_for("2 / 2").expect("mobile pdf page 2");
    assert_mobile_in_bounds(&mob, "pdf");
    mob.press("id:file-preview-close")
        .expect("close mobile pdf");

    // Mobile ZIP list -> sub-preview -> Back button
    mob.press("id:aud-zip-xlsx").expect("mobile open zip");
    mob.wait_for("id:file-preview-archive-entry-0")
        .expect("mobile zip shows list first");
    mob.press("id:file-preview-archive-entry-0")
        .expect("mobile tap zip entry");
    mob.wait_for("id:file-preview-archive-back")
        .expect("mobile zip sub-preview shows back button");
    mob.wait_for("Inspect nested workbook.")
        .expect("mobile zip sub-preview renders README.md");
    assert_mobile_in_bounds(&mob, "zip-sub");
    mob.press("id:file-preview-archive-back")
        .expect("mobile tap back to zip list");
    mob.wait_for("id:file-preview-archive-entry-0")
        .expect("mobile returned to zip list");
    mob.press("id:file-preview-close")
        .expect("close mobile zip");

    // Mobile SVG Preview <-> Source toggle
    mob.press("id:aud-svg").expect("mobile open svg");
    mob.wait_for("id:file-preview-svg").expect("mobile svg");
    mob.press("id:file-preview-tab-source")
        .expect("mobile switch svg to source");
    mob.wait_for("id:file-preview-wrap-toggle")
        .expect("mobile svg source shows wrap toggle");
    assert_mobile_in_bounds(&mob, "svg");
    mob.press("id:file-preview-close")
        .expect("close mobile svg");
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Builds a valid uncompressed PKZIP archive with raw (non-UTF-8 GBK) filename bytes,
/// matching archives created by Windows Explorer / 7-Zip / WinRAR on Chinese locales.
fn build_raw_name_zip(raw_name: &[u8], data: &[u8]) -> Vec<u8> {
    let crc = crc32_ieee(data);
    let sz = data.len() as u32;
    let nlen = raw_name.len() as u16;
    let mut out = Vec::new();
    // Local file header
    out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0u16.to_le_bytes()); // flags (no UTF-8 bit 11)
    out.extend_from_slice(&0u16.to_le_bytes()); // method = store
    out.extend_from_slice(&0u16.to_le_bytes()); // mod time
    out.extend_from_slice(&0u16.to_le_bytes()); // mod date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&sz.to_le_bytes());
    out.extend_from_slice(&sz.to_le_bytes());
    out.extend_from_slice(&nlen.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // extra len
    out.extend_from_slice(raw_name);
    out.extend_from_slice(data);

    let cd_offset = out.len() as u32;
    // Central directory header
    out.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes()); // version made by
    out.extend_from_slice(&20u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0u16.to_le_bytes()); // flags
    out.extend_from_slice(&0u16.to_le_bytes()); // method
    out.extend_from_slice(&0u16.to_le_bytes()); // time
    out.extend_from_slice(&0u16.to_le_bytes()); // date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&sz.to_le_bytes());
    out.extend_from_slice(&sz.to_le_bytes());
    out.extend_from_slice(&nlen.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // extra
    out.extend_from_slice(&0u16.to_le_bytes()); // comment
    out.extend_from_slice(&0u16.to_le_bytes()); // disk start
    out.extend_from_slice(&0u16.to_le_bytes()); // internal attr
    out.extend_from_slice(&0u32.to_le_bytes()); // external attr
    out.extend_from_slice(&0u32.to_le_bytes()); // local header offset
    out.extend_from_slice(raw_name);
    let cd_size = out.len() as u32 - cd_offset;

    // End of central directory
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&1u16.to_le_bytes()); // entries on disk
    out.extend_from_slice(&1u16.to_le_bytes()); // total entries
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}

#[test]
fn round3_audit_parsers_gbk_zip_leading_blank_excel_docx_toggles_pptx_notes_rtf_and_jsonc() {
    // 1. Windows GBK Chinese filename inside ZIP is decoded and sub-previewed cleanly
    let zh_name = "\u{540D}\u{5355}.csv";
    let (gbk_name, _, had_err) = encoding_rs::GB18030.encode(zh_name);
    assert!(!had_err);
    let gbk_zip = build_raw_name_zip(&gbk_name, b"Student,Score\nAlice,100\n");
    let arch = decode_file_preview("win_cn.zip", "application/zip", gbk_zip)
        .expect("Windows GBK zip must decode");
    match arch {
        ParsedFilePreview::Archive(a) => {
            assert_eq!(a.entries.len(), 1);
            assert_eq!(a.entries[0].path, zh_name);
            let sub = parsers::decode_archive_subfile(Arc::clone(&a.raw_bytes), a.kind, zh_name)
                .expect("GBK-named CSV inside zip must decode");
            assert!(matches!(sub, ParsedFilePreview::Spreadsheet(_)));
        }
        other => panic!("expected Archive, got {other:?}"),
    }

    // 2. Leading blank row & leading blank column trimmed cleanly with accurate row numbers
    let padded_csv = b"\n,Term Banner,,\n,Student,Score,Award\n,Alice,99,Gold\n";
    let sp_doc = decode_file_preview("padded.csv", "text/csv", padded_csv.to_vec())
        .expect("padded csv must decode");
    match sp_doc {
        ParsedFilePreview::Spreadsheet(sp) => {
            let sh = &sp.sheets[0];
            assert_eq!(sh.title_banner.as_deref(), Some("Term Banner"));
            assert_eq!(sh.headers, vec!["Student", "Score", "Award"]);
            assert_eq!(sh.first_data_row_num, 4);
            assert_eq!(sh.rows.len(), 1);
            assert_eq!(sh.rows[0][0], "Alice");
            assert!(sh.numeric_cols[1]);
        }
        other => panic!("expected Spreadsheet, got {other:?}"),
    }

    // 3. Word DOCX: <w:b w:val="0"/> and <w:i w:val="false"/> are NOT bold/italic,
    //    and paragraph-level <w:outlineLvl w:val="0"/> is captured in TOC
    let docx_bytes = build_zip_bytes(&[(
        "word/document.xml",
        br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Outline Heading</w:t></w:r></w:p>
    <w:p>
      <w:r><w:rPr><w:b w:val="0"/><w:i w:val="false"/></w:rPr><w:t>Unstyled text</w:t></w:r>
      <w:r><w:rPr><w:b w:val="1"/><w:i/></w:rPr><w:t>Styled text</w:t></w:r>
    </w:p>
  </w:body>
</w:document>"#,
    )]);
    let docx = decode_file_preview(
        "wps.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        docx_bytes,
    )
    .expect("wps docx must decode");
    match docx {
        ParsedFilePreview::WordDoc(doc) => {
            assert_eq!(doc.toc.len(), 1);
            assert_eq!(doc.toc[0].title, "Outline Heading");
            let para = doc
                .blocks
                .iter()
                .find_map(|b| match b {
                    DocBlock::Paragraph { runs } => Some(runs),
                    _ => None,
                })
                .expect("paragraph exists");
            assert!(!para[0].bold && !para[0].italic);
            assert!(para[1].bold && para[1].italic);
        }
        other => panic!("expected WordDoc, got {other:?}"),
    }

    // 4. Chinese GBK hex-escaped RTF decodes without mojibake
    let rtf_gbk = br#"{\rtf1\ansi \'d6\'d0\'ce\'c4\par OK}"#;
    let rtf = decode_file_preview("cn.rtf", "application/rtf", rtf_gbk.to_vec())
        .expect("GBK rtf must decode");
    match rtf {
        ParsedFilePreview::WordDoc(doc) => {
            assert!(
                doc.plain_text.contains("\u{4E2D}\u{6587}"),
                "GBK RTF bytes must decode cleanly: {}",
                doc.plain_text
            );
        }
        other => panic!("expected WordDoc for RTF, got {other:?}"),
    }

    // 5. PPTX notesSlide with ONLY sldNum placeholder yields empty speaker notes
    let pptx_empty_notes = build_zip_bytes(&[
        (
            "ppt/_rels/presentation.xml.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>"#,
        ),
        (
            "ppt/presentation.xml",
            br#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#,
        ),
        (
            "ppt/slides/slide1.xml",
            br#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Clean Slide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#,
        ),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/></Relationships>"#,
        ),
        (
            "ppt/notesSlides/notesSlide1.xml",
            br#"<p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:nvPr><p:ph type="sldNum"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>1</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#,
        ),
    ]);
    let deck = decode_file_preview("clean.pptx", "", pptx_empty_notes)
        .expect("pptx with sldNum-only notes must decode");
    match deck {
        ParsedFilePreview::SlideDeck(d) => {
            assert!(
                d.slides[0].notes.is_empty(),
                "sldNum placeholder must not leak into speaker notes: {:?}",
                d.slides[0].notes
            );
        }
        other => panic!("expected SlideDeck, got {other:?}"),
    }

    // 6. JSONC with line comments, block comments, URLs, and trailing commas parses cleanly
    let jsonc_src = br#"{
  // App settings
  "endpoint": "https://oarchat.com/api", /* inline comment */
  "features": [
    "preview",
  ],
}"#;
    let jsonc =
        decode_file_preview("settings.jsonc", "", jsonc_src.to_vec()).expect("jsonc must decode");
    match jsonc {
        ParsedFilePreview::Structured(sd) => {
            assert!(
                sd.valid,
                "JSONC with comments & trailing commas must be valid"
            );
            assert_eq!(sd.format_label, "JSONC");
            let StructuredValue::Object(root_map) = &sd.root.value else {
                panic!("expected root object");
            };
            let ep = root_map
                .iter()
                .find(|n| n.key == "endpoint")
                .expect("endpoint key");
            assert_eq!(
                ep.value,
                StructuredValue::String("https://oarchat.com/api".into())
            );
        }
        other => panic!("expected Structured for JSONC, got {other:?}"),
    }
}

#[nsh_core::prelude::component]
fn Round3UiRegressionFixture() -> impl nsh_core::prelude::IntoElement {
    use crate::state::{ActiveOverlay, ClientStore};
    use nsh_core::prelude::*;
    use oarchat_ui::{ViewportProfile, WindowChromeInsets};
    use uuid::Uuid;

    let pdf_bytes = build_fixture_pdf_bytes();
    let zip_with_pdf = Arc::new(
        decode_file_preview(
            "docs_pack.zip",
            "application/zip",
            build_zip_bytes(&[("spec.pdf", &pdf_bytes)]),
        )
        .expect("zip with nested pdf"),
    );

    let store = ClientStore::init_with_fixture(Some("chat_light"));
    store.viewport.set(ViewportProfile {
        width: 1280.0,
        is_touch: false,
        text_scale: 1.0,
        reduce_motion: true,
        chrome: WindowChromeInsets::macos_windowed(69.0),
    });

    let f_zip = Uuid::from_u128(301);
    let f_err = Uuid::from_u128(302);

    view()
        .w_full()
        .h_full()
        .flex_col()
        .child(
            view()
                .flex_row()
                .gap(px(4.0))
                .child(
                    view()
                        .test_id("r3-zip-pdf")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store
                                .file_preview_parsed
                                .set(Some((f_zip, Arc::clone(&zip_with_pdf))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f_zip),
                                name: "docs_pack.zip".into(),
                                mime: "application/zip".into(),
                                size_bytes: 2048,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("zp")),
                )
                .child(
                    view()
                        .test_id("r3-fetch-err")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_error.set(Some((
                                f_err,
                                FilePreviewDecodeError::FetchFailed,
                            )));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f_err),
                                name: "report.xlsx".into(),
                                mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".into(),
                                size_bytes: 9400,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("fe")),
                ),
        )
        .child(crate::panels::active_overlay_layer(store))
}

#[test]
fn round3_ui_nested_pdf_inside_zip_and_fetch_failed_retry_cta() {
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    let mut cfg = EngineConfig::new(windowed_root::<Round3UiRegressionFixture>());
    cfg.environment.os = nsh_core::platform::Os::MacOs;
    cfg.viewport = Size::new(Points(1280.0), Points(800.0));
    let mut app = Headless::start(cfg).expect("start Round3UiRegressionFixture");
    app.wait_for("id:r3-zip-pdf").expect("mounted");

    // 1. Nested 2-page PDF inside ZIP renders natively + flips pages via inline sub-toolbar
    app.press("id:r3-zip-pdf").expect("open zip containing pdf");
    app.wait_for("id:file-preview-pdf")
        .expect("nested PDF inside ZIP must render with native PDF viewer");
    app.wait_for("id:file-preview-sub-pdf-next")
        .expect("nested PDF sub-toolbar page button visible");
    app.press("id:file-preview-sub-pdf-next")
        .expect("flip nested PDF to page 2");
    app.wait_for("2 / 2")
        .expect("nested PDF advances to page 2");
    app.press("id:file-preview-close").expect("close zip pdf");

    // 2. FetchFailed shows clear retry CTA (single Primary button) instead of unsupported message
    app.press("id:r3-fetch-err")
        .expect("open fetch-failed xlsx");
    app.wait_for("id:file-preview-info-card")
        .expect("fallback card renders");
    app.wait_for("id:file-preview-retry-cta")
        .expect("FetchFailed must present Retry primary CTA");
    app.press("id:file-preview-close")
        .expect("close fetch-failed xlsx");
}

#[nsh_core::prelude::component]
fn Round4ScrollAndTocFixture() -> impl nsh_core::prelude::IntoElement {
    use crate::state::{ActiveOverlay, ClientStore};
    use nsh_core::prelude::*;
    use oarchat_ui::{ViewportProfile, WindowChromeInsets};
    use uuid::Uuid;

    // Tall 2-section Word doc where Section 2 starts well below the initial 740px modal fold
    let mut body_xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    );
    body_xml.push_str(
        r#"<w:p><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Chapter One Intro</w:t></w:r></w:p>"#,
    );
    for i in 1..=32 {
        body_xml.push_str(&format!(
            r#"<w:p><w:r><w:t>Filler paragraph line {i} verifying smooth TOC heading scroll into view without resetting scroll position.</w:t></w:r></w:p>"#
        ));
    }
    body_xml.push_str(
        r#"<w:p><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Chapter Two Target</w:t></w:r></w:p>"#,
    );
    body_xml.push_str(
        r#"<w:p><w:r><w:t>Closing paragraph beneath Chapter Two Target.</w:t></w:r></w:p></w:body></w:document>"#,
    );
    let tall_docx = Arc::new(
        decode_file_preview(
            "long_spec.docx",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            build_zip_bytes(&[("word/document.xml", body_xml.as_bytes())]),
        )
        .expect("tall docx"),
    );

    let store = ClientStore::init_with_fixture(Some("chat_light"));
    store.viewport.set(ViewportProfile {
        width: 1280.0,
        is_touch: false,
        text_scale: 1.0,
        reduce_motion: true,
        chrome: WindowChromeInsets::macos_windowed(69.0),
    });

    let f_doc = Uuid::from_u128(401);
    let f_json = Uuid::from_u128(402);

    view()
        .w_full()
        .h_full()
        .flex_col()
        .child(
            view()
                .flex_row()
                .gap(px(4.0))
                .child(
                    view()
                        .test_id("r4-tall-docx")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store
                                .file_preview_parsed
                                .set(Some((f_doc, Arc::clone(&tall_docx))));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f_doc),
                                name: "long_spec.docx".into(),
                                mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
                                size_bytes: 16384,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("td")),
                )
                .child(
                    view()
                        .test_id("r4-nested-json")
                        .on_press(move |_: &()| {
                            let _ = store.begin_file_preview_request();
                            store.file_preview_content.set(Some((
                                f_json,
                                r#"{"nested":{"leaf_value":"visible-token"}}"#.into(),
                            )));
                            store.overlay.set(Some(ActiveOverlay::FilePreview {
                                file_id: Some(f_json),
                                name: "nested.json".into(),
                                mime: "application/json".into(),
                                size_bytes: 64,
                                snippet: String::new(),
                                origin: None,
                            }));
                        })
                        .child(text("nj")),
                ),
        )
        .child(crate::panels::active_overlay_layer(store))
}

#[test]
fn round4_word_toc_reveals_below_fold_heading_and_json_tree_toggles_persistently() {
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    let mut cfg = EngineConfig::new(windowed_root::<Round4ScrollAndTocFixture>());
    cfg.environment.os = nsh_core::platform::Os::MacOs;
    cfg.viewport = Size::new(Points(1280.0), Points(800.0));
    let mut app = Headless::start(cfg).expect("start Round4ScrollAndTocFixture");
    app.wait_for("id:r4-tall-docx").expect("mounted");

    // 1. Word TOC click actually scrolls Chapter Two Target from below fold into visible viewport!
    app.press("id:r4-tall-docx").expect("open tall docx");
    app.wait_for("id:file-preview-toc-item-1")
        .expect("TOC item 1 visible");
    let before_y = app
        .screen()
        .layout("id:file-preview-doc-heading-33")
        .unwrap()
        .expect("heading 33 layout")
        .bounds
        .origin
        .y
        .0;
    assert!(
        before_y > 740.0,
        "Chapter Two Target must start below initial modal fold, got y={before_y}"
    );
    app.press("id:file-preview-toc-item-1")
        .expect("click Chapter Two Target in TOC");
    let after_y = app
        .screen()
        .layout("id:file-preview-doc-heading-33")
        .unwrap()
        .expect("heading 33 layout after reveal")
        .bounds
        .origin
        .y
        .0;
    assert!(
        after_y < before_y - 200.0 && after_y < 700.0,
        "clicking Word TOC item must scroll heading into visible viewport (before={before_y}, after={after_y})"
    );
    app.press("id:file-preview-close").expect("close tall docx");

    // 2. JSON tree collapse & re-expand works cleanly inside persistent scroll container
    app.press("id:r4-nested-json").expect("open nested json");
    app.wait_for("\"visible-token\"")
        .expect("leaf value initially expanded");
    app.press("id:file-preview-json-node-1")
        .expect("collapse nested object");
    assert!(
        !app.screen().texts().contains(&"\"visible-token\""),
        "collapsing nested object must hide leaf value"
    );
    app.press("id:file-preview-json-node-1")
        .expect("re-expand nested object");
    app.wait_for("\"visible-token\"")
        .expect("re-expanding nested object restores leaf value");
    app.press("id:file-preview-close")
        .expect("close nested json");
}

#[test]
fn file_preview_hardening_sparse_xlsx_svg_use_bomb_pdf_flate_and_cjk_utf8_truncation() {
    // 1. UTF-8 multi-byte CJK text sliced at 4096 bytes (4096 % 3 == 1, cutting a 3-byte char)
    // must decode cleanly as UTF-8 instead of falling back to GB18030 mojibake.
    let cjk_phrase = "\u{8FD9}\u{662F}\u{4E00}\u{6BB5}\u{7528}\u{4E8E}\u{6D4B}\u{8BD5}\u{4E2D}\u{6587}\u{957F}\u{6D88}\u{606F}\u{4EE3}\u{7801}\u{7247}\u{6BB5}\u{9644}\u{4EF6}\u{7684}\u{793A}\u{4F8B}\u{6587}\u{672C}\u{3002}";
    let chinese = cjk_phrase.repeat(200);
    let cut_4096 = &chinese.as_bytes()[..4096];
    let decoded_cjk = parsers::decode_text_smart(cut_4096);
    assert!(
        decoded_cjk.starts_with(cjk_phrase),
        "truncated UTF-8 Chinese text must not turn into GB18030 mojibake, got: {:?}",
        &decoded_cjk.chars().take(24).collect::<String>()
    );
    assert!(
        !decoded_cjk.contains('\u{FFFD}'),
        "truncated UTF-8 Chinese text must not emit trailing replacement char"
    );

    // 2. Sparse XLSX with A1 and CV1000000 (2 KB file) must NOT allocate 6.4 GB dense range.
    let sparse_sheet = br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Hello</t></is></c></row>
    <row r="1000000"><c r="CV1000000" t="inlineStr"><is><t>FarAway</t></is></c></row>
  </sheetData>
</worksheet>"#;
    let sparse_ct = br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#;
    let sparse_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;
    let sparse_wb_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;
    let sparse_wb = br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sparse" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
    let sparse_xlsx = build_zip_bytes(&[
        ("[Content_Types].xml", sparse_ct),
        ("_rels/.rels", sparse_rels),
        ("xl/_rels/workbook.xml.rels", sparse_wb_rels),
        ("xl/workbook.xml", sparse_wb),
        ("xl/worksheets/sheet1.xml", sparse_sheet),
    ]);
    let parsed_sparse = decode_file_preview(
        "sparse.xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        sparse_xlsx,
    )
    .expect("sparse xlsx must parse cleanly in bounded RAM");
    match parsed_sparse {
        ParsedFilePreview::Spreadsheet(sp) => {
            assert!(
                sp.truncated,
                "out-of-bounds cell CV1000000 must mark truncated"
            );
            assert_eq!(sp.sheets[0].headers, vec!["Hello"]);
        }
        other => panic!("expected Spreadsheet, got {other:?}"),
    }

    // 3. SVG exponential `<use>` DAG bomb (10^10 expansion) must be rejected immediately.
    let mut svg_bomb = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><defs>"#);
    svg_bomb.push_str(r#"<g id="g0"><rect width="1" height="1"/></g>"#);
    for lvl in 1..=10 {
        svg_bomb.push_str(&format!(r#"<g id="g{lvl}">"#));
        for _ in 0..10 {
            svg_bomb.push_str(&format!(r##"<use href="#g{}"/>"##, lvl - 1));
        }
        svg_bomb.push_str("</g>");
    }
    svg_bomb.push_str(r##"</defs><use href="#g10"/></svg>"##);
    let svg_res = decode_file_preview("bomb.svg", "image/svg+xml", svg_bomb.into_bytes());
    assert_eq!(
        svg_res.unwrap_err(),
        FilePreviewDecodeError::BombLimitExceeded,
        "SVG exponential <use> bomb must be rejected"
    );

    // 4. PDF `/FlateDecode` zlib bomb (30 MiB zeros compressed to ~30 KB) must be rejected.
    let mut zenc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    let zeros = vec![0u8; 26 * 1024 * 1024];
    zenc.write_all(&zeros).unwrap();
    let compressed = zenc.finish().unwrap();
    let mut bomb_pdf = Vec::new();
    bomb_pdf.extend_from_slice(b"%PDF-1.4\n1 0 obj\n<< /Filter /FlateDecode /Length ");
    bomb_pdf.extend_from_slice(compressed.len().to_string().as_bytes());
    bomb_pdf.extend_from_slice(b" >>\nstream\n");
    bomb_pdf.extend_from_slice(&compressed);
    bomb_pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
    let pdf_res = decode_file_preview("bomb.pdf", "application/pdf", bomb_pdf);
    assert_eq!(
        pdf_res.unwrap_err(),
        FilePreviewDecodeError::BombLimitExceeded,
        "PDF FlateDecode bomb must be rejected before hayro renders it"
    );

    // 5. PDF `/FlateDecode` bypass variants: hex-escaped `/F#6cateDecode`, >1024B padded dict,
    // and chained `[/FlateDecode /FlateDecode]` double compression must all be rejected.
    let padding = vec![b' '; 2048];
    let mut padded_escaped_pdf = Vec::new();
    padded_escaped_pdf.extend_from_slice(b"%PDF-1.4\n1 0 obj\n<< /Filter /F#6cateDecode ");
    padded_escaped_pdf.extend_from_slice(&padding);
    padded_escaped_pdf.extend_from_slice(b"/Length ");
    padded_escaped_pdf.extend_from_slice(compressed.len().to_string().as_bytes());
    padded_escaped_pdf.extend_from_slice(b" >>\nstream\n");
    padded_escaped_pdf.extend_from_slice(&compressed);
    padded_escaped_pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
    assert_eq!(
        decode_file_preview("padded_escaped.pdf", "application/pdf", padded_escaped_pdf)
            .unwrap_err(),
        FilePreviewDecodeError::BombLimitExceeded,
        "hex-escaped /F#6cateDecode with >1024B dict padding must be rejected"
    );

    let mut outer_enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    outer_enc.write_all(&compressed).unwrap();
    let double_compressed = outer_enc.finish().unwrap();
    let mut double_flate_pdf = Vec::new();
    double_flate_pdf
        .extend_from_slice(b"%PDF-1.4\n1 0 obj\n<< /Filter [/FlateDecode /FlateDecode] /Length ");
    double_flate_pdf.extend_from_slice(double_compressed.len().to_string().as_bytes());
    double_flate_pdf.extend_from_slice(b" >>\nstream\n");
    double_flate_pdf.extend_from_slice(&double_compressed);
    double_flate_pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
    assert_eq!(
        decode_file_preview("double_flate.pdf", "application/pdf", double_flate_pdf).unwrap_err(),
        FilePreviewDecodeError::BombLimitExceeded,
        "double-layered [/FlateDecode /FlateDecode] bomb must be rejected"
    );

    // 6. Prepended 4-byte junk before a ZIP bomb must NOT bypass `verify_zip_inflated_budget`.
    let bomb_zip = build_zip_bytes(&[("zeros.bin", &vec![0u8; 34 * 1024 * 1024])]);
    let mut prefixed_bomb = b"JUNK".to_vec();
    prefixed_bomb.extend_from_slice(&bomb_zip);
    assert_eq!(
        decode_file_preview(
            "prefixed_bomb.xlsx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            prefixed_bomb
        )
        .unwrap_err(),
        FilePreviewDecodeError::BombLimitExceeded,
        "prepended garbage before ZIP EOCD must not bypass inflated budget"
    );

    // 7. Hybrid ODS with >512B mimetype + corrupt `xl/workbook.xml` must stay on bounded ODS
    // path and NEVER fall back to `calamine::Ods` dense allocation.
    let mut long_mimetype = b"application/vnd.oasis.opendocument.spreadsheet".to_vec();
    long_mimetype.extend_from_slice(&vec![b' '; 600]);
    let ods_content = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body><office:spreadsheet>
    <table:table table:name="BoundedOds">
      <table:table-row>
        <table:table-cell><text:p>ColA</text:p></table:table-cell>
      </table:table-row>
      <table:table-row table:number-rows-repeated="1000000">
        <table:table-cell><text:p>Val</text:p></table:table-cell>
      </table:table-row>
    </table:table>
  </office:spreadsheet></office:body>
</office:document-content>"#;
    let hybrid_ods = build_zip_bytes(&[
        ("mimetype", &long_mimetype),
        ("xl/workbook.xml", b"corrupt-not-xml"),
        ("content.xml", ods_content),
    ]);
    let parsed_hybrid = decode_file_preview(
        "hybrid.ods",
        "application/vnd.oasis.opendocument.spreadsheet",
        hybrid_ods,
    )
    .expect("hybrid ODS must parse via bounded ODS parser");
    match parsed_hybrid {
        ParsedFilePreview::Spreadsheet(sp) => {
            assert_eq!(sp.format_badge, "ODS");
            assert!(
                sp.truncated,
                "1M repeated rows in ODS must be bounded and marked truncated"
            );
        }
        other => panic!("expected Spreadsheet(ODS), got {other:?}"),
    }
}
