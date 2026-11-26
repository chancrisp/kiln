//! The check that a PDF's forms end, which pdf-extract needs before it reads one.

use std::collections::{BTreeSet, HashMap, HashSet};

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

/// Forms drawn inside forms may go this deep, counting the one a page
/// draws. Real documents stop at a handful.
pub const MAX_FORM_DEPTH: usize = 32;

/// How far up the page tree a page's inherited entries are looked for.
const MAX_PARENTS: usize = 64;

/// The walk found pages or forms that refer to themselves.
struct Looping;
type Result<T> = std::result::Result<T, Looping>;

/// Whether the forms the pages of `doc` draw end, so pdf-extract, which
/// draws a form by calling itself for it with no limit, can read them.
/// `Err` when a form draws itself, directly or through others, or forms
/// are nested more than [`MAX_FORM_DEPTH`] deep, or a page is its own
/// ancestor in the page tree, which pdf-extract also follows without end.
pub fn forms_are_safe(doc: &Document) -> bool {
    check_forms(doc, doc.get_pages().into_values()).is_ok()
}

/// [`forms_are_safe`] for just `pages`.
pub fn forms_are_safe_on(doc: &Document, pages: impl IntoIterator<Item = ObjectId>) -> bool {
    check_forms(doc, pages).is_ok()
}

fn check_forms(doc: &Document, pages: impl IntoIterator<Item = ObjectId>) -> Result<()> {
    let mut walk = FormWalk {
        doc,
        drawn: HashMap::new(),
        walked: HashMap::new(),
    };
    for page in pages {
        walk.page(page)?;
    }
    Ok(())
}

/// One step of the walk, which keeps its own stack so a hostile file can
/// make it long but never deep.
enum Step<'a> {
    /// Draw `form` at `depth`; it takes `caller`'s resources if it has none.
    Draw {
        form: ObjectId,
        caller: &'a Dictionary,
        depth: usize,
    },
    /// Everything `form` draws has been walked.
    Leave(ObjectId),
}

struct FormWalk<'a> {
    doc: &'a Document,
    /// The names each form's content draws, read once.
    drawn: HashMap<ObjectId, Vec<Vec<u8>>>,
    /// Forms already walked without trouble, with the resources they were
    /// drawn with, and the deepest level they were walked at. Reaching one
    /// again no deeper than that needs no second walk, so forms shared by
    /// many others are walked once, not once for every way to reach them.
    walked: HashMap<(ObjectId, *const Dictionary), usize>,
}

impl<'a> FormWalk<'a> {
    fn page(&mut self, page: ObjectId) -> Result<()> {
        let doc = self.doc;
        let Some(resources) = page_resources(doc, page)? else {
            return Ok(());
        };
        let content = doc.get_page_content(page).unwrap_or_default();
        let mut stack = Vec::new();
        push_forms(doc, &drawn_names(&content), resources, 1, &mut stack);
        let mut on_path = HashSet::new();
        while let Some(step) = stack.pop() {
            let (form, caller, depth) = match step {
                Step::Leave(form) => {
                    on_path.remove(&form);
                    continue;
                }
                Step::Draw {
                    form,
                    caller,
                    depth,
                } => (form, caller, depth),
            };
            if depth > MAX_FORM_DEPTH || on_path.contains(&form) {
                return Err(Looping);
            }
            let Some(stream) = doc.get_object(form).ok().and_then(|o| o.as_stream().ok()) else {
                continue;
            };
            // As pdf-extract does: a form without resources of its own is
            // drawn with those of whatever draws it.
            let resources = dict_entry(doc, &stream.dict, b"Resources").unwrap_or(caller);
            let key = (form, std::ptr::from_ref(resources));
            if self
                .walked
                .get(&key)
                .is_some_and(|&deepest| depth <= deepest)
            {
                continue;
            }
            self.walked.insert(key, depth);
            on_path.insert(form);
            stack.push(Step::Leave(form));
            let names = self
                .drawn
                .entry(form)
                .or_insert_with(|| drawn_names(&stream_content(stream)));
            push_forms(doc, names, resources, depth + 1, &mut stack);
        }
        Ok(())
    }
}

/// The entry `key` of `dict` when it is a dictionary, following a reference.
fn dict_entry<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    let (_, object) = doc.dereference(dict.get(key).ok()?).ok()?;
    object.as_dict().ok()
}

/// The resources `page` is drawn with: its own, or the nearest ancestor's.
/// `Err` when the page tree above it loops or is more than `MAX_PARENTS`
/// deep. The whole way up is checked, as pdf-extract also looks for the
/// page's media box there.
fn page_resources(doc: &Document, page: ObjectId) -> Result<Option<&Dictionary>> {
    let mut found = None;
    let mut seen = Vec::new();
    let mut id = page;
    loop {
        if seen.contains(&id) || seen.len() >= MAX_PARENTS {
            return Err(Looping);
        }
        seen.push(id);
        let Ok(node) = doc.get_dictionary(id) else {
            break;
        };
        if found.is_none() {
            found = dict_entry(doc, node, b"Resources");
        }
        match node.get(b"Parent").and_then(Object::as_reference) {
            Ok(parent) => id = parent,
            Err(_) => break,
        }
    }
    Ok(found)
}

/// Pushes a step for each of `names` that `resources` names a stream for,
/// all at `depth`.
fn push_forms<'a>(
    doc: &'a Document,
    names: &[Vec<u8>],
    resources: &'a Dictionary,
    depth: usize,
    stack: &mut Vec<Step<'a>>,
) {
    let Some(xobjects) = dict_entry(doc, resources, b"XObject") else {
        return;
    };
    for name in names {
        let Ok(object) = xobjects.get(name) else {
            continue;
        };
        if let Ok((Some(form), Object::Stream(_))) = doc.dereference(object) {
            stack.push(Step::Draw {
                form,
                caller: resources,
                depth,
            });
        }
    }
}

/// A stream's content with its filters undone, as pdf-extract reads it.
fn stream_content(stream: &Stream) -> Vec<u8> {
    if stream.filters().is_ok() {
        stream
            .decompressed_content()
            .unwrap_or_else(|_| stream.content.clone())
    } else {
        stream.content.clone()
    }
}

/// The names `content` draws with the `Do` operator, each once.
fn drawn_names(content: &[u8]) -> Vec<Vec<u8>> {
    // Most content draws nothing, and is not worth parsing to find out.
    if !content.windows(2).any(|w| w == b"Do") {
        return Vec::new();
    }
    let Ok(content) = Content::decode(content) else {
        return Vec::new();
    };
    let names: BTreeSet<Vec<u8>> = content
        .operations
        .iter()
        .filter(|op| op.operator == "Do")
        .filter_map(|op| op.operands.first()?.as_name().ok())
        .map(<[u8]>::to_vec)
        .collect();
    names.into_iter().collect()
}
