# Jetty VT engine: inventory and tiers

Status: tiers approved by the owner; as of 2026-12-07, written while Jetty ran on rio-vt. "Design" below is the retired jetty-vt design (`git show 68540ac:docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md`); its live rules are in `jetty-vt.md`.

This is the checklist for Jetty's own VT engine: every control, sequence, mode, reply and engine behavior a terminal
may be asked for, with the version of Jetty that needs it.

Three sources were read so that nothing is forgotten:
- **rio-vt 0.5.32**, the engine Jetty runs on today (ADR-0018), read from source.
- **alacritty_terminal 0.26** with its parser **vte 0.15**, the engine before it, read from source and partly probed.
- **xterm's control-sequence reference** (ctlseqs, patch #413), plus the primary pages of the kitty, contour, iTerm2,
  VS Code, ConEmu and OSC 8 extensions, for what neither engine has.

The two engines only say what to cover, never how it must behave. They share bugs (ED 1, LNM, SGR 21, RIS and the
palette, among others). Expected behavior comes from the DEC manuals (VT100, VT510) and xterm, checked against at least
one other independent terminal (tmux, kitty or Ghostty), as ADR-0018 requires.

## Legend

- **rio / ala:** what rio-vt and alacritty_terminal do.
  - **Y:** implemented.
  - **P:** partial or buggy (Notes say how).
  - **I:** parsed but ignored, or a stored flag with no effect.
  - **N:** absent.
- **xterm common?:** whether real programs emit it, as judged in the xterm catalog: yes, rare, obsolete, or `—` for
  an engine behavior that is not one sequence.
