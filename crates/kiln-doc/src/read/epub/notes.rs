//! Notes and links that leave the chapter. A book may keep its notes in a
//! file of their own; the HTML reader asks here for the note that a link
//! names, and for the in-page anchor that a link to another chapter becomes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use scraper::{ElementRef, Html};

use super::package::resolve;
use crate::limits::MAX_HTML_ELEMENTS;
use crate::read::html::{decode_html, limit_depth};
use crate::zipped::Archive;

/// The notes of the files that links have pointed at, found on demand.
pub(super) struct Notes<'a, 'z> {
    zip: &'a RefCell<Archive<'z>>,
    names: &'a HashSet<String>,
    maps: RefCell<HashMap<String, HashMap<String, Rc<str>>>>,
    /// The notes (file and fragment) that a link has taken. A note is read
    /// into the book once, however many links name it.
    taken: RefCell<HashSet<(String, String)>>,
}

fn tokens_have(value: Option<&str>, wanted: &[&str]) -> bool {
    value.is_some_and(|v| v.split_whitespace().any(|t| wanted.contains(&t)))
}

/// Whether the element is a container of notes.
fn is_notes_box(el: &scraper::node::Element) -> bool {
    el.classes().any(|c| c == "footnotes" || c == "endnotes")
        || tokens_have(el.attr("role"), &["doc-endnotes", "doc-footnotes"])
        || tokens_have(el.attr("epub:type"), &["footnotes", "endnotes"])
}

/// The notes of one page: each element that is a note and has an `id`, with
/// its inner HTML.
fn collect(text: &str) -> HashMap<String, Rc<str>> {
    let mut map = HashMap::new();
    if !text.contains("note") {
        return map;
    }
    let Ok(text) = limit_depth(text, MAX_HTML_ELEMENTS) else {
        return map;
    };
    let html = Html::parse_document(&text);
    // A note inside a note is part of the outer one's text.
    let mut found: HashSet<ego_tree::NodeId> = HashSet::new();
    for node in html.tree.nodes() {
        let Some(el) = node.value().as_element() else {
            continue;
        };
        if !found.is_empty() && node.ancestors().any(|a| found.contains(&a.id())) {
            continue;
        }
        let Some(id) = el.attr("id").filter(|i| !i.is_empty()) else {
            continue;
        };
        let marked = tokens_have(el.attr("epub:type"), &["footnote", "endnote", "rearnote"])
            || tokens_have(el.attr("role"), &["doc-footnote", "doc-endnote"]);
        let in_box = el.name() == "li"
            && node
                .ancestors()
                .take(8)
                .filter_map(|a| a.value().as_element())
                .any(is_notes_box);
        if marked || in_box {
            if let Some(e) = ElementRef::wrap(node) {
                found.insert(node.id());
                map.insert(id.to_string(), Rc::from(e.inner_html()));
            }
        }
    }
    map
}

/// Splits a link target at its fragment and resolves the path against `dir`.
/// `None` for an in-page link, a link with no fragment, or a path that is not
/// a file of the book.
fn target(names: &HashSet<String>, dir: &str, href: &str) -> Option<(String, String)> {
    let (path, fragment) = href.split_once('#')?;
    if path.is_empty() || fragment.is_empty() {
        return None;
    }
    let full = resolve(dir, path)?;
    names.contains(&full).then(|| (full, fragment.to_string()))
}

impl<'a, 'z> Notes<'a, 'z> {
    pub(super) fn new(zip: &'a RefCell<Archive<'z>>, names: &'a HashSet<String>) -> Self {
        Notes {
            zip,
            names,
            maps: RefCell::new(HashMap::new()),
            taken: RefCell::new(HashSet::new()),
        }
    }

    /// The note that `href` names, as seen from a chapter in `dir`: `None`
    /// when it names no note, `Some(None)` when an earlier link took it
    /// already, and the inner HTML otherwise.
    pub(super) fn note(&self, dir: &str, href: &str) -> Option<Option<Rc<str>>> {
        let (file, fragment) = target(self.names, dir, href)?;
        let mut maps = self.maps.borrow_mut();
        if !maps.contains_key(&file) {
            let found = self.zip.borrow_mut().read(&file).ok().flatten();
            maps.insert(
                file.clone(),
                found.map(|b| collect(&decode_html(&b))).unwrap_or_default(),
            );
        }
        let inner = maps.get(&file)?.get(&fragment)?.clone();
        if !self.taken.borrow_mut().insert((file, fragment)) {
            return Some(None);
        }
        Some(Some(inner))
    }

    /// The in-page anchor that a link to another file of the book becomes.
    pub(super) fn link(&self, dir: &str, href: &str) -> Option<String> {
        target(self.names, dir, href).map(|(_, fragment)| format!("#{fragment}"))
    }

    /// Whether the element with `id` in the file `path` is a note that a
    /// link took, so that it is not also text of the chapter.
    pub(super) fn is_note(&self, path: &str, id: &str) -> bool {
        self.taken
            .borrow()
            .contains(&(path.to_string(), id.to_string()))
    }
}
