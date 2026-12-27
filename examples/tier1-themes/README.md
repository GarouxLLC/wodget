# Themes and CSS Transitions (`examples/tier1-themes`)

Demonstrates `libraries/themes/` applied to reusable components from `libraries/ui/`, compiled under `--target-profile=web-uix-1`.

## Theme Modules (`libraries/themes/`)

- `tokens.wodget` — Base `--w-*` CSS custom property contract, layout classes (`.w-card`, `.w-btn`, `.w-badge`, `.w-pill`, `.w-divider`, focus rings), and rules for `libraries/ui` `.ui-*` components.
- `fonts.wodget` — Bundled SIL OFL 1.1 `Outfit` faces (`Outfit`, `OutfitMedium`, `OutfitSemiBold`) emitted as self-hosted `@font-face` rules under `font-src 'self'`.
- `corollary.wodget` (`.theme-corollary`) — Default light and dark palette (`#f4f6f4` ground, `#262b26` graphite, `#12786a` teal, `#5a2fd0` violet, `#9a7325` ochre) with bundled Outfit fonts.
- `uswds.wodget` (`.theme-uswds`) — Palette and sizing modeled on U.S. Web Design System 3.x (`#005ea2` primary blue, `#162e51` dark navy header, `#1b1b1b` text, 3px `#2491ff` focus rings, 4px border radius).
- `monolith.wodget` (`.theme-monolith`) — Monochrome palette with rounded pill buttons, segmented tabs, and 1px borders.
- `atelier.wodget` (`.theme-atelier`) — Warm light surfaces with Georgia serif headings and green, amber, and red status colors.
- `obsidian.wodget` (`.theme-obsidian`) — Dark surface palette with layered neutral backgrounds and teal and indigo accent states.
- `motion.wodget` — CSS transition and keyframe classes (`w-enter-fade`, `w-enter-rise`, `w-pop-reveal`, `w-badge-pop`, `w-shake-error`, `w-pulse-ok`, `w-lift-card`, `w-shimmer`) with `@media (prefers-reduced-motion: reduce)` fallbacks.

## Commands

```text
cargo run --locked -- --root . --target-profile=web-uix-1 check examples/tier1-themes/app.wodget examples/tier1-themes/policy.json
cargo run --locked -- --root . --target-profile=web-uix-1 compile-wasm examples/tier1-themes/app.wodget examples/tier1-themes/policy.json dist/tier1-themes
```
