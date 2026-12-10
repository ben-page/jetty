# 0027. Glyphs overflow their cells; backgrounds are a layer below

- Status: Accepted; refined by 0032 (an overhang is clipped one cell past its span)
- Date: 2026-12-08
- Deciders: owner, Claude session

## Context
The v1 renderer clipped every glyph to its cell (two for wide characters; spec `2026-12-05-v1-slice-design.md` §6.4) and interleaved each cell's instances as `[bg, g0..g3, underline, strike]`, drawn in buffer order. Italic glyphs lean past their cell's right edge (on a system whose `monospace` is Noto Sans Mono, with no italic face installed, the italic `d` ends 11 px into a 9 px cell), so the clip cut off the top of their stems. Dropping the clip alone is not enough: the next cell's opaque background, drawn later in buffer order, would still cover the overhang wherever it is coloured (selection, search highlights, SGR backgrounds). ADR-0023 put a ligature run's glyph in its last cell's slot only to work around the same ordering.

Alacritty (a background pass per batch, then the text passes) and WezTerm (background layer 0, glyph layer 1) draw every background before any glyph and size glyph quads from the bitmap, not the cell. Ghostty's text shader places quads from the glyph's size and offset too. Kitty is the exception: it copies only each cell's columns into its sprites, so the overhang is lost.

## Decision
- The instance buffer has two layers, each with fixed slots per cell: `[0]` clear, the background layer (one fill per cell), the foreground layer (`FG_SLOTS_PER_CELL` = 6 per cell: four glyph slots, underline, strike), then the cursor. It is still one buffer and one instanced draw call; buffer order puts every background below every glyph.
- Mask glyphs are drawn whole, never clipped to their cells. The only clip is the pane's own scissor and viewport, which egui-wgpu sets per paint callback. Glyph bitmaps stay bounded by `glyph_box_ok` (at most 16 cells). Color glyphs (emoji) still scale down to fit their span.
- A joined ligature run's glyph goes in the run's first cell's slot, placed from that cell. This supersedes ADR-0023's last-cell placement and clipping; the rest of ADR-0023 stands.

## Alternatives considered
- **Keep the interleaved layout and relax the clip horizontally.** A small change, but the overhang still disappears under any coloured neighbour background.
- **Clip like Kitty, and shrink or scale glyphs to fit.** Italics lose their shape or their ink; the reason for the change was to stop cutting glyphs.

## Consequences
- Italic, bold italic and other overhanging glyphs draw whole, over their neighbours' backgrounds.
- Rebuilding a dirty row writes two contiguous ranges (one per layer) instead of one; the instance count, memory and draw calls are unchanged.
- A glyph's overhang into a neighbouring row or column belongs to its own cell's instances, so it is redrawn with its row; no stale ink is left behind.
- Tests: `grid::tests::a_glyph_wider_than_its_cell_is_drawn_whole` pins the unclipped quad; `gpu_smoke::italic_overhang_shows_over_the_next_cells_background` checks the pixels over a coloured neighbour.
