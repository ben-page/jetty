# 0002. egui for chrome, own wgpu renderer for the terminal grid

- Status: Accepted (throughput, idle and latency confirmed by the v0 spike and the latency gate, see ADR-0009 and ADR-0010)
- Date: 2026-12-05
- Deciders: owner, Claude session

## Context
The app must be lightweight and utilitarian, with very good performance (spec §6), multiple windows, menus and good text.

## Decision
eframe/egui draws the chrome (tabs, menus, panels, Overview). The terminal grid is drawn by our own wgpu renderer (glyph atlas, shaping, damage-driven updates) inside an egui paint callback. egui runs in reactive repaint mode.

## Alternatives considered
- iced: good text and prior art (COSMIC Terminal), but no release in a year and no menus or docking upstream. It's the fallback if the spike fails because of the toolkit.
- gpui: best text and docks, but heavier and its API is churning.
- Slint, or custom winit + wgpu: too much chrome would have to be built by hand.

## Consequences
- egui's missing ligature support only affects the chrome.
- Native menus on macOS need `muda` later.
- On Wayland, a dragged-out window can't be positioned by the app (accepted by the owner).