- **Tier:** when Jetty needs it.
  - **v1:** real programs rely on it, or either engine does it to the grid, the modes or the replies (Jetty passes all
    of that through today, so dropping it is a regression), or a v1 feature needs it. Every shared bug is fixed in v1.
  - **v2:** needed by a v2 feature (clickable links and paths), or clearly useful soon after v1.
  - **v3:** images (#56), rare but real items, and other v3 needs. The owner wants all of them, in this order.
  - **won't:** obsolete hardware features, Rio-app-only features, and features Jetty does in the client instead.
  "Consume" means the parser must swallow the sequence to its end with no effect.

## Counts

Table rows by family and tier. A row may group sequences that share a tier (all NRCS sets are one row).

| Family | v1 | v2 | v3 | won't | Rows |
|---|---|---|---|---|---|
| C0 and C1 controls | 16 | 0 | 0 | 2 | 18 |
| ESC sequences | 16 | 1 | 4 | 11 | 32 |
| CSI sequences | 42 | 6 | 26 | 18 | 92 |
| SGR | 15 | 0 | 4 | 1 | 20 |
| ANSI modes (SM / RM) | 2 | 0 | 0 | 5 | 7 |
| DEC private modes (DECSET / DECRST) | 20 | 4 | 23 | 15 | 62 |
| OSC | 15 | 8 | 20 | 10 | 53 |
| DCS, APC, PM and SOS | 3 | 2 | 7 | 7 | 19 |
| Replies | 17 | 10 | 14 | 6 | 47 |
| Engine behaviors | 47 | 4 | 2 | 4 | 57 |
| **Total** | **193** | **35** | **100** | **79** | **407** |

## Decisions

These tiers were judgment calls. The owner approved all of them on 2026-12-07; "later" became v3 the same day.

1. **DECSTR (`CSI ! p`): v1.** xterm's terminfo sends it from `rs2`, so `reset` and `tput reset` use it. The plan
   had it in v2.
2. **XTVERSION and XTGETTCAP: v2, as planned.** neovim, tmux and notcurses probe both. Until v2 Jetty sends no reply,
   as it does today.
3. **Styled underlines (`SGR 4:x`) and underline color (`SGR 58`/`59`): the engine stores them in v1.** Both engines
   store them, and neovim emits them. The wire format and renderer carry them in v2.
4. **Grapheme clustering (mode 2027): v2.** rio-vt honors it today when a program sets it, so the switch drops it.
   Jetty starts with it off (ADR-0018), so few programs see a difference.
5. **Legacy alternate screens (modes 47, 1047, 1048): v1.** They're cheap, older terminfo entries use them, and neither
   engine has them.
6. **OSC 9;4 progress: v1.** Agent CLIs emit it, and the status engine can use it.
7. **The DA1 answer: `CSI ? 62 ; 22 c` (VT220 with ANSI color).** Codes are added as features land (4 for sixel, with
   images). Jetty sends `CSI ? 6 c` today. rio-vt claims sixel and selective erase, which Jetty lacks.
8. **ED 2 keeps pushing the screen into scrollback**, as both engines do; xterm discards it. Users expect `clear` not
   to lose history.
9. **A scroll region pushes lines into scrollback only when it covers the whole screen.** Both engines push whenever
   the top margin is row 0, which leaves the rows below a bottom margin with the wrong line numbers (#41).
10. **Window operations (`CSI 1`-`10 t`, `CSI 24+ t`, `CSI 8 ; h ; w t`): won't; parse and ignore** (owner,
    2026-12-07). Programs don't move or resize Jetty's windows. Title reports (`CSI 20 t`, `CSI 21 t`): won't, because they enable title echo-back attacks.
11. **Screen reverse video (mode 5): v2.** The terminfo `flash` capability (a visual bell) uses it.
12. **Protected cells (DECSCA, SPA/EPA, DECSED/DECSEL): v3.** Rare. A cell needs one flag bit for it, so the cell
    format should reserve one.
13. **OSC 1 (icon name): v1.** The engine stores it apart from the window title and honors `CSI 22 ; 1 t` /
    `CSI 23 ; 1 t`. The UI shows only the window title.
14. **Pixel-size reports (`CSI 14 t`, `CSI 16 t`): v3, with images.** Some TUIs ask for them. They need the cell
    size from the client, and today rio-vt answers 0x0 and Jetty drops the reply.
15. **The width table: Unicode's East Asian Width with emoji presentation as wide, the same as the `unicode-width`
    crate.** Readline and most TUIs assume it (ADR-0018 decision 2). The table's Unicode version gets pinned and is
    changed only on purpose.

## Jetty workarounds that move into the engine

Each is code in `crates/jetty-term` today that patches over the engine. With Jetty's own engine, the engine provides
the API instead and the workaround is deleted.

1. **A second byte scan for OSC** (`osc.rs`, `notify.rs`, `program_status.rs`). The engine parses every OSC once and
   returns typed events: cwd (OSC 7), shell marks (OSC 133/633 with every option, including `jetty=` and
   `cmdline_url`), program status (OSC 7501), notifications (OSC 9, 99, 777) and progress (OSC 9;4). Jetty keeps only
   its own policy: checking the nonce, and the limits on status reports.
2. **Replies out of order.** `TermState::feed` splits a feed at each OSC 7501 query so that its reply goes out before a
   later DA reply. The engine emits every reply in the byte order of the queries.
3. **Absolute line numbers rebuilt from an eviction count** (`lines.rs`), with the gap in #41. The engine gives every
   line a stable number, and reports when numbering restarts (alternate screen, column reflow, discarded rows).
4. **Filtering and rewriting replies** (`term.rs`: `reply_alacritty_sent`, `DA1_REPLY`). The engine is configured with
   Jetty's identity (DA1 codes, DA2 and XTVERSION text) and with which reply kinds are on.
5. **Damage gaps** (`term.rs`). `take_damage` adds the cursor row by hand, because a change to the cursor or a mode
   damages no cell. `resize` re-arms a pending synchronized update that rio-vt ends. The engine reports cursor and
   mode changes, and keeps a pending synchronized update across a resize.
6. **Mouse report encoding** (`modes.rs`: `mouse_report`). It needs the mouse modes the engine tracks. The engine
   encodes reports in every mode and encoding it accepts, including UTF-8 (1005), which `modes.rs` lacks today.
7. **Text extraction** (`term.rs`: `text_between`, `text_between_abs`, the wide-character cursor fix in `cursor`). The
   engine has an API for stream and block text by absolute position. It joins soft wraps and maps the second cell of
   a wide character to the first.
8. **Translating cells for the wire** (`encode.rs`). The engine stores an empty cell as a space, has no cells that
   hold only a background, and has no "dim" named colors, so rows copy to the wire format directly.
9. **Small patches** (`term.rs`): clamping the scroll amount before rio-vt adds it unchecked, and long titles dropped
   whole (#109). The engine checks its inputs and truncates a long title instead of dropping it.

## Design constraints, not v1 work

- **Images come in v3 (#56), but the cell model must be able to point at image data:** placements anchored to
  absolute lines, and kitty's Unicode placeholder cells. rio-vt anchors image placements to absolute rows.
- **Hyperlinks need storage without a 16-bit cap.** rio-vt keeps hyperlinks and combining marks in a per-grid table
  with `u16` ids and drops new entries when it fills up.
- **Styles need storage without rio-vt's 65,536-style cap.** Past it, rio-vt draws new cells in the default style,
  so long truecolor gradients lose their colors (ADR-0018).
- **Memory: cells in the 8-byte class.** The scrollback budget is 34.72 MB for 10,000 lines at 103 columns. rio-vt
  uses 8.7 MB with 8-byte cells and a style table. alacritty uses 24-byte cells.
- **Speed: at least 80% of alacritty's throughput (design spec §6), and no worse than rio-vt.** rio-vt is about 8x
  alacritty on plain text. It gets there with bulk paths for ASCII and UTF-8 runs.
- **The terminal state is `Send`**, so it can live behind the server's lock.
- **A pure crate (standards §1.1):** no I/O, threads, clocks or OS calls. A synchronized-update deadline is computed
  from a time the caller passes in.
- **Nothing on the hot path allocates per cell or per byte.**

## C0 and C1 controls

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `NUL` | Null | I | I | rare | v1 | Ignore; never stored. |
| `ENQ` | Enquiry | I | I | rare | v1 | No answerback (xterm's default answerback is empty). |
| `BEL` | Bell | Y | Y | yes | v1 | Bell event. Also ends an OSC. |
| `BS` | Backspace | Y | Y | yes | v1 | Clears a pending wrap. Reverse wrap is DECSET 45. |
| `HT` | Horizontal tab | P | P | yes | v1 | Both wrap to the next line when a wrap is pending; xterm stays at the margin. Both store `\t` in a blank start cell so copy keeps tabs (keep). |
| `LF` · `VT` · `FF` | Line feed | P | P | yes | v1 | Both ignore LNM; VT100 User Guide: with LNM set, LF also does CR. Doesn't clear a pending wrap. |
| `CR` | Carriage return | Y | Y | yes | v1 | Goes to the left margin once DECSLRM exists. |
| `SO` · `SI` | Shift out / in (LS1 / LS0) | Y | Y | yes | v1 | |
| `CAN` · `SUB` | Cancel / substitute | P | P | rare | v1 | Both still dispatch an OSC that CAN or SUB cuts short; ECMA-48 cancels it. Neither shows an error glyph for SUB (xterm does). |
| `ESC` | Escape | Y | Y | yes | v1 | Aborts a CSI or DCS. A bare ESC ends an OSC and both dispatch it. |
| `DEL` | Delete | I | I | rare | v1 | Ignored in every state. |
| Other C0: `SOH`-`ACK`, `DLE`-`ETB`, `EM`, `FS`-`US` | | I | I | obsolete | v1 | Ignore. XON/XOFF belong to the tty. FS-US Tektronix meanings: won't. |
| C0 inside CSI or ESC | | Y | Y | yes | v1 | Executes without ending the sequence (`CSI 1 LF A`). |
| C0 inside OSC, DCS, APC | | Y | Y | rare | v1 | Ignored, except BEL, CAN, SUB, ESC; passed as data to a DCS consumer. |
| UTF-8 decoding | | Y | Y | — | v1 | One U+FFFD per maximal invalid subpart (rio; ala: per error). A sequence cut off at the end of a read waits for the next read. |
| 8-bit C1 bytes (raw 0x80-0x9F, or C1 decoded from UTF-8) | `CSI`, `OSC`, `DCS`, `IND` … in one byte | I | I | obsolete | won't | UTF-8 only, like both engines. A C1 code point decoded from UTF-8 is ignored. |
| 8-bit `ST` (0x9C) | String terminator | P | P | obsolete | won't | Both end a DCS with it but not an OSC. Ignore it like other C1. |
| Unused `ESC Fe` forms: `ESC @ A B C F G I J K L Q R S T U Y` | PAD … SGCI | I | I | obsolete | v1 | Consume. The VT52 meanings of these bytes: won't. |

## ESC sequences

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `ESC 7` | DECSC save cursor | P | P | yes | v1 | Neither saves origin mode; VT510 DECSC does. Both save position, SGR, hyperlink, charsets and the pending wrap. |
| `ESC 8` | DECRC restore cursor | Y | Y | yes | v1 | With nothing saved: home, default SGR and charsets. |
| `ESC # 8` | DECALN alignment test | P | P | rare | v1 | Neither resets margins or homes the cursor; VT100 and xterm do both. vttest uses it. |
| `ESC # 3` · `# 4` · `# 5` · `# 6` | DECDHL, DECSWL, DECDWL | N | N | rare | v3 | Double-height and double-width lines. |
| `ESC D` | IND index | Y | Y | yes | v1 | |
| `ESC E` | NEL next line | Y | Y | rare | v1 | |
| `ESC H` | HTS tab set | Y | Y | yes | v1 | |
| `ESC M` | RI reverse index | Y | Y | yes | v1 | Scrolls the region down at the top margin. |
| `ESC Z` | DECID | Y | Y | obsolete | v1 | Same reply as DA1. |
| `ESC c` | RIS full reset | P | P | yes | v1 | Neither resets palette changes; xterm does. Contents: engine behavior "RIS". |
| `ESC =` · `ESC >` | DECKPAM / DECKPNM | Y | Y | yes | v1 | Mode only; the client encodes keys. |
| `ESC \` | ST | Y | Y | yes | v1 | No-op outside a string. |
| `ESC ( B` · `) B` · `* B` · `+ B` | Designate ASCII into G0-G3 | Y | Y | yes | v1 | |
| `ESC ( 0` · `) 0` · `* 0` · `+ 0` | Designate DEC Special Graphics into G0-G3 | Y | Y | yes | v1 | Line drawing. Both use the same mapping table. |
| `ESC ( A` (and G1-G3) | UK set | N | N | rare | v3 | Only `#` becomes `£`. |
| Other 94-character sets: NRCS (Finnish … Swiss), DEC Supplemental, Technical, Hebrew, Greek, Turkish, Cyrillic, JIS | | N | N | obsolete | won't | Consume. |
| `ESC - F` · `ESC . F` · `ESC / F` | 96-character sets into G1-G3 | N | N | obsolete | won't | Consume. |
| `ESC N` · `ESC O` | SS2 / SS3 single shifts | N | N | obsolete | won't | `SS3` as a key prefix is the client's. |
| `ESC n` · `ESC o` · `ESC ~` · `ESC }` · `ESC \|` | LS2, LS3, LS1R-LS3R | N | N | obsolete | won't | No GR. |
| `ESC SP F` | S7C1T | N | N | rare | v1 | Accept; replies are always 7-bit. |
| `ESC SP G` | S8C1T | N | N | obsolete | won't | |
| `ESC SP L` · `M` · `N` | ANSI conformance levels | N | N | obsolete | won't | |
| `ESC % G` · `ESC % @` | Select UTF-8 / ISO 2022 | N | N | rare | won't | Always UTF-8. |
| `ESC 6` · `ESC 9` | DECBI / DECFI | N | N | rare | v2 | Column scrolling at the margins; goes with DECSLRM. |
| `ESC F` · `ESC l` · `ESC m` | HP lower-left, memory lock / unlock | N | N | obsolete | won't | |
| `ESC V` · `ESC W` | SPA / EPA protected area | N | N | rare | v3 | Protected cells (decision 12). |
| ``ESC ` `` · `ESC a` · `ESC b` · `ESC d` | ECMA-48 Fs: DMI, INT, EMI, CMD | N | N | obsolete | won't | Consume. |
| `ESC k Pt ESC \` | screen/tmux pane title | N | N | rare | v3 | Neither consumes it, so the title text prints as output (NOT MEASURED). |
| `ESC [` · `ESC ]` · `ESC P` · `ESC _` · `ESC ^` · `ESC X` | CSI, OSC, DCS, APC, PM, SOS introducers | Y | Y | yes | v1 | |
| `ESC ESC` | | Y | Y | — | v1 | The second ESC restarts the escape. |
| VT52 mode: DECANM reset, `ESC A`-`ESC Z`, `ESC Y r c`, `ESC <` | | N | N | obsolete | won't | |
| Tektronix 4014 mode: DECSET 38 and its controls | | N | N | obsolete | won't | |

## CSI sequences

Both engines read a missing or zero parameter as the default, accept at most 32 parameters and sub-parameters and two
intermediates, and drop a sequence that overflows (engine behaviors table).

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `CSI Ps @` | ICH insert characters | Y | P | yes | v1 | ala leaves split wide pairs; rio repairs them. Blanks take only the background. |
| `CSI Ps A` | CUU cursor up | P | P | yes | v1 | Both ignore the top margin unless origin mode is on; VT510 stops at the margin. rio in origin mode adds the region top twice. |
| `CSI Ps B` · `CSI Ps e` | CUD / VPR | P | P | yes | v1 | Same margin and origin-mode faults as CUU. |
| `CSI Ps C` · `CSI Ps a` | CUF / HPR | Y | Y | yes | v1 | Clears a pending wrap. |
| `CSI Ps D` | CUB | Y | Y | yes | v1 | No reverse wrap. |
| `CSI Ps E` · `CSI Ps F` | CNL / CPL | P | Y | rare | v1 | rio adds the region top twice in origin mode. |
| `CSI Ps G` · ``CSI Ps ` `` | CHA / HPA | P | Y | yes | v1 | rio adds the region top twice to the row in origin mode. |
| `CSI Ps d` | VPA | Y | Y | yes | v1 | Origin-relative. |
| `CSI Ps ; Ps H` · `CSI Ps ; Ps f` | CUP / HVP | Y | Y | yes | v1 | Origin-relative and clamped to the region in origin mode. |
| `CSI Ps I` · `CSI Ps Z` | CHT / CBT | Y | Y | rare | v1 | |
| `CSI 0 J` | ED erase below | P | Y | yes | v1 | rio: rows below take the full SGR template (rio#2152); VT510: blank with no attributes except the background. |
| `CSI 1 J` | ED erase above | P | P | rare | v1 | Both skip row 0 when the cursor is on row 1 (`> 1` guard). |
| `CSI 2 J` | ED erase all | P | Y | yes | v1 | Both push the primary screen into scrollback (decision 8). rio: blank rows keep the full template (rio#2152). |
| `CSI 3 J` | ED erase scrollback | Y | Y | yes | v1 | `clear` sends it. |
| `CSI 22 J` | kitty: screen into scrollback, then clear | N | N | rare | v3 | |
| `CSI ? Ps J` · `CSI ? Ps K` | DECSED / DECSEL selective erase | N | N | rare | v3 | Protected cells (decision 12). |
| `CSI 0 K` | EL erase right | P | P | yes | v1 | Both do nothing while a wrap is pending; xterm erases the last column. |
| `CSI 1 K` · `CSI 2 K` | EL erase left / line | Y | Y | yes | v1 | |
| `CSI Ps L` | IL insert lines | P | P | yes | v1 | Neither moves the cursor to the left margin; VT510 IL does. rio: new lines keep the full template (rio#2152). No-op outside the region. |
| `CSI Ps M` | DL delete lines | P | P | yes | v1 | Same as IL. |
| `CSI Ps P` | DCH delete characters | P | P | yes | v1 | Both clamp the count to the width, not the cells left, so when Pn exceeds the cells to the right margin they erase cells left of the cursor. |
| `CSI Ps S` | SU scroll up | Y | Y | yes | v1 | Lines go to scrollback per decision 9. |
| `CSI Ps T` | SD scroll down | Y | Y | yes | v1 | |
| `CSI Ps ; Ps ; Ps ; Ps ; Ps T` | XTHIMOUSE | P | P | obsolete | won't | Both scroll down by the first parameter instead; consume it. |
| `CSI Ps + T` | kitty unscroll | N | N | rare | v3 | |
| `CSI Ps ^` | SD (ECMA-48 erratum) | N | N | obsolete | won't | |
| `CSI Ps X` | ECH erase characters | Y | P | yes | v1 | ala leaves an orphan half of a wide pair. |
| `CSI Ps b` | REP repeat | Y | Y | yes | v1 | Both remember the last printed char across controls and sequences; xterm forgets it. Check xterm and cap the count. |
| `CSI c` · `CSI 0 c` | DA1 | Y | Y | yes | v1 | The answer is decision 7. |
| `CSI > c` · `CSI > 0 c` | DA2 | Y | Y | yes | v1 | Reply carries Jetty's version. |
| `CSI = c` | DA3 | N | N | rare | v3 | |
| `CSI 0 g` · `CSI 3 g` | TBC clear tab stops | Y | Y | yes | v1 | |
| `CSI Pm h` · `CSI Pm l` | SM / RM | Y | Y | yes | v1 | Modes table. |
| `CSI ? Pm h` · `CSI ? Pm l` | DECSET / DECRST | Y | Y | yes | v1 | Modes table. |
| `CSI Pm m` | SGR | Y | Y | yes | v1 | SGR table. |
| `CSI > 4 ; Pv m` | XTMODKEYS modifyOtherKeys | Y | I | yes | v1 | rio stores level 0-2. The engine holds the level; the client encodes keys. Level 3 and `4:mask`: v3. |
| `CSI > 0` · `1` · `2` · `3` · `6` · `7 ; Pv m`, `CSI > m` | Other XTMODKEYS resources, reset all | N | N | rare | v3 | |
| `CSI ? Pp m` | XTQMODKEYS | N | I | rare | v2 | vim queries `?4m`. |
| `CSI > Ps n` | Disable a modify* resource | N | N | rare | v3 | |
| `CSI > Pp ; Pv f` · `CSI > Pp g` | XTFMTKEYS / XTQFMTKEYS | N | N | rare | v3 | |
| `CSI 5 n` | DSR status | Y | Y | rare | v1 | |
| `CSI 6 n` | DSR cursor position | P | P | yes | v1 | Both report absolute positions in origin mode; xterm reports origin-relative. |
| `CSI ? 6 n` | DECXCPR | N | N | rare | v2 | |
| `CSI ? 15` · `25` · `26` · `55` · `56` · `62` · `63` · `75` · `85 n` | Printer, UDK, keyboard, locator, macro, checksum, integrity, session status | N | N | obsolete | won't | Consume. |
| `CSI ? 996 n` | Dark/light theme query | N | N | yes | v2 | Reply `CSI ? 997 ; 1\|2 n`. neovim and helix use it. |
| `CSI Ps $ p` · `CSI ? Ps $ p` | DECRQM | P | P | yes | v1 | rio reports 0 for modes 80, 1070, 8452 that it sets. ala reports 2026 as always reset. Neither reports 3/4 (permanent). |
| `CSI ! p` | DECSTR soft reset | N | N | yes | v1 | Decision 1. |
| `CSI Pl ; Pc " p` | DECSCL conformance level | N | N | rare | v3 | |
| `CSI > q` · `CSI > 0 q` | XTVERSION | Y | N | yes | v2 | Decision 2. rio names Rio; Jetty drops it today. |
| `CSI 0`-`6 SP q` | DECSCUSR cursor style | Y | Y | yes | v1 | 0 restores the user's configured cursor (iTerm2's reading; xterm: blinking block). |
| `CSI 7 SP q` | DECSCUSR xterm restore | N | N | rare | v3 | |
| `CSI Ps " q` | DECSCA protection | N | N | rare | v3 | Decision 12. |
| `CSI 0` · `1` · `2` · `3` · `21` · `22` · `23 q` | DECLL keyboard LEDs | N | N | obsolete | won't | |
| `CSI Pt ; Pb r` | DECSTBM | Y | Y | yes | v1 | Rejects top ≥ bottom; homes the cursor. |
| `CSI ? Pm s` · `CSI ? Pm r` | XTSAVE / XTRESTORE | N | N | rare | v3 | |
| `CSI s` | SCOSC | Y | Y | rare | v1 | Only while DECLRMM is off. |
| `CSI Pl ; Pr s` | DECSLRM | N | N | rare | v2 | Both treat it as SCOSC. Left/right margins. |
| `CSI u` | SCORC | Y | Y | rare | v1 | Bare `CSI u` only; the kitty forms carry a marker. |
| `CSI ? u` | kitty keyboard query | Y | P | yes | v1 | ala replies only with its off-by-default config. Reply `CSI ? flags u`. |
| `CSI = flags ; mode u` | kitty keyboard set | Y | P | yes | v1 | ala changes the active flags but not the top of the stack, so a query answers wrongly. |
| `CSI > flags u` | kitty keyboard push | P | P | yes | v1 | rio: an 8-deep ring that overwrites. ala: past 4096 it trims the title stack and panics. |
| `CSI < Pn u` | kitty keyboard pop | Y | Y | yes | v1 | |
| `CSI ? 5 W` | DECST8C | I | I | rare | v2 | Both parse it and do nothing. |
| `CSI Ps W` | CTC tab control | N | N | rare | v3 | |
| `CSI Ps ; Ps SP k` | SCP character path | I | I | rare | won't | Right-to-left text. |
| `CSI Ps ; Ps SP S` · `CSI Ps j` · `CSI Ps k` | SPD, HPB, VPB | N | N | obsolete | won't | |
| `CSI Ps SP @` · `CSI Ps SP A` | SL / SR shift columns | N | N | rare | v3 | |
| `CSI Ps ' }` · `CSI Ps ' ~` | DECIC / DECDC | N | N | rare | v3 | |
| `CSI … $ x` · `$ z` · `$ {` · `$ r` · `$ t` · `$ v` · `* x` | DECFRA, DECERA, DECSERA, DECCARA, DECRARA, DECCRA, DECSACE | N | N | rare | v3 | Rectangle editing. kitty extends DECCARA to every SGR. |
| `CSI Pi ; Pg ; Pt ; Pl ; Pb ; Pr * y` · `CSI Ps # y` | DECRQCRA / XTCHECKSUM | N | N | rare | v3 | Rectangle checksums. esctest uses them, so they help conformance testing. |
| `CSI 1 $ w` · `CSI 2 $ w` | DECRQPSR: cursor and tab reports | N | N | rare | v3 | |
| `CSI Ps $ \|` · `CSI Ps * \|` | DECSCPP / DECSNLS | N | N | rare | won't | Programs don't set Jetty's size. |
| `CSI Ps i` · `CSI ? Ps i` | MC media copy | N | N | obsolete | won't | |
| `CSI Ps x` | DECREQTPARM | N | N | obsolete | won't | |
| `CSI > Pm t` · `CSI > Pm T` | XTSMTITLE / XTRMTITLE | N | N | rare | v3 | Hex and UTF-8 title modes. |
| `CSI # S` | XTTITLEPOS | N | N | rare | v3 | |
| `CSI > Ps p` | XTSMPOINTER | N | N | rare | v3 | |
| `CSI > Ps s` | XTSHIFTESCAPE | N | N | rare | v3 | |
| `CSI > Pm e` · `CSI ? e` | XTMARGINS | N | N | rare | v3 | |
| `CSI Pm # P` · `CSI Pm # Q` · `CSI # R` | XTPUSHCOLORS, XTPOPCOLORS, XTREPORTCOLORS | N | N | rare | v3 | |
| `CSI Pm # {` · `CSI # }` · `CSI Pm # p` · `CSI # q` · `CSI … # \|` | XTPUSHSGR, XTPOPSGR (and aliases), XTREPORTSGR | N | N | rare | v3 | |
| `CSI ? Pi ; Pa ; Pv S` | XTSMGRAPHICS | Y | N | rare | v3 | Images. |
| `CSI > shape ; … SP q` | kitty multiple cursors | N | N | rare | v3 | |
| `CSI Ps SP t` · `CSI Ps SP u` | DECSWBV / DECSMBV bell volumes | N | N | obsolete | won't | |
| `CSI & u` · `CSI " v` | DECRQUPSS, DECRQDE | N | N | obsolete | won't | |
| `CSI … ' w` · `' z` · `' {` · `' \|` | DEC locator: DECEFR, DECELR, DECSLE, DECRQLP | N | N | obsolete | won't | |
| `CSI … , \|` · `, }` · `) {` | DECAC, DECATC, DECSTGLT | N | N | obsolete | won't | |
| `CSI Ps $ }` · `CSI Ps $ ~` | DECSASD / DECSSDT status line | N | N | rare | won't | |
| `CSI … SP P` · `SP Q` · `SP R` · `U` · `V` | Pages: PPA, PPR, PPB, NP, PP | N | N | obsolete | won't | |
| `CSI … SP p` · `+ p` · `+ q` · `+ r` · `* z` · `* }` · `, ~` · `4 ; Ps y` | DECSSCLS, DECSR, DECELF, DECSMKR, DECINVM, DECLFKC, DECPS, DECTST | N | N | obsolete | won't | |
| `CSI ? Ps c` · `CSI Ps ]` | Linux console cursor and setterm controls | N | N | obsolete | won't | Consume. |
| `CSI > Pl ; Pr , t` · `CSI > … b` · `CSI > M` | contour buffer capture, SBQUERY, SETMARK | N | N | rare | won't | |

## SGR

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `SGR` · `SGR 0` | Reset | Y | Y | yes | v1 | Doesn't end a hyperlink (both). |
| `SGR 1` · `SGR 2` · `SGR 3` | Bold, faint, italic | Y | Y | yes | v1 | Bold and faint can coexist. |
| `SGR 4` · `SGR 4:0` · `SGR 4:1` | Underline on / off / single | Y | Y | yes | v1 | |
| `SGR 4:2` · `4:3` · `4:4` · `4:5` | Double, curly, dotted, dashed underline | Y | Y | yes | v1 | Stored in v1; wire and renderer in v2 (decision 3). `4:6+`: single in both. |
| `SGR 5` · `SGR 6` | Slow / rapid blink | Y | I | rare | v1 | Store it; whether the renderer blinks is a separate choice. |
| `SGR 7` · `SGR 8` · `SGR 9` | Inverse, hidden, strikethrough | Y | Y | yes | v1 | |
| `SGR 21` | Double underline | P | P | rare | v1 | Both read it as "bold off"; ECMA-48 and xterm: double underline. |
| `SGR 22` · `23` · `24` · `25` · `27` · `28` · `29` | Attribute off codes | Y | Y | yes | v1 | 25 is ignored by ala (no blink flag). |
| `SGR 30`-`37` · `90`-`97` · `39` | Foreground: palette 0-15, default | Y | Y | yes | v1 | Kept as palette references, resolved at render time. |
| `SGR 40`-`47` · `100`-`107` · `49` | Background: palette 0-15, default | Y | Y | yes | v1 | |
| `SGR 38;5;n` · `38:5:n` · `48;5;n` · `48:5:n` | 256-color index, both forms | Y | Y | yes | v1 | |
| `SGR 38;2;r;g;b` · `38:2:cs:r:g:b` · `38:2::r:g:b` · `38:2:r:g:b` (and 48) | Truecolor, both forms, with or without the color-space slot | Y | Y | yes | v1 | |
| `SGR 38:0` · `38:1` · `38:3` · `38:4` (and 48) | Implementation-defined, transparent, CMY, CMYK | N | N | obsolete | v1 | Consume the right number of parameters and ignore. ala applies the leftover parameters as plain SGR codes. |
| `SGR 38:12` · `38:13` (and 48, 58) | iTerm2 light/dark dual colors | N | N | rare | v3 | |
| `SGR 58` (`;5`, `:5`, `;2`, `:2` forms) · `SGR 59` | Underline color, default | Y | Y | yes | v1 | Decision 3. |
| `SGR 53` · `SGR 55` | Overline on / off | N | N | rare | v3 | |
| `SGR 73` · `74` · `75` | Superscript, subscript, off | N | N | rare | v3 | |
| `SGR 221` · `SGR 222` | kitty: bold off, faint off | N | N | rare | v3 | |
| `SGR 10`-`20` · `26` · `50` · `51` · `52` · `54` · `60`-`65` | Fonts, Fraktur, proportional, framed, encircled, ideograms | N | N | obsolete | won't | Ignore. |
| Sub-parameters on other codes (`1:2`, `3:1`) | | I | I | — | v1 | Ignore that parameter and apply the rest. |

## ANSI modes (SM / RM)

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `SM 4` | IRM insert | Y | Y | yes | v1 | Both make every damage report full while it's set; avoid that. |
| `SM 20` | LNM newline | P | P | rare | v1 | Both store the flag but LF ignores it; VT100 User Guide: LF also does CR. |
| `SM 2` | KAM keyboard lock | N | N | obsolete | won't | |
| `SM 12` | SRM local echo | N | N | obsolete | won't | |
| `SM 3` | CRM show controls | N | N | obsolete | won't | |
| `SM 8` | BDSM bidi | N | N | rare | won't | Right-to-left text. |
| `SM 1`, `5`-`11`, `13`-`19`, `21`, `22` | Other ECMA-48 modes | N | N | obsolete | won't | DECRQM answers 0. |

## DEC private modes (DECSET / DECRST)

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `DECSET 1` | DECCKM cursor keys | Y | Y | yes | v1 | |
| `DECSET 2` | DECANM (VT52) | N | N | obsolete | won't | |
| `DECSET 3` | DECCOLM 132 columns | P | P | rare | v1 | Both reset margins, home and clear on set and reset, without changing width or requiring mode 40. Keep that, as both do. |
| `DECSET 4` | DECSCLM smooth scroll | N | N | rare | won't | Accept, no effect. |
| `DECSET 5` | DECSCNM reverse video | N | N | rare | v2 | Decision 11. |
| `DECSET 6` | DECOM origin mode | P | P | rare | v1 | rio 0.5.32 never homes (rio#2151); the fork build Jetty uses homes on set and reset; ala homes on set only. VT100 User Guide: home on set and reset. |
| `DECSET 7` | DECAWM autowrap | Y | Y | yes | v1 | |
| `DECSET 8` | DECARM autorepeat | N | N | obsolete | won't | |
| `DECSET 9` | X10 mouse | Y | N | rare | v1 | Jetty leaves it unmapped today. |
| `DECSET 10` · `30` · `35` | rxvt toolbar, scrollbar, font shifting | N | N | obsolete | won't | |
| `DECSET 12` | Cursor blink | Y | Y | yes | v1 | |
| `DECSET 13` · `14` | Blink resources (read-only) | N | N | rare | v3 | |
| `DECSET 18` · `19` | Print form feed, print extent | N | N | obsolete | won't | |
| `DECSET 25` | DECTCEM show cursor | Y | Y | yes | v1 | |
| `DECSET 38` | Tektronix mode | N | N | obsolete | won't | |
| `DECSET 40` | Allow 80/132 | N | N | rare | v3 | |
| `DECSET 41` · `42` · `43` · `44` · `46` | more(1) fix, NRCS, print modes, margin bell, logging | N | N | obsolete | won't | |
| `DECSET 45` · `1045` | Reverse wraparound | N | N | rare | v3 | |
| `DECSET 47` | Alternate screen (legacy) | N | N | rare | v1 | Decision 5. |
| `DECSET 66` | DECNKM keypad | N | N | rare | v3 | Same as DECKPAM/DECKPNM. |
| `DECSET 67` | DECBKM backarrow | N | N | rare | v3 | |
| `DECSET 69` | DECLRMM left/right margins | N | N | rare | v2 | |
| `DECSET 80` | DECSDM sixel display | Y | N | rare | v3 | Images. |
| `DECSET 95` | DECNCSM | N | N | rare | v3 | |
| `DECSET 117` | DECECM erase color | N | N | rare | v3 | |
| `DECSET 1000` | Mouse: press and release | Y | Y | yes | v1 | Mouse modes are exclusive. |
| `DECSET 1001` | Mouse: highlight tracking | N | N | obsolete | won't | |
| `DECSET 1002` | Mouse: button motion | Y | Y | yes | v1 | |
| `DECSET 1003` | Mouse: any motion | Y | Y | yes | v1 | |
| `DECSET 1004` | Focus events | Y | Y | yes | v1 | |
| `DECSET 1005` | Mouse: UTF-8 encoding | Y | Y | rare | v1 | Jetty's encoder ignores it today (workaround 6). |
| `DECSET 1006` | Mouse: SGR encoding | Y | Y | yes | v1 | |
| `DECSET 1007` | Alternate scroll | Y | Y | rare | v1 | On by default in both. |
| `DECSET 1010` · `1011` | Scroll to bottom on output / key | N | N | rare | won't | Client settings. |
| `DECSET 1014` | fastScroll | N | N | obsolete | won't | |
| `DECSET 1015` | Mouse: urxvt encoding | N | N | rare | v3 | |
| `DECSET 1016` | Mouse: SGR pixels | N | N | rare | v3 | |
| `DECSET 1020`-`1023` | Width resources (read-only) | N | N | rare | v3 | |
| `DECSET 1034` | Meta sets the eighth bit | N | N | yes | v3 | readline sends it via terminfo `smm`. Harmful under UTF-8; accept with no effect. |
| `DECSET 1035` · `1036` · `1037` · `1039` | NumLock, metaSendsEscape, Delete sends DEL, altSendsEscape | N | N | rare | v3 | Key encoding in the client. |
| `DECSET 1040` · `1041` · `1044` | Selection and clipboard resources | N | N | rare | won't | Client settings. |
| `DECSET 1042` | Urgency on bell | Y | Y | rare | v1 | Flag; the client acts on the bell. |
| `DECSET 1043` | Raise window on bell | N | N | rare | v3 | |
| `DECSET 1046` | Allow alternate screen | N | N | rare | v3 | |
| `DECSET 1047` · `1048` | Alternate screen, save cursor | N | N | rare | v1 | Decision 5. |
| `DECSET 1049` | Alternate screen with saved cursor | P | P | yes | v1 | Both overwrite the cursor saved by `ESC 7`; xterm saves to its own slot. |
| `DECSET 1050`-`1061` | Function-key modes | N | N | obsolete | won't | |
| `DECSET 1070` | Private sixel color registers | Y | N | rare | v3 | Images. |
| `DECSET 2001`-`2003` · `2005` · `2006` | Readline mouse and paste modes | N | N | rare | won't | |
| `DECSET 2004` | Bracketed paste | Y | Y | yes | v1 | |
| `DECSET 2026` | Synchronized output | Y | P | yes | v1 | ala buffers bytes unparsed, and only the exact 8-byte reset ends it. rio keeps parsing and holds presentation. Engine behavior "Synchronized updates". |
| `DECSET 2027` | Grapheme clustering | Y | N | rare | v2 | Decision 4. rio defaults it on; Jetty turns it off. |
| `DECSET 2028` | Line reflow | N | N | rare | v3 | |
| `DECSET 2029` · `2030` | Passive mouse, selection reports | N | N | rare | v3 | |
| `DECSET 2031` | Theme change notifications | N | N | yes | v2 | |
| `DECSET 2034` | Semantic block query | N | N | rare | won't | |
| `DECSET 2048` | In-band resize reports | N | N | rare | v3 | |
| `DECSET 5522` | kitty paste events | N | N | rare | v3 | |
| `DECSET 7727` | Application escape key | N | N | rare | v3 | |
| `DECSET 8452` | Sixel cursor to the right | Y | N | rare | v3 | Images. |
| `DECSET 9001` | win32-input-mode | N | N | rare | v3 | With the Windows port. |
| `DECSET 34`, `60`, `61`, `64`, `68`, `73`, `81`, `96`-`116` | VT510/VT520 hardware modes | N | N | obsolete | won't | DECRQM answers 0. |

## OSC

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `OSC 0` · `OSC 2` | Set title | P | Y | yes | v1 | rio drops titles over 255 bytes or with invalid UTF-8 (#109). Engine: truncate, replace invalid bytes. Empty: reset to the default title. |
| `OSC 1` | Set icon name | N | N | yes | v1 | Decision 13. |
| `OSC 3` | Set X property | N | N | obsolete | won't | |
| `OSC 4 ; c ; spec` | Set palette entry | Y | Y | yes | v2 | Jetty ignores palette changes today. Specs: `#rgb`…, `rgb:h/h/h`; X11 names: v3. |
| `OSC 4 ; c ; ?` | Query palette entry | Y | Y | yes | v2 | Reply uses the query's terminator. |
| `OSC 4 ; -1` · `-2` | iTerm2 fg/bg through OSC 4 | N | N | rare | v3 | |
| `OSC 5` · `OSC 6` · `OSC 105` · `OSC 106` | Special colors | N | N | rare | v3 | iTerm2's tab-color OSC 6: won't. |
| `OSC 7` | Working directory | P | N | yes | v1 | rio refuses remote hosts; Jetty passes the host on and the server takes only a local one. Typed event (workaround 1). |
| `OSC 8` | Hyperlink | Y | Y | yes | v2 | #61. rio drops a payload over 2047 bytes. Constraint: no 16-bit cap. Implemented in jetty-vt (a URI or `id` over 4096 bytes is dropped); vt-reference can't compare links yet (#255). |
| `OSC 9 ; text` | Notification | Y | N | yes | v1 | Jetty's scanner parses it today. |
| `OSC 9 ; 4 ; st ; pr` | Progress | Y | N | yes | v1 | Decision 6. |
| `OSC 9 ; 9 ; path` | ConEmu working directory | Y | N | rare | v3 | With the Windows port. |
| `OSC 9 ; 3` · `OSC 9 ; 12` | ConEmu tab title, prompt start | N | N | rare | v3 | |
| `OSC 9 ; 1` · `2` · `5` · `6` · `7` · `8` · `10` · `11` | Other ConEmu commands | N | N | obsolete | won't | Must not show as notifications; rio drops them. |
| `OSC 10` · `OSC 11` · `OSC 12` | Default fg, bg, cursor color: set and `?` query | Y | Y | yes | v2 | Chained parameters walk 10 → 11 → 12. |
| `OSC 13` · `14` · `17` · `19` | Pointer and highlight colors | N | N | rare | v3 | |
| `OSC 15` · `16` · `18` | Tektronix colors | N | N | obsolete | won't | |
| `OSC 21` | xterm DECSWT title vs kitty color control | N | N | rare | v3 | Same number, two meanings. |
| `OSC 22` | Pointer shape (and kitty push, pop, query) | I | I | rare | v3 | Both parse and do nothing. |
| `OSC 30` | Tab name (Konsole, contour) | N | N | rare | v3 | |
| `OSC 46` · `OSC 51` | Log file, Emacs | N | N | obsolete | won't | |
| `OSC 50 ; font` | Set font | N | N | rare | won't | |
| `OSC 50 ; CursorShape=N` | Konsole cursor shape | Y | Y | obsolete | v1 | |
| `OSC 52 ; Pc ; base64` | Clipboard write | Y | Y | yes | v2 | Needs a consent policy. ala allows writes by default. |
| `OSC 52 ; Pc ; ?` | Clipboard read | Y | Y | rare | v2 | Off unless the user allows it. |
| `OSC 52 ; Pc ; invalid` | Clear selection | N | N | rare | v2 | Both drop it. |
| `OSC 60` · `61` · `62` | xterm allowed-feature queries (60 is also contour fonts) | N | N | rare | v3 | |
| `OSC 66` | kitty text sizing | N | N | rare | v3 | |
| `OSC 72` | kitty drag and drop | N | N | rare | v3 | |
| `OSC 99` | kitty notifications | N | N | rare | v1 | Jetty's scanner parses it today. The `p=?` capability query: v2. |
| `OSC 104` · `110` · `111` · `112` | Reset palette entries, fg, bg, cursor color | Y | Y | yes | v2 | |
| `OSC 113` · `114` · `117` · `119` | Reset pointer and highlight colors | N | N | rare | v3 | |
| `OSC 115` · `116` · `118` | Reset Tektronix colors | N | N | obsolete | won't | |
| `OSC 133 ; A` · `B` · `C` · `D` | Shell marks: prompt, input, output, done | P | N | yes | v1 | rio: row marks and a command timer, options ignored. Jetty needs every option (workaround 1). |
| `OSC 133 ; N` · `P` | New command, prompt without a fresh line | Y | N | rare | v1 | |
| `OSC 133 ; L` · `I` | Fresh line, (kitty) | I | N | rare | v3 | |
| `OSC 133` options: `aid=`, `cl=`, `k=`, `special_key=`, `cmdline=`, `cmdline_url=`, `jetty=` | | I | N | yes | v1 | Jetty's scanner reads `jetty=` and `cmdline_url` today. |
| `OSC 633 ; A` · `B` · `C` · `D` · `E` · `P` | VS Code shell marks, command line, properties | N | N | yes | v1 | Jetty's scanner parses them today. |
| `OSC 777 ; notify ; title ; body` | Notification | Y | N | yes | v1 | Other verbs: ignore. |
| `OSC 1337 ; File=` · `MultipartFile=` · `FilePart=` · `FileEnd` | iTerm2 images and files | P | N | yes | v3 | Images. rio: inline images behind its `graphics` feature. |
| `OSC 1337 ; SetMark` · `CurrentDir=` · `RemoteHost=` · `SetUserVar=` · `ShellIntegrationVersion=` · `ClearScrollback` · `CursorShape=` | iTerm2 shell integration | N | N | rare | v3 | |
| `OSC 1337` others: profiles, colors, annotations, window geometry, Touch Bar, uploads, buttons, blocks, capabilities, … | | N | N | rare | won't | Consume. |
| `OSC 3008 ; start=` · `end=` | systemd context marks | N | N | rare | v3 | Structured "what is running" data. |
| `OSC 5113` | kitty file transfer | N | N | rare | v3 | |
| `OSC 5522` | kitty clipboard | N | N | rare | v3 | |
| `OSC 7501 ; k=v:…` | Program status report | Y | N | rare | v1 | rio: off unless enabled. Jetty's scanner parses it today. Agent CLIs emit it. |
| `OSC 7501 ; ?` | Program status query | Y | N | rare | v1 | Jetty answers it today; the reply goes out in byte order (workaround 2). |
| `OSC 21337` | iTerm2 session status | N | N | rare | v3 | |
| `OSC 30001` · `OSC 30101` | kitty color push / pop | N | N | rare | v3 | |
| `OSC 20` · `39` · `49` · `701`-`721` · `888` | rxvt-unicode and contour extensions | N | N | obsolete | won't | |
| `OSC I` · `OSC l` · `OSC L` | Sun icon file, title, icon label | N | N | obsolete | won't | |
| `OSC P` · `OSC R` | Linux console palette (no terminator) | N | N | rare | won't | Don't adopt xterm's `brokenLinuxOSC`; would swallow output. |
| Unknown or empty OSC | | I | I | — | v1 | Consume. |

## DCS, APC, PM and SOS

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `DCS $ q` for `m`, `SP q`, `r`, `s`, `" q`, `" p`, `t`, `$ \|`, `* x`, `* \|`, `> Pm m`, `> Pm f`, `> Pm t` | DECRQSS | N | N | rare | v2 | Answer for settings Jetty has. Reply codes: xterm follows the hardware (`1` valid, `0` invalid). |
| `DCS $ q` for `$ }`, `$ ~`, `) {`, `, \|`, `, }` | DECRQSS of status-line and VT525 color settings | N | N | obsolete | won't | Reply "invalid". |
| `DCS + q` | XTGETTCAP | Y | N | yes | v2 | Decision 2. rio answers 353 static names as Rio, size and colors not live. |
| `DCS + p` | XTSETTCAP | N | N | rare | v3 | |
| `DCS + Q` | XTGETXRES | N | N | rare | won't | |
| `DCS 1 $ t` · `DCS 2 $ t` | DECRSPS: restore cursor, tabs | N | N | rare | v3 | |
| `DCS = 1 s` · `DCS = 2 s` | iTerm2 synchronized update (old form) | Y | N | obsolete | v1 | Same as DECSET 2026. rio's terminfo advertises it. |
| `DCS Pa ; Pb ; Ph q` | Sixel image (raster, colors, repeat, data) | Y | N | yes | v3 | Images. rio: 1024 color registers, 4096×4096 cap. |
| `DCS Pm p` | ReGIS | N | N | obsolete | won't | |
| `DCS … {` | DECDLD soft fonts | N | N | rare | v3 | |
| `DCS … \|` · `DCS … ! u` · `DCS … ! z` · `DCS … $ p` | DECUDK, DECAUPSS, DECDMAC, DECRSTS | N | N | obsolete | won't | |
| `DCS tmux; …` · screen passthrough | Multiplexer passthrough | N | N | yes | won't | tmux unwraps it before Jetty sees it. Consume. |
| `DCS 1000 p` | tmux control mode | N | N | rare | v3 | |
| `DCS @kitty-…` · `DCS ! g` | kitty remote control, contour image protocol | N | N | rare | won't | |
| Unknown DCS | | I | I | yes | v1 | Consume to ST. |
| `APC G` (transmit, display, put, delete, query; media, compression, chunking, placement keys, Unicode placeholders) | kitty graphics | Y | N | yes | v3 | Images. rio: most of it; no animation, no relative placement. |
| `APC G a=f` · `a=a` · `a=c` | kitty animation | N | N | rare | v3 | |
| `APC 25a1` | rio glyph protocol | Y | N | — | won't | Rio-only. |
| Other APC · `PM` · `SOS` | | I | I | yes | v1 | Consume to ST. rio also ends these at BEL, ala doesn't. ECMA-48: ST only. |

## Replies

### Identification and status

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| DA1 reply `CSI ? 6x ; … c` | Primary device attributes | Y | Y | yes | v1 | rio: `?62;4;6;22;52c`; ala: `?6c`. Decision 7. |
| DA2 reply `CSI > Pp ; Pv ; 0 c` | Secondary device attributes | Y | Y | yes | v1 | Version is Jetty's. |
| DA3 reply `DCS ! \| … ST` | Unit ID | N | N | rare | v3 | |
| XTVERSION reply `DCS > \| text ST` | Name and version | Y | N | yes | v2 | Decision 2. |
| `CSI 0 n` | Status OK | Y | Y | rare | v1 | |
| `CSI r ; c R` | Cursor position | P | P | yes | v1 | Origin mode ignored by both. |
| `CSI ? r ; c ; p R` | DECXCPR | N | N | rare | v2 | |
| `CSI ? 997 ; 1\|2 n` | Theme: dark / light | N | N | yes | v2 | Reply and unsolicited under 2031. |
| `CSI ? Ps ; Pm $ y` · `CSI Ps ; Pm $ y` | DECRPM | P | P | yes | v1 | Report 3/4 for permanently set or reset modes, and the true state of every mode set. |
| `CSI ? flags u` | kitty keyboard flags | Y | P | yes | v1 | #108. |
| `ESC ] 7501 ; ? … ST` | Program status capabilities | Y | N | rare | v1 | Jetty's minimal reply today. |
| `DCS 1 $ r … ST` · `DCS 0 $ r ST` | DECRQSS replies | N | N | rare | v2 | |
| `DCS 1 + r … ST` · `DCS 0 + r … ST` | XTGETTCAP replies | Y | N | yes | v2 | |
| `CSI > Pp ; Pv m` | XTQMODKEYS reply | N | N | rare | v2 | |
| `DCS 1 $ u` · `DCS 2 $ u` | DECCIR, DECTABSR | N | N | rare | v3 | |
| `DCS Pid ! ~ xxxx ST` | DECRQCRA checksum | N | N | rare | v3 | |
| `CSI ? Pi ; Ps ; Pv S` | XTSMGRAPHICS reply | Y | N | rare | v3 | |
| `CSI Pn ; Pm # S` · `# Q` · SGR, `f`, `e` replies | XTTITLEPOS, XTREPORTCOLORS, XTREPORTSGR, XTQFMTKEYS, XTMARGINS | N | N | rare | v3 | |
| `APC G … ; OK\|ECODE ST` | kitty graphics replies | Y | N | yes | v3 | |
| Printer, UDK, keyboard, locator, macro, integrity, session status; DECREPTPARM; DECRQDE; VT52 identify; answerback | | N | N | obsolete | won't | |
| contour and iTerm2 replies (SBQUERY token, buffer capture, ReportCellSize, Capabilities, button presses) | | N | N | rare | won't | |

### Color, clipboard and OSC reports

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `OSC 4 ; c ; rgb:… ST` | Palette report | Y | Y | yes | v2 | Each 8-bit channel doubled to 4 hex digits. |
| `OSC 10` · `11` · `12 ; rgb:… ST` | Dynamic color reports | Y | Y | yes | v2 | neovim reads OSC 11 for dark/light. |
| `OSC 5` · `13`-`19 ; rgb:… ST` | Special, pointer, highlight color reports | N | N | rare | v3 | |
| `OSC 52 ; Pc ; base64 ST` | Clipboard report | Y | Y | rare | v2 | Off unless the user allows it. |
| `OSC 99 ; … p=? …` | kitty notification capabilities | N | N | rare | v2 | |
| `OSC 21` · `22` · `50` · `60`-`62` · `5113` · `5522` · `72` · `1337` reports | | N | N | rare | v3 | |

### Window reports and operations (`CSI Ps t`)

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `CSI 18 t` → `CSI 8 ; rows ; cols t` | Text area in cells | Y | Y | yes | v1 | |
| `CSI 14 t` → `CSI 4 ; h ; w t` | Text area in pixels | Y | Y | yes | v3 | Decision 14. Both hand it to the host. |
| `CSI 16 t` → `CSI 6 ; h ; w t` | Cell size in pixels | P | N | yes | v3 | Decision 14. rio prints `f32` values (`17.5`) and answers 0x0 in Jetty. |
| `CSI 14 ; 2 t` · `CSI 15 t` · `CSI 19 t` | Window pixels, screen pixels, screen cells | N | N | rare | v3 | |
| `CSI 11 t` · `CSI 13 t` · `CSI 13 ; 2 t` | Window state and position reports | N | N | rare | won't | |
| `CSI 20 t` · `CSI 21 t` | Icon label, title reports | N | N | rare | won't | Decision 10. |
| `CSI 22 ; 0\|1\|2 t` · `CSI 23 ; 0\|1\|2 t` | Push / pop title | P | P | yes | v1 | Both ignore Ps (icon vs window) and the optional slot. Depth 4096 in both. |
| `CSI 1`-`10 t` · `CSI 8 ; h ; w t` · `CSI 24+ t` | Iconify, move, resize, raise, lower, maximize, full screen, DECSLPP | N | N | rare | won't | Decision 10. Consume. |
| `CSI 48 ; rows ; cols ; ph ; pw t` | In-band resize report | N | N | rare | v3 | With DECSET 2048. |

### Input the program receives

The engine encodes all of these from host input against its current modes (design §5.3); the client sends key events,
paste text, focus changes and mouse events.

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| `CSI 200 ~ … CSI 201 ~` | Bracketed paste | I | I | yes | v1 | Neither engine wraps; the embedder does. Engine wraps. |
| Paste sanitizing | Remove a pasted paste-end marker and unsafe controls | N | N | — | v1 | Stops pasted text from ending bracketed paste early and running as typed input. |
| `CSI I` · `CSI O` | Focus in / out | I | I | yes | v1 | |
| `CSI M Cb Cx Cy` | X10/normal mouse report (and 1005 UTF-8 coordinates) | I | I | yes | v1 | Jetty encodes X10 and SGR today; 1005 missing. |
| `CSI < Pb ; Px ; Py M\|m` | SGR mouse report (1016: pixels) | I | I | yes | v1 | Pixel form v3. |
| `CSI Pb ; Px ; Py M` | urxvt mouse report | N | N | rare | v3 | |
| Cursor, function, editing and keypad keys; xterm modifier parameters | | I | I | yes | v1 | Engine, from DECCKM and DECKPAM. |
| `CSI 27 ; m ; k ~` | modifyOtherKeys report | I | I | yes | v1 | Engine, from the level it holds. |
| kitty key reports (`CSI … u` and friends) | | I | I | yes | v1 | Engine, from the flags it holds (#108). |
| `CSI k ; m u` formatOtherKeys · win32-input-mode reports | | N | N | rare | v3 | |
| Highlight tracking, DEC locator, contour passive mouse and selection reports; VT52 keys; readline mouse output | | N | N | obsolete | won't | |

## Engine behaviors

| Key | Name | rio | ala | xterm common? | Tier | Notes |
|---|---|---|---|---|---|---|
| Parser state machine | Paul Williams' DEC parser | Y | Y | — | v1 | Both are vte-derived. |
| Parameter limits | 32 params and sub-params, values saturate at 65535, ≤ 2 intermediates | Y | Y | — | v1 | Both drop a CSI that overflows, which loses long SGR strings. Consider a higher cap. |
| Private markers | `< = > ?` after the first parameter byte | Y | Y | — | v1 | Sequence ignored. |
| OSC parameters | Split on `;` | P | P | — | v1 | ala drops everything after the 16th `;`, truncating titles and URLs. rio keeps payloads whole for 0, 2, 7, 8, 9, 777. |
| String size caps | OSC, DCS, APC length | Y | P | — | v1 | rio: 64 MiB caps. ala: OSC unbounded. Cap each kind; drop over-long strings. |
| String termination | BEL, ESC `\`, CAN, SUB | P | P | — | v1 | BEL ends OSC only (rio also APC/PM/SOS). CAN/SUB must cancel without dispatch. |
| Ground fast path | Bulk ASCII and UTF-8 runs | Y | Y | — | v1 | rio: memchr for ESC, SIMD UTF-8, bulk writes by width run. Speed constraint. |
| Pending wrap | Last-column write sets it; next print wraps | Y | Y | — | v1 | Which operations clear it: check xterm. Both: LF, RI, ICH, DCH, ECH, EL keep it; CR, BS, CUF, CUB, CUP family clear it. DECSC saves it. |
| Autowrap off | | Y | Y | — | v1 | Each print overwrites the last column. |
| Wide characters | Two cells: char plus spacer | Y | Y | — | v1 | Width table: decision 15. |
| Wide char at the right edge | | Y | Y | — | v1 | With autowrap: leading spacer, then wrap. Without: both drop the char. |
| Overwriting half a wide char | | Y | P | — | v1 | Clear the other half. ala doesn't repair pairs split by ICH, DCH, ECH, EL. |
| Combining and zero-width marks | Attach to the previous cell | Y | Y | — | v1 | rio caps 64 per cell; the wire caps 16. ala attaches at column 0 to the cell under the cursor. |
| Variation selectors VS15/VS16 | | P | N | — | v1 | Without 2027 neither changes width; rio attaches them only after an emoji base. |
| Grapheme clustering (2027 on) | UAX #29 clusters | Y | N | — | v2 | Decision 4. |
| Unprintable code points | Controls, surrogates (and unassigned, per rio's docs) | Y | Y | — | v1 | Dropped. |
| Insert mode printing | | Y | Y | — | v1 | Neither repairs a wide pair pushed off the edge. |
| Character sets | G0-G3, GL, saved with DECSC | Y | Y | — | v1 | GL is not saved by DECSC (both). |
| Tab stops | Every 8; grow keeps old stops; RIS resets | Y | Y | — | v1 | |
| Scroll region (top/bottom) | | Y | Y | — | v1 | LF below the region stops at the last row. IL/DL do nothing outside it. |
| Scroll region into scrollback | Region with top row 0 | P | P | — | v1 | Decision 9. |
| Left/right margins | DECLRMM, DECSLRM | N | N | — | v2 | Affects CR, wrap, IL/DL, ICH/DCH, scrolling. |
| Background color erase | Blanks take the current background only | P | Y | — | v1 | rio: line-level blanks take the full template (rio#2152). |
| Scrollback storage | Ring with a cap; lazy growth | Y | Y | — | v1 | Memory constraint. |
| Viewport | Scrolled-back view stays put as output arrives | Y | Y | — | v1 | |
| Alternate screen | Separate grid, no scrollback, own saved cursor and kitty stack, cleared on entry | Y | Y | — | v1 | |
| Resize: rows | Grow pulls lines back from scrollback; shrink pushes them in | Y | Y | — | v1 | |
| Resize: columns | Reflow the primary screen by soft wraps; alternate screen truncates | Y | Y | — | v1 | The cursor reflows with its text; the saved cursor is only clamped. |
| Resize side effects | Region reset, tabs extended, damage full | Y | Y | — | v1 | Keep a pending synchronized update (workaround 5). |
| Minimum size | | Y | Y | — | v1 | Engine accepts 1×1. |
| Damage tracking | Per line plus a full flag | Y | Y | — | v1 | Report cursor and mode changes too (workaround 5). |
| Absolute line numbers | Stable number per line, numbering epochs | P | N | — | v1 | rio: an eviction count only. Workaround 3. |
| Text extraction | Stream and block; soft wraps joined; trailing blanks dropped; zero-width marks kept; tabs restored | Y | Y | — | v1 | Workaround 7. |
| Word and line boundaries | For double-click and keyboard selection | Y | Y | — | v1 | Design spec §7.2. Word characters are a setting. |
| Regex search over scrollback | Both directions; matches across soft wraps | Y | Y | — | v1 | Design spec §7.2. Engine, with `regex-automata`; smart case is a parameter. |
| Occupied line length | Last non-blank cell, full width if soft-wrapped | Y | Y | — | v1 | For copy and search. |
| Selection model (kinds, rotation with scrolling) | | Y | Y | — | won't | Jetty selects in the client by absolute position. |
| Vi mode, bracket and inline-char searches | | Y | Y | — | won't | Client. |
| Synchronized updates | Mode 2026 holds presentation, not parsing | Y | P | — | v1 | Deadline from a caller-supplied time; rio: 1 s, re-armed by each start. ala buffers raw bytes (2 MiB cap, 150 ms). |
| kitty keyboard stack | Per screen; overflow | P | P | — | v1 | Pick a depth and drop the oldest; no panic. |
| modifyOtherKeys level | | Y | I | — | v1 | |
| Mouse modes and encodings | One tracking mode; one encoding | Y | Y | — | v1 | Report encoding in the engine (workaround 6). |
| Title and title stack | Window title, icon name, stack depth | P | P | — | v1 | Decision 13. ala's RIS clears the title without an event. |
| Cursor shape and blink | Shape, blink flag, "unset" default | Y | Y | — | v1 | Hidden is a mode, not a shape. |
| Palette overrides | 0-255, fg, bg, cursor | Y | Y | — | v2 | Resolution stays in the client. |
| RIS contents | What a full reset resets | P | P | — | v1 | Both keep palette overrides; xterm resets them. rio also keeps the cwd and the OSC 133 timer. |
| DECSTR contents | Soft reset per VT510: modes, SGR, margins, charsets, saved cursor; screen kept | N | N | — | v1 | Decision 1. |
| DECSC contents | Position, SGR, hyperlink, charsets, pending wrap, origin mode | P | P | — | v1 | Origin mode missing in both. |
| Hyperlink storage | Id and URI per cell span | Y | Y | — | v2 | No 16-bit cap (constraint). Implemented in jetty-vt: in the interned style, collected as rows leave, capped in bytes (#255 for vt-reference). |
| Prompt row marks | OSC 133 marks kept with rows in scrollback | Y | N | — | v1 | For jumping between prompts and the command feed (design spec §7.5). They move with their rows through reflow. |
| Typed events | Title, bell, cwd, shell marks, status, notifications, progress, clipboard, colors | P | P | — | v1 | rio mixes in Rio-app events. Workaround 1. |
| Reply order | Replies in query byte order | P | P | — | v1 | Workaround 2. |
| Reply policy | Identity and which replies are on | N | N | — | v1 | Workaround 4. |
| Image placements | Anchored to absolute lines; cleared by text writes | Y | N | — | v3 | Images. Constraint: the cell model must allow them. |
| Screen dump | Visible screen or scrollback as text, or as VT | Y | N | — | v3 | Text for "open scrollback in `$EDITOR`" (v3). |
| PTY read loop, render wakeups | | Y | Y | — | won't | Jetty's server owns threads; the engine is pure. |
| Clipboard helper | System clipboard access | Y | N | — | won't | Client. |
