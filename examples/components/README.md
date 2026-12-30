# Component demos

One interactive demo for each reusable component in
[`libraries/ui`](../../libraries/ui). Each file is a module that exports a
single demo component. The demo owns its example state, drives the library
component through props, and handles its typed events. The library components
own no capabilities.

| Demo | Shows |
| --- | --- |
| [disclosure.wodget](disclosure.wodget) | A caller-owned open flag that other controls can change too |
| [accordion.wodget](accordion.wodget) | One expanded section and keyboard navigation across headings |
| [dialog.wodget](dialog.wodget) | A modal with focus restored to its trigger |
| [drawer.wodget](drawer.wodget) | A side panel with document details and a close action |
| [live-announcer.wodget](live-announcer.wodget) | Polite updates and urgent alerts for screen readers |
| [menu.wodget](menu.wodget) | Choosing a command from a menu of file actions |
| [tree-view.wodget](tree-view.wodget) | Independent selection and expansion of notebook entries |
| [form-field.wodget](form-field.wodget) | Validation computed by a pure function from the caller's state |
| [tabs.wodget](tabs.wodget) | Live orientation and activation changes, and focus requests forwarded to the host |
| [listbox.wodget](listbox.wodget) | Single and multiple selection, with revision-checked range requests |
| [menu-button.wodget](menu-button.wodget) | Actions and a checkable item whose state the caller keeps, with focus requests forwarded to the host |
| [combobox.wodget](combobox.wodget) | Filtering as you type, filling in the chosen label, loading and error states, and free text |
| [notices.wodget](notices.wodget) | A changing keyed list, actions, and notices reported beyond the visible limit |
| [selection-toolbar.wodget](selection-toolbar.wodget) | Actions enabled from caller state |
| [document-outline.wodget](document-outline.wodget) | Indenting heading levels, marking the current heading and reporting the chosen one |
| [split-pane.wodget](split-pane.wodget) | A caller-owned width changed by pointer or keyboard |
| [comment-composer.wodget](comment-composer.wodget) | Appending to a keyed list and clearing drafts with a reset generation |
| [anchored-popover.wodget](anchored-popover.wodget) | A popover anchored to an element reference, reporting why it closed |

[`theme.wodget`](theme.wodget) is a style module that every demo imports. It gives
the headless components a default look through their `ui-*` classes:

- design tokens for ground, surface and line;
- teal-deep selection on its info tint;
- ok, warn and crit notices;
- medium-weight controls at a 6px radius;
- a teal focus ring on every focusable control, and visible disabled states;
- menu and combobox popups that float over the page, a visible keyboard row,
  and check marks for checkable menu items and multiple selection;
- vertical tabs beside their panel, and a chevron on the disclosure trigger;
- styles for the comment composer, document outline, selection toolbar and
  split pane, whose library rules set only their structure.

`:root` page rules carry the light values, and a `prefers-color-scheme`
variant carries the dark values.

[`fonts.wodget`](fonts.wodget) declares Outfit Regular and Medium as compiler
font assets. Each compiled demo bundles and licenses only those two faces, and
admits them under its own `font-src 'self'` policy. A Wodget `font`
declaration is one face, so medium text names `OutfitMedium` instead of asking
`Outfit` for weight 500, which the browser would synthesize. The website's own
app declares `assets/Outfit-SemiBold.ttf` for its headings.

Outfit Regular, Medium and SemiBold are unmodified upstream static font faces
copyright 2021 The Outfit Project Authors
(https://github.com/Outfitio/Outfit-Fonts) and are distributed under the SIL
Open Font License 1.1, whose full text is [`assets/OFL.txt`](assets/OFL.txt).

| File | SHA-256 |
| --- | --- |
| `Outfit-Regular.ttf` | `df5b046d486d1b79ae185b5d4322f755ebb3c59582a4d80c5e7b5cfe5340b4f8` |
| `Outfit-Medium.ttf` | `e753a2fd2921026f4ccb3e62021bc7d2c76268346472a9a0987d7c1cd912c884` |
| `Outfit-SemiBold.ttf` | `c858989519d3733c1770ecc4ab01826070b533abc149ec225da42f441db5fca9` |
| `OFL.txt` | `916fdcb34129e58b62d12a9d27ac746bb8742bc42409521c1438521cfcea7eb5` |

Tabs and MenuButton emit `focus_requested`. Whatever hosts them must handle
that event with a focus capability that its policy grants. The website's
component library and the live demos in the
[language tour](../../docs/developers/language-tour.md) are both built from
these files. The tour quotes excerpts, and the site build fails if an excerpt
no longer matches its file. The components use the `web-uix-1` profile.
