//! The named styles of an ODT file, and its page layout.

use std::fmt::Write as _;

use super::body::run_props;
use super::{pt, NS, XML_HEAD};
use crate::model::{PageSetup, Running, RunningBit, RunningLine, Style};
use crate::xml::escape;

fn heading_style(n: u8) -> String {
    let size = match n {
        1 => 20,
        2 => 16,
        3 => 14,
        4 => 12,
        _ => 11,
    };
    let italic = if n == 6 {
        " fo:font-style=\"italic\""
    } else {
        ""
    };
    format!(
        "<style:style style:name=\"Heading_20_{n}\" style:display-name=\"Heading {n}\" \
         style:family=\"paragraph\" style:parent-style-name=\"Heading\" \
         style:next-style-name=\"Text_20_body\" style:default-outline-level=\"{n}\" \
         style:class=\"text\"><style:text-properties fo:font-size=\"{size}pt\" \
         fo:font-weight=\"bold\"{italic}/></style:style>"
    )
}

/// The `styles.xml` part: the named styles, the page layout and its master
/// page.
pub(super) fn styles_xml(page: &PageSetup, running: Option<&Running>) -> String {
    let mut out = format!(
        "{XML_HEAD}<office:document-styles {NS} office:version=\"1.3\">\
         <office:styles>\
         <style:default-style style:family=\"paragraph\">\
         <style:paragraph-properties fo:orphans=\"2\" fo:widows=\"2\" style:tab-stop-distance=\"36pt\"/>\
         <style:text-properties fo:font-family=\"Calibri\" style:font-family-generic=\"swiss\" \
         fo:font-size=\"11pt\"/></style:default-style>\
         <style:style style:name=\"Standard\" style:family=\"paragraph\" style:class=\"text\"/>\
         <style:style style:name=\"Text_20_body\" style:display-name=\"Text body\" \
         style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"text\">\
         <style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"8pt\" \
         fo:line-height=\"115%\"/></style:style>\
         <style:style style:name=\"List_20_Contents\" style:display-name=\"List Contents\" \
         style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"list\">\
         <style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"3pt\"/></style:style>\
         <style:style style:name=\"Heading\" style:family=\"paragraph\" \
         style:parent-style-name=\"Standard\" style:next-style-name=\"Text_20_body\" \
         style:class=\"text\"><style:paragraph-properties fo:margin-top=\"12pt\" \
         fo:margin-bottom=\"4pt\" fo:keep-with-next=\"always\"/></style:style>"
    );
    for n in 1..=6 {
        out.push_str(&heading_style(n));
    }
    out.push_str(
        "<style:style style:name=\"Quotations\" style:family=\"paragraph\" \
         style:parent-style-name=\"Standard\" style:class=\"html\">\
         <style:paragraph-properties fo:margin-left=\"28pt\" fo:margin-right=\"28pt\" \
         fo:margin-top=\"0pt\" fo:margin-bottom=\"8pt\" fo:border-left=\"1.5pt solid #bfbfbf\" \
         fo:padding-left=\"6pt\"/><style:text-properties fo:color=\"#404040\"/></style:style>\
         <style:style style:name=\"Preformatted_20_Text\" style:display-name=\"Preformatted Text\" \
         style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"html\">\
         <style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"8pt\" \
         fo:background-color=\"#f2f2f2\"/>\
         <style:text-properties fo:font-family=\"'Courier New'\" style:font-family-generic=\"modern\" \
         fo:font-size=\"10pt\"/></style:style>\
         <style:style style:name=\"Horizontal_20_Line\" style:display-name=\"Horizontal Line\" \
         style:family=\"paragraph\" style:parent-style-name=\"Standard\" \
         style:next-style-name=\"Text_20_body\" style:class=\"html\">\
         <style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"8pt\" \
         fo:border-bottom=\"0.75pt solid #808080\" fo:padding=\"0pt\"/>\
         <style:text-properties fo:font-size=\"2pt\"/></style:style>\
         <style:style style:name=\"Page_20_Break\" style:display-name=\"Page Break\" \
         style:family=\"paragraph\" style:parent-style-name=\"Standard\">\
         <style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"0pt\" \
         fo:break-after=\"page\"/><style:text-properties fo:font-size=\"2pt\"/></style:style>\
         <style:style style:name=\"Caption\" style:family=\"paragraph\" \
         style:parent-style-name=\"Standard\" style:class=\"extra\">\
         <style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"4pt\" \
         fo:keep-with-next=\"always\"/><style:text-properties fo:font-style=\"italic\" \
         fo:font-size=\"10pt\"/></style:style>\
         <style:style style:name=\"Table_20_Contents\" style:display-name=\"Table Contents\" \
         style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"extra\">\
         <style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"0pt\"/></style:style>\
         <style:style style:name=\"Footnote\" style:family=\"paragraph\" \
         style:parent-style-name=\"Standard\" style:class=\"extra\">\
         <style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"0pt\"/>\
         <style:text-properties fo:font-size=\"10pt\"/></style:style>\
         <style:style style:name=\"Internet_20_link\" style:display-name=\"Internet link\" \
         style:family=\"text\"><style:text-properties fo:color=\"#0563c1\" \
         style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" \
         style:text-underline-color=\"font-color\"/></style:style>\
         <style:style style:name=\"Visited_20_Internet_20_Link\" \
         style:display-name=\"Visited Internet Link\" style:family=\"text\">\
         <style:text-properties fo:color=\"#954f72\" style:text-underline-style=\"solid\" \
         style:text-underline-width=\"auto\" style:text-underline-color=\"font-color\"/>\
         </style:style></office:styles>",
    );
    let orientation = if page.width_pt > page.height_pt {
        "landscape"
    } else {
        "portrait"
    };
    let [top, right, bottom, left] = page.margins_pt;
    // A header sits in the page's top margin: the margin is as far down as
    // the header starts, and the header is as high as the rest of it, so the
    // text starts where it did. A footer likewise at the bottom.
    let header = running.filter(|r| !r.header.is_empty());
    let footer = running.filter(|r| !r.footer.is_empty());
    let (mut margin_top, mut margin_bottom) = (top, bottom);
    let mut areas = String::new();
    if let Some(r) = header {
        margin_top = r.header_pt.clamp(0.0, top);
        let _ = write!(
            areas,
            "<style:header-style><style:header-footer-properties fo:min-height=\"{}\" \
             fo:margin-bottom=\"0pt\" style:dynamic-spacing=\"false\"/></style:header-style>",
            pt((top - margin_top).max(1.0))
        );
    }
    if let Some(r) = footer {
        margin_bottom = r.footer_pt.clamp(0.0, bottom);
        let _ = write!(
            areas,
            "<style:footer-style><style:header-footer-properties fo:min-height=\"{}\" \
             fo:margin-top=\"0pt\" style:dynamic-spacing=\"false\"/></style:footer-style>",
            pt((bottom - margin_bottom).max(1.0))
        );
    }
    // The lines' styles: tab stops at the middle and the right of the text,
    // and each line's look.
    let width = (page.width_pt - left - right).max(36.0);
    let first_number = running.map_or(1, |r| r.first_number);
    let mut line_styles = String::new();
    let mut master = String::new();
    let mut n = 0;
    let mut lines_xml = |lines: &[RunningLine], master: &mut String| {
        for line in lines {
            n += 1;
            let mut props = line.look.as_ref().map(run_props).unwrap_or_default();
            if line.style.contains(Style::BOLD) {
                props.push_str(" fo:font-weight=\"bold\"");
            }
            if line.style.contains(Style::ITALIC) {
                props.push_str(" fo:font-style=\"italic\"");
            }
            let _ = write!(
                line_styles,
                "<style:style style:name=\"MT{n}\" style:family=\"text\"><style:text-properties{props}/></style:style>"
            );
            let _ = write!(
                master,
                "<text:p text:style-name=\"MP1\"><text:span text:style-name=\"MT{n}\">"
            );
            let bits = |bits: &[RunningBit], master: &mut String| {
                for b in bits {
                    match b {
                        RunningBit::Text(t) => master.push_str(&escape(t)),
                        RunningBit::PageNumber => {
                            let adjust = i64::from(first_number) - 1;
                            if adjust == 0 {
                                master.push_str(
                                    "<text:page-number text:select-page=\"current\">1</text:page-number>",
                                );
                            } else {
                                let _ = write!(
                                    master,
                                    "<text:page-number text:select-page=\"current\" \
                                     text:page-adjust=\"{adjust}\">1</text:page-number>"
                                );
                            }
                        }
                    }
                }
            };
            bits(&line.left, master);
            if !line.center.is_empty() || !line.right.is_empty() {
                master.push_str("<text:tab/>");
                bits(&line.center, master);
            }
            if !line.right.is_empty() {
                master.push_str("<text:tab/>");
                bits(&line.right, master);
            }
            master.push_str("</text:span></text:p>");
        }
    };
    if let Some(r) = header {
        master.push_str("<style:header>");
        lines_xml(&r.header, &mut master);
        master.push_str("</style:header>");
        if r.first_page_plain {
            master.push_str("<style:header-first><text:p/></style:header-first>");
        }
    }
    if let Some(r) = footer {
        master.push_str("<style:footer>");
        lines_xml(&r.footer, &mut master);
        master.push_str("</style:footer>");
        if r.first_page_plain {
            master.push_str("<style:footer-first><text:p/></style:footer-first>");
        }
    }
    if !master.is_empty() {
        let _ = write!(
            line_styles,
            "<style:style style:name=\"MP1\" style:family=\"paragraph\" style:parent-style-name=\"Standard\">\
             <style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"0pt\"><style:tab-stops>\
             <style:tab-stop style:position=\"{}\" style:type=\"center\"/>\
             <style:tab-stop style:position=\"{}\" style:type=\"right\"/></style:tab-stops>\
             </style:paragraph-properties></style:style>",
            pt(width / 2.0),
            pt(width)
        );
    }
    let _ = write!(
        out,
        "<office:automatic-styles><style:page-layout style:name=\"pm1\">\
         <style:page-layout-properties fo:page-width=\"{}\" fo:page-height=\"{}\" \
         style:print-orientation=\"{orientation}\" fo:margin-top=\"{}\" fo:margin-right=\"{}\" \
         fo:margin-bottom=\"{}\" fo:margin-left=\"{}\"/>{areas}</style:page-layout>{line_styles}</office:automatic-styles>\
         <office:master-styles><style:master-page style:name=\"Standard\" \
         style:page-layout-name=\"pm1\"",
        pt(page.width_pt),
        pt(page.height_pt),
        pt(margin_top),
        pt(right),
        pt(margin_bottom),
        pt(left),
    );
    if master.is_empty() {
        out.push_str("/>");
    } else {
        let _ = write!(out, ">{master}</style:master-page>");
    }
    out.push_str("</office:master-styles></office:document-styles>");
    out
}
