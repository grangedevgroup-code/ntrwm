//! Empty documents for word processors, spreadsheets and presentations.

use super::zip::Archive;

const HEADER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const FORMAT: &str = "application/vnd.openxmlformats-officedocument";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const SLIDES: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";

/// Lists the kind of every part, given as the part name and the end of its type.
fn content_types(parts: &[(&str, &str)]) -> String {
    let parts: String = parts
        .iter()
        .map(|(name, kind)| format!("<Override PartName=\"/{name}\" ContentType=\"{FORMAT}.{kind}+xml\"/>"))
        .collect();
    format!(
        "{HEADER}<Types xmlns=\"{PACKAGE}/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>{parts}</Types>"
    )
}

/// Lists what a part uses, given as the kind and the file. The names are rId1, rId2 and so on.
fn relationships(targets: &[(&str, &str)]) -> String {
    let targets: String = targets
        .iter()
        .enumerate()
        .map(|(index, (kind, target))| {
            let number = index + 1;
            format!("<Relationship Id=\"rId{number}\" Type=\"{OFFICE}/{kind}\" Target=\"{target}\"/>")
        })
        .collect();
    format!("{HEADER}<Relationships xmlns=\"{PACKAGE}/relationships\">{targets}</Relationships>")
}

pub fn word_document() -> Vec<u8> {
    let document = format!(
        "{HEADER}<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
         <w:body><w:p/><w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/>\
         <w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/>\
         </w:sectPr></w:body></w:document>"
    );
    Archive::default()
        .add(
            "[Content_Types].xml",
            &content_types(&[("word/document.xml", "wordprocessingml.document.main")]),
        )
        .add("_rels/.rels", &relationships(&[("officeDocument", "word/document.xml")]))
        .add("word/document.xml", &document)
        .finish()
}

pub fn excel_worksheet() -> Vec<u8> {
    const SHEETS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let types = content_types(&[
        ("xl/workbook.xml", "spreadsheetml.sheet.main"),
        ("xl/worksheets/sheet1.xml", "spreadsheetml.worksheet"),
    ]);
    let workbook = format!(
        "{HEADER}<workbook xmlns=\"{SHEETS}\" xmlns:r=\"{OFFICE}\">\
         <sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
    );
    Archive::default()
        .add("[Content_Types].xml", &types)
        .add("_rels/.rels", &relationships(&[("officeDocument", "xl/workbook.xml")]))
        .add("xl/workbook.xml", &workbook)
        .add(
            "xl/_rels/workbook.xml.rels",
            &relationships(&[("worksheet", "worksheets/sheet1.xml")]),
        )
        .add(
            "xl/worksheets/sheet1.xml",
            &format!("{HEADER}<worksheet xmlns=\"{SHEETS}\"><sheetData/></worksheet>"),
        )
        .finish()
}

/// Returns the colors, fonts and effects every presentation needs.
fn theme() -> String {
    const COLORS: [(&str, &str); 12] = [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "44546A"),
        ("lt2", "E7E6E6"),
        ("accent1", "4472C4"),
        ("accent2", "ED7D31"),
        ("accent3", "A5A5A5"),
        ("accent4", "FFC000"),
        ("accent5", "5B9BD5"),
        ("accent6", "70AD47"),
        ("hlink", "0563C1"),
        ("folHlink", "954F72"),
    ];
    let colors: String = COLORS
        .iter()
        .map(|(name, color)| format!("<a:{name}><a:srgbClr val=\"{color}\"/></a:{name}>"))
        .collect();
    let font = "<a:latin typeface=\"Liberation Sans\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/>";
    let fill = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>";
    let line = format!("<a:ln w=\"9525\">{fill}</a:ln>");
    let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    format!(
        "{HEADER}<a:theme xmlns:a=\"{DRAWING}\" name=\"Plain\"><a:themeElements>\
         <a:clrScheme name=\"Plain\">{colors}</a:clrScheme>\
         <a:fontScheme name=\"Plain\"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme>\
         <a:fmtScheme name=\"Plain\"><a:fillStyleLst>{}</a:fillStyleLst><a:lnStyleLst>{}</a:lnStyleLst>\
         <a:effectStyleLst>{}</a:effectStyleLst><a:bgFillStyleLst>{}</a:bgFillStyleLst></a:fmtScheme>\
         </a:themeElements></a:theme>",
        fill.repeat(3),
        line.repeat(3),
        effect.repeat(3),
        fill.repeat(3),
    )
}

