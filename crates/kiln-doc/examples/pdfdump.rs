//! Shows what the PDF structure reader sees in a PDF: `pdfdump FILE.pdf` lists
//! the lines it makes (where they are, how big, bold or not, and their runs),
//! and `pdfdump FILE.pdf doc` lists the blocks it reads from them.

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: pdfdump FILE.pdf [doc]");
        return;
    };
    let mode = args.next().unwrap_or_default();
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("{path}: {e}");
            return;
        }
    };
    if mode != "doc" {
        print!("{}", kiln_doc::read::pdf::dump(&bytes));
        return;
    }
    let Ok(pdf) = lopdf::Document::load_mem(&bytes) else {
        eprintln!("{path}: not a PDF that can be opened");
        return;
    };
    if !kiln_doc::read::pdf::forms_are_safe(&pdf) {
        eprintln!("{path}: its forms draw themselves");
        return;
    }
    match kiln_doc::read::pdf::read_pdf(&pdf, &|| false) {
        Ok(doc) => {
            println!("RUNNING {:?}", doc.running);
            doc.blocks.iter().for_each(|b| println!("{b:?}"));
        }
        Err(e) => println!("not read by its layout: {e}"),
    }
}
