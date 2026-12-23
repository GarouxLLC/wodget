#[test]
fn receipt_follows_delivery_and_precedes_dispatch() {
    let source = super::MOUNT_HYDRATE_MID;
    let delivery = source.find("res.rc !== 0").unwrap();
    let consumed = source
        .find("consumed.push(")
        .expect("missing delivery evidence");
    let hydrated = source.find("applyFrame(hydrateRes.out").unwrap();
    let confirm = source.find("confirmReplay(").expect("missing receipt");
    let dispatch = source.find("dispatchEffects(deferredEffects").unwrap();
    assert!(delivery < consumed && consumed < hydrated && hydrated < confirm && confirm < dispatch);
}
