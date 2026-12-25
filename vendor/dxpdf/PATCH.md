# Folio Flow patch for dxpdf 0.8.1

These are the published sources for [dxpdf 0.8.1](https://crates.io/crates/dxpdf).
The Cargo patch table uses this local copy so unknown OOXML tags can be ignored
instead of failing the whole `.docx`.

Upstream already puts `#[serde(other)]` on paragraph, table, row, numbering,
section, math, VML, and line-property child enums. This patch adds the same
catch-all to the remaining mixed-content lists that still rejected unknown
tags:

- `RunChildXml` — `<w:object>`, `<w:ruby>`, `<w:pgNum>`, and other unmodelled
  run children
- `McContentXml` — unknown children of `mc:Choice` / `mc:Fallback`
- DrawingML lists `EffectXml`, `ColorTransformXml`, `PathCommandXml`, and
  `AhXml`

Unknown children are dropped during conversion. Exclusive-choice enums such as
`DrawingColorXml` and `DrawingFillXml` are unchanged: they need a concrete
value, so a catch-all would not be safe.

License: MIT, see `LICENSE`.
