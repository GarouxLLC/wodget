use super::*;
#[test]
fn review_bundles() {
    use transfer_runtime::Path;
    for path in [Path::WebSes, Path::Shared, Path::Immediate, Path::Staged] {
        let assets = bundle::review(path, false);
        assert!(
            std::str::from_utf8(&assets["/"].1)
                .unwrap()
                .contains("frame-src https://documents.wodget.test")
        );
    }
}
