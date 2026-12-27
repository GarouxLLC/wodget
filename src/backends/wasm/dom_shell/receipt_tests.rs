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

#[test]
fn per_actor_receipt_follows_delivery_and_precedes_dispatch() {
    let source = super::MOUNT_HYDRATE_PER_ACTOR;
    let store_delivery = source
        .find("hydration store_update failed")
        .expect("missing store_update delivery check");
    let store_consumed = source[store_delivery..]
        .find("consumed.push(")
        .map(|off| store_delivery + off)
        .expect("missing store_update delivery evidence");
    let effect_delivery = source
        .find("hydration replay delivery failed")
        .expect("missing effect delivery check");
    let effect_consumed = source[effect_delivery..]
        .find("consumed.push(")
        .map(|off| effect_delivery + off)
        .expect("missing effect delivery evidence");
    let hydrated = source
        .find("applyFrameForActor(r, hydrateRes.out")
        .expect("missing per-actor hydrate frame");
    let confirm = source
        .find("confirmReplay(receipt)")
        .expect("missing per-actor receipt confirmation");
    let dispatch = source
        .find("dispatchEffects(batch, null)")
        .expect("missing per-actor deferred dispatch");
    assert!(store_delivery < store_consumed && store_consumed < effect_delivery);
    assert!(
        effect_delivery < effect_consumed
            && effect_consumed < hydrated
            && hydrated < confirm
            && confirm < dispatch
    );
}

#[test]
fn confirm_replay_rejects_non_hydration_paths() {
    let tail = super::MOUNT_HYDRATE_TAIL;
    assert!(tail.contains("if (hostEnv.confirmReplay) throw new Error('SSR context rejected');"));
    assert!(
        tail.contains("if (hostEnv.confirmReplay) throw new Error('SSR hydration unavailable');")
    );
    assert!(tail.contains("if (hostEnv.confirmReplay) throw new Error('SSR document required');"));
}