pub fn powerpoint_presentation() -> Vec<u8> {
    let names = format!("xmlns:a=\"{DRAWING}\" xmlns:r=\"{OFFICE}\" xmlns:p=\"{SLIDES}\"");
    let empty_tree = "<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
                      <p:grpSpPr/></p:spTree></p:cSld>";
    let color_map = "<p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" \
                     accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>";
    let same_colors = "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>";
    let types = content_types(&[
        ("ppt/presentation.xml", "presentationml.presentation.main"),
        ("ppt/slideMasters/slideMaster1.xml", "presentationml.slideMaster"),
        ("ppt/slideLayouts/slideLayout1.xml", "presentationml.slideLayout"),
        ("ppt/slides/slide1.xml", "presentationml.slide"),
        ("ppt/theme/theme1.xml", "theme"),
    ]);
    let presentation = format!(
        "{HEADER}<p:presentation {names}><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>\
         <p:sldIdLst><p:sldId id=\"256\" r:id=\"rId2\"/></p:sldIdLst>\
         <p:sldSz cx=\"12192000\" cy=\"6858000\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>"
    );
    let master = format!(
        "{HEADER}<p:sldMaster {names}>{empty_tree}{color_map}\
         <p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst></p:sldMaster>"
    );
    Archive::default()
        .add("[Content_Types].xml", &types)
        .add("_rels/.rels", &relationships(&[("officeDocument", "ppt/presentation.xml")]))
        .add("ppt/presentation.xml", &presentation)
        .add(
            "ppt/_rels/presentation.xml.rels",
            &relationships(&[
                ("slideMaster", "slideMasters/slideMaster1.xml"),
                ("slide", "slides/slide1.xml"),
                ("theme", "theme/theme1.xml"),
            ]),
        )
        .add("ppt/slideMasters/slideMaster1.xml", &master)
        .add(
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            &relationships(&[
                ("slideLayout", "../slideLayouts/slideLayout1.xml"),
                ("theme", "../theme/theme1.xml"),
            ]),
        )
        .add(
            "ppt/slideLayouts/slideLayout1.xml",
            &format!("{HEADER}<p:sldLayout {names} type=\"blank\">{empty_tree}{same_colors}</p:sldLayout>"),
        )
        .add(
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            &relationships(&[("slideMaster", "../slideMasters/slideMaster1.xml")]),
        )
        .add(
            "ppt/slides/slide1.xml",
            &format!("{HEADER}<p:sld {names}>{empty_tree}{same_colors}</p:sld>"),
        )
        .add(
            "ppt/slides/_rels/slide1.xml.rels",
            &relationships(&[("slideLayout", "../slideLayouts/slideLayout1.xml")]),
        )
        .add("ppt/theme/theme1.xml", &theme())
        .finish()
}

/// Returns a document in the format of LibreOffice, with the given body.
fn open_document(kind: &str, styles: &str, body: &str) -> Vec<u8> {
    const NAMES: &str = "urn:oasis:names:tc:opendocument:xmlns";
    let media_type = format!("application/vnd.oasis.opendocument.{kind}");
    let names = ["office", "text", "table", "style", "manifest"]
        .map(|name| format!("xmlns:{name}=\"{NAMES}:{name}:1.0\""))
        .join(" ");
    let names = format!("{names} xmlns:draw=\"{NAMES}:drawing:1.0\" xmlns:fo=\"{NAMES}:xsl-fo-compatible:1.0\"");
    let content = format!(
        "{HEADER}<office:document-content {names} office:version=\"1.3\">\
         <office:body>{body}</office:body></office:document-content>"
    );
    let manifest = format!(
        "{HEADER}<manifest:manifest {names} manifest:version=\"1.3\">\
         <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{media_type}\"/>\
         <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>\
         <manifest:file-entry manifest:full-path=\"styles.xml\" manifest:media-type=\"text/xml\"/></manifest:manifest>"
    );
    let styles = format!("{HEADER}<office:document-styles {names} office:version=\"1.3\">{styles}</office:document-styles>");
    Archive::default()
        .add("mimetype", &media_type)
        .add("META-INF/manifest.xml", &manifest)
        .add("content.xml", &content)
        .add("styles.xml", &styles)
        .finish()
}

/// Returns the styles of pages with a fixed size that are drawn on.
fn page_styles(width: &str, height: &str) -> String {
    format!(
        "<office:automatic-styles><style:page-layout style:name=\"Page\"><style:page-layout-properties \
         fo:page-width=\"{width}\" fo:page-height=\"{height}\" fo:margin=\"0in\"/></style:page-layout></office:automatic-styles>\
         <office:master-styles><style:master-page style:name=\"Default\" style:page-layout-name=\"Page\"/></office:master-styles>"
    )
}

const EMPTY_PAGE: &str = "<draw:page draw:name=\"Page 1\" draw:master-page-name=\"Default\"/>";

pub fn open_text() -> Vec<u8> {
    open_document("text", "", "<office:text><text:p/></office:text>")
}

pub fn open_spreadsheet() -> Vec<u8> {
    let table = "<table:table table:name=\"Sheet1\"><table:table-column/>\
                 <table:table-row><table:table-cell/></table:table-row></table:table>";
    open_document("spreadsheet", "", &format!("<office:spreadsheet>{table}</office:spreadsheet>"))
}

pub fn open_presentation() -> Vec<u8> {
    let body = format!("<office:presentation>{EMPTY_PAGE}</office:presentation>");
    open_document("presentation", &page_styles("13.333in", "7.5in"), &body)
}

pub fn open_drawing() -> Vec<u8> {
    let body = format!("<office:drawing>{EMPTY_PAGE}</office:drawing>");
    open_document("graphics", &page_styles("8.5in", "11in"), &body)
}
