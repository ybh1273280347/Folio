Sources and bundled fonts from [Weave Office](https://github.com/Jamailar/Weave-Office/tree/f6fc3fbf090c726e6f255c654db6725d16f689d4/vendor/pdfcraft).
Folio patches the fonts crate to reject empty TrueType subset glyphs even when the PDF retains their widths and Unicode mappings. The bundled Chinese face is reserved for PdfCraft's per-glyph Type 3 fallback to avoid embedding the whole font. The standalone manifest pins the same Git revision as the editing crates.
See [licenses](../../resources/licenses/pdfcraft) for the MIT notices and font licenses.
