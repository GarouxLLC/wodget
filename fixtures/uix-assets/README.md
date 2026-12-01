# Presentation asset fixtures

`Outfit-Regular.ttf` is an unmodified copy of the static Outfit Regular font.
Copyright 2021 The Outfit Project Authors. Distribution includes the complete
SIL Open Font License 1.1 in `OFL.txt`. Upstream project:
https://github.com/Outfitio/Outfit-Fonts

The fixture is used for local compiler/browser tests, not fetched at runtime.
Captured SHA-256 digests:

- Outfit-Regular.ttf: `df5b046d486d1b79ae185b5d4322f755ebb3c59582a4d80c5e7b5cfe5340b4f8`
- OFL.txt: `c676351bf8576b9aba743cd5eaa8c0e7ee0d51f805d720447b4df4ddb6a2e416`

The milestone's asset manifest will record content digests and license references.
Parser-only synthetic byte fixtures live in the Rust unit tests and do not claim
to be valid decoded images/fonts. Browser decoder fixtures are tracked separately.

`RobotoMono-Regular.woff2` is an unmodified copy of the static v5 Latin
Roboto Mono webfont (`roboto-mono-v5-latin-regular.woff2`). The matching packaged
TTF's name table identifies "Copyright 2015 Google Inc. All Rights Reserved.",
version "2.000985; 2015; ttfautohint (v1.3)", and the Apache 2.0 license URL.
`RobotoMono-LICENSE.txt` retains the complete license from
https://www.apache.org/licenses/LICENSE-2.0.txt. This is the static v5 Latin fixture,
not a claim about the license or structure of later Roboto Mono releases.

- RobotoMono-Regular.woff2: `e432bb825ca3e0267d628fadb6a8ca63b0cca3fc7345f15c7f080f7a8b82165e`
- RobotoMono-LICENSE.txt: `cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30`

`synthetic.jpg` and `synthetic.webp` contain only two solid rectangles: red on the
left and blue on the right of a 16×12 canvas. They were generated locally by
Chromium 156 using `canvas.toDataURL(mime, 0.9)`. No external image or personal data
is used. The Rust browser driver records regeneration candidates with:

```text
cargo test --test browser uix_assets_fixture_encoder_records -- --ignored --test-threads=1 --nocapture
```

The run's `result.html` contains base64 candidates in `synthetic-image-candidates`,
along with encoder/version and dimensions. The test never overwrites repository
fixtures. Encoder bytes may change across browser versions; review and explicitly
adopt candidates before changing these pins. Actual decoding, dimensions and
representative pixels are checked separately against the committed bytes.

- synthetic.jpg: `7623ba2b7ea4dffbbd7c4aaad065f2b3219812b6fb6e2d12aae6a96354ef48ca`
- synthetic.webp: `6abec18bb1770f147b4caf7fc013d9f1dff6474abad256742b0aeb5f37ad72ec`
