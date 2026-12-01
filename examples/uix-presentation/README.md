# Presentation workspace

A local-only example combining UIX-04 image/font assets, UIX-13 exact currency
and date formatting, UIX-14 styling, and reusable component modules. It has no
provider capabilities. The date is explicit; it never reads the wall clock.
The illustration is deliberately synthetic rather than a company logo.

From the repository root:

```powershell
cargo run -- --target-profile=web-uix-1 compile examples/uix-presentation/app.wodget examples/uix-presentation/policy.json target/presentation-preview
cargo run -- serve target/presentation-preview 8080
```

Open the local server, change the amount and theme, resize the viewport, and use
the browser's print command. The print stylesheet hides controls and uses point
and millimeter lengths. The theme lives on the actor's own root element.

`cards.wodget` exports an exact decimal type, a font alias and a reusable card. The
card owns its image asset; callers pass typed display values. The generated
bundle includes content-addressed image/font files and the font license.

Assets are byte-identical copies of `fixtures/uix-assets/Outfit-Regular.ttf`,
`OFL.txt`, and `synthetic.webp`. That fixture directory's README records their
provenance, hashes, license and the Rust/Chromium image regeneration process.
Keeping copies here makes the example self-contained under the default project
root; no external repository or network fetch is needed to compile it.
