# 0032. A glyph's overhang stops one cell past its span

- Status: Accepted
- Date: 2026-12-10
- Deciders: owner, Claude session

## Context
ADR-0027 drew mask glyphs whole, bounded only by `glyph_box_ok` (at most 16 cells wide or tall). That keeps italics
whole, but a glyph with a large or odd bitmap (a font's tall accent, a symbol far off its baseline) could then
paint over many neighbouring cells and rows, which the row that owns it redraws but its neighbours do not expect.
Issue #226 asked for a bound that follows the cells, not only the bitmap.

## Decision
- A mask glyph's quad is clipped to its span plus one cell on each side, width and height: for a glyph at `(x, y)`
  over `span` cells of `w` by `h` px, the box is `x - w .. x + span * w + w` across and `y - h .. y + 2h` down.
- Position, size and UVs are cut together (the sheet maps one texel to one px), so the visible part is neither
  shifted nor stretched. A quad wholly outside the box has zero size.
- A joined ligature run's span is its run length; a wide character's span is two cells.
- `glyph_box_ok` stays, as the bound on what the atlas stores. Color glyphs (emoji) still scale to fit their span
  and are not clipped.

## Alternatives considered
- **Keep ADR-0027 unbounded apart from `glyph_box_ok`.** Simplest, but one cell is all real italics and accents need
  and the rest is ink that belongs to no neighbour.
- **Clip to the span (Kitty).** Cuts italics; the reason ADR-0027 exists.

## Consequences
- Real overhang (italic stems, accents, descenders) is unchanged; only ink more than one cell away is cut.
- A glyph's ink stays within the cells whose rows redraw with it, which keeps ADR-0027's "no stale ink" argument
  true for any bitmap.
- Tests: `grid::tests::an_overhang_past_one_cell_is_clipped` pins the clip, the UVs, the edges of the box, wide cells,
  16-cell runs and colour glyphs.
