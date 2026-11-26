//! Names and small readers for WordprocessingML elements.

use roxmltree::Node;

use crate::model::Align;

pub(super) const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub(super) const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(super) const WP: &str =
    "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub(super) const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub(super) const V: &str = "urn:schemas-microsoft-com:vml";
pub(super) const O: &str = "urn:schemas-microsoft-com:office:office";
pub(super) const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

pub(super) fn is(n: Node<'_, '_>, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(W)
}

pub(super) fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(*c, name))
}

pub(super) fn attr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attribute((W, name)).or_else(|| n.attribute(name))
}

/// The value of a `w:val` that switches a property on or off.
pub(super) fn switch(n: Node<'_, '_>) -> bool {
    !matches!(attr(n, "val"), Some("0" | "false" | "off" | "none"))
}

pub(super) fn num_attr(n: Node<'_, '_>, name: &str) -> Option<i64> {
    attr(n, name).and_then(|v| v.trim().parse().ok())
}

pub(super) fn align_of(value: &str) -> Align {
    match value {
        "center" => Align::Center,
        "right" | "end" => Align::Right,
        "both" | "distribute" | "justify" => Align::Justify,
        _ => Align::Left,
    }
}

pub(super) fn is_mono_font(n: Node<'_, '_>) -> bool {
    ["ascii", "hAnsi"].iter().any(|name| {
        attr(n, name).is_some_and(|f| {
            matches!(
                f.to_ascii_lowercase().as_str(),
                "consolas"
                    | "courier new"
                    | "courier"
                    | "lucida console"
                    | "cascadia code"
                    | "cascadia mono"
                    | "source code pro"
                    | "menlo"
                    | "monaco"
                    | "dejavu sans mono"
                    | "liberation mono"
            )
        })
    })
}
