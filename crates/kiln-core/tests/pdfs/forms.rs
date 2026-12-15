//! Small PDF fixtures shared by form inspection and Make smaller tests.
use std::path::Path;

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

pub(super) fn square() -> Object {
    vec![0.into(), 0.into(), 200.into(), 200.into()].into()
}

pub(super) fn helvetica(doc: &mut Document) -> ObjectId {
    doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    })
}

/// A form XObject of `subtype`, put at `id`. A form with `resources` `None`
/// has none of its own.
pub(super) fn put_form(
    doc: &mut Document,
    id: ObjectId,
    subtype: &str,
    resources: Option<Object>,
    content: &str,
) {
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => subtype,
        "BBox" => square(),
    };
    if let Some(resources) = resources {
        dict.set("Resources", resources);
    }
    doc.objects.insert(
        id,
        Object::Stream(Stream::new(dict, content.as_bytes().to_vec())),
    );
}

/// Finishes `doc` as one page drawn with `resources` and `content`, and
/// saves it at `path`.
pub(super) fn one_page(mut doc: Document, path: &Path, resources: Object, content: &str) {
    let contents = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let pages = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages,
        "MediaBox" => square(),
        "Contents" => contents,
        "Resources" => resources,
    });
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => 1,
            "Kids" => vec![Object::Reference(page)],
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    doc.save(path).expect("write the test PDF");
}

/// A resource dictionary naming `forms` as `F1`, `F2` and so on.
pub(super) fn xobjects(forms: &[ObjectId]) -> Dictionary {
    let mut named = Dictionary::new();
    for (i, form) in forms.iter().enumerate() {
        named.set(format!("F{}", i + 1), *form);
    }
    dictionary! { "XObject" => named }
}

/// How the last form of a chain ends.
pub(super) enum Ending {
    /// It writes "Deep text" and draws nothing more.
    Text,
    /// It draws itself.
    Itself,
}

/// Writes a one-page PDF at `path` whose page draws a first form, which draws
/// a second, and so on for `depth` forms, then the `ending`.
pub(super) fn chain_pdf(path: &Path, depth: usize, ending: Ending) {
    let mut doc = Document::with_version("1.7");
    let forms: Vec<ObjectId> = (0..depth).map(|_| doc.new_object_id()).collect();
    let font = helvetica(&mut doc);
    for (i, id) in forms.iter().enumerate() {
        let (resources, content) = match (forms.get(i + 1), &ending) {
            (Some(next), _) => (xobjects(&[*next]), "/F1 Do"),
            (None, Ending::Itself) => (xobjects(&[*id]), "/F1 Do"),
            (None, Ending::Text) => (
                dictionary! { "Font" => dictionary! { "T1" => font } },
                "BT /T1 12 Tf 10 100 Td (Deep text) Tj ET",
            ),
        };
        put_form(&mut doc, *id, "Form", Some(resources.into()), content);
    }
    one_page(doc, path, xobjects(&forms[..1]).into(), "/F1 Do");
}
