# pdf-extract 0.12.1, as changed for Kiln

This folder is `pdf-extract` 0.12.1 from crates.io (MIT, Jeff Muizelaar), with the changes below,
marked `// KILN PATCH:` in `src/lib.rs`.

## Why

Kiln reads a PDF's structure (headings, bold, italic) as well as its text. The `OutputDev`
trait tells an output each character's position and size but not which font it is set in, so
bold and italic could not be told from plain text.

## What changed

- `OutputDev::font_changed(&FontFace)`, a method with a default that does nothing, is called when a
  `Tf` operator selects a font. `FontFace` holds the font's `BaseFont` name and, from its descriptor,
  `Flags`, `ItalicAngle` and `FontWeight`. The lookup never panics.
- (the second change below is a bug fix, and does change the plain text for such fonts).
- The `/W` array of a CID font in the form `first last width` is read right: the crate took the last
  character and the width from the first entry and left the last character of the range out, so a
  font that gives its widths that way (Word and Typst write it) had no widths, and every character
  had the default width, 0. The range is held to 65,536 characters in all for one font, so a hostile file cannot make it huge.
  This also makes the plain text's spaces right for such fonts.

- So that a PDF made into a Word file can look like the page, the reader is also told what is
  drawn besides text. None of it changes the plain text.
  - `OutputDev::paint_path(ctm, fill, stroke, path)`, with a default that calls the crate's own
    `fill` and `stroke`, is called by every path-painting operator. The crate painted only `S`,
    `f`, `F` and `f*`'s first form and left `s`, `B`, `B*`, `b` and `b*` unpainted and the path
    growing; each now paints and ends the path. Stroking gets the line width.
  - The device colour operators (`G`, `g`, `RG`, `rg`, `K`, `k`) set the colour space and the
    colour, and `Tr` sets the text render mode; `OutputDev::text_paint(space, colour, mode)`
    (default: nothing) is told both before each piece of text.
  - A colour set with a pattern takes the colour that most of the pattern paints: the end colours
    of a shading's function (the widest part of a stitching one), or the most common colour of a
    small picture that a tiling pattern draws, as a browser draws a gradient. Anything else stays
    as it was (no colour). The picture is read only when small (at most 64 KiB in the file and a
    million pixels).
  - A tiling pattern's picture a few rows high (at most 8, and 16 times as wide) whose first row
    is two to eight solid colours side by side, each a fiftieth of the row or more, also gives
    those colours as stripes: `OutputDev::fill_stripes(stripes)` (default: nothing) is told them,
    as `Stripe { from, to, rgb }` fractions of the width, before a path filled with the pattern
    is painted.
  - `OutputDev::image(ctm, stream)` (default: nothing) is called when `Do` draws an image XObject.
  - A form XObject is drawn with its `/Matrix`: `process_stream` takes the transform to start from.
