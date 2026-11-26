//! Namespaces and small readers for OpenDocument elements. Elements are
//! matched by namespace, never by prefix.

use roxmltree::Node;

pub(super) const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
pub(super) const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
pub(super) const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
pub(super) const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
pub(super) const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
pub(super) const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
pub(super) const SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
pub(super) const META: &str = "urn:oasis:names:tc:opendocument:xmlns:meta:1.0";
pub(super) const MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
pub(super) const XLINK: &str = "http://www.w3.org/1999/xlink";
pub(super) const DC: &str = "http://purl.org/dc/elements/1.1/";
pub(super) const XML: &str = "http://www.w3.org/XML/1998/namespace";

pub(super) fn is(n: Node<'_, '_>, ns: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(ns)
}

pub(super) fn child<'a, 'i>(n: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(*c, ns, name))
}

pub(super) fn attr<'a>(n: Node<'a, '_>, ns: &str, name: &str) -> Option<&'a str> {
    n.attribute((ns, name))
}

/// A length such as `2.5cm` or `72pt`, in points. Negative values, values
/// with another unit and values that are not finite give `None`.
pub(super) fn length_pt(value: &str) -> Option<f32> {
    let value = value.trim();
    let split = value
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+'))
        .unwrap_or(value.len());
    let unit = value[split..].trim();
    if unit == "pt" {
        // Parsed as f32 directly, so a value written by Kiln reads back exactly.
        return value[..split]
            .parse::<f32>()
            .ok()
            .filter(|v| *v >= 0.0 && v.is_finite());
    }
    let n: f64 = value[..split].parse().ok()?;
    let pt = match unit {
        "in" => n * 72.0,
        "cm" => n * 72.0 / 2.54,
        "mm" => n * 72.0 / 25.4,
        "pc" => n * 12.0,
        "px" => n * 0.75,
        _ => return None,
    };
    (pt >= 0.0 && pt.is_finite()).then_some(pt as f32)
}

/// The text of an element's direct text children, trimmed.
pub(super) fn own_text(n: Node<'_, '_>) -> String {
    n.children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .collect::<String>()
        .trim()
        .to_string()
}
