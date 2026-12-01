# Anchor fixtures

The small IFC files are rejected with TYPE by
tests/document_anchors.rs: anchor data/state/derive/function/action/container
uses and an unsupported host target. Positive component/slot, option-target,
cycle, feature and flow cases live in that test suite.

reader-base.ifc is the pre-anchor document-interaction source, frozen at 265f061.
Isolated anchor-lowering fixtures and the explicit no-anchor-runtime baseline test
use it to keep their feature expectations meaningful. Reader behavior/flow and
Chromium journeys compile the maintained modular example. The maintained example is
examples/document-interaction.wodget and imports libraries/ui/anchored-popover.ifc;
document_anchors_reusable_reader_sample_independent_close exercises it in Chromium.

All data is synthetic/local. These fixtures are test evidence, not proofs.
