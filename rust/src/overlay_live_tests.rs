use super::*;
use std::time::Instant;

fn setup() -> (MapSession, Receiver<Request>, Overlay) {
    let (session, requests) = MapSession::channel(
        Layers::default(),
        "first".into(),
        Display::default().into(),
        Arc::default(),
    );
    let overlay = session.style(Overlay::preset(Metric::Script)).unwrap();
    (session, requests, overlay)
}

#[test]
fn map_approval_is_bound_to_the_script_layers_and_window() {
    let (session, requests, overlay) = setup();
    let style = Overlay::parse(Metric::Script, "-200", "100", Some((0.0, 1.0))).unwrap();
    assert!(overlay.restyle_map(style.clone(), "second").is_none());
    let changed = overlay.restyle_map(style, "first").unwrap();
    assert_eq!(changed.low, -200);
    assert!(session.owns(&changed));
    assert!(!session.owns(&Overlay::preset(Metric::Script)));
    let other = Layers::standard(Path::new("other"));
    let err = changed.read_layers(&other, Region(0, 0)).unwrap_err();
    assert!(err.to_string().contains("different dimension"));
    assert!(requests.try_recv().is_err());
    let progress = session.0.stop.clone();
    drop(session);
    assert!(progress.cancelled());
    assert!(
        changed
            .read_layers(&Layers::default(), Region(0, 0))
            .is_err()
    );
    assert!(requests.try_recv().is_err());
}

#[test]
fn zoom_cancels_a_waiter_and_a_later_tile_can_reuse_the_same_session() {
    let (session, requests, overlay) = setup();
    let trigger = Progress::default();
    thread::scope(|pool| {
        let read = pool.spawn(|| {
            overlay.read_scoped(
                &Layers::default(),
                Region(-1, 0),
                Scope {
                    progress: Some(&trigger),
                    preview: true,
                    ..Default::default()
                },
            )
        });
        let old = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        trigger.cancel();
        assert!(read.join().unwrap().is_err());
        assert!(old.wanted.upgrade().is_none());
        assert!(!session.stopped());
        let next = pool.spawn(|| overlay.read_layers(&Layers::default(), Region(2, -1)));
        let request = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(request.region, Region(2, -1));
        assert!(request.chunks.is_none());
        request.reply.send(Ok(Box::new([-17; 1024]))).unwrap();
        assert_eq!(next.join().unwrap().unwrap()[33], -17);
    });
}

#[test]
fn closing_a_session_releases_readers_even_with_a_saturated_queue() {
    let (session, requests, overlay) = setup();
    thread::scope(|pool| {
        let mut readers = Vec::new();
        for n in 0..16 {
            let overlay = &overlay;
            readers.push(pool.spawn(move || overlay.read_layers(&Layers::default(), Region(n, 0))));
        }
        let _in_flight = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        let start = Instant::now();
        drop(session);
        for reader in readers {
            assert!(reader.join().unwrap().is_err());
        }
        assert!(start.elapsed() < Duration::from_secs(3));
        assert!(requests.try_iter().count() <= 8);
    });
}

#[test]
fn explicit_cancellation_of_a_selection_operation_stops_the_live_runtime() {
    let (session, requests, overlay) = setup();
    let trigger = Progress::default();
    let mut selected = Mask::default();
    selected.set(7, true);
    thread::scope(|pool| {
        let read = pool.spawn(|| {
            overlay.read_scoped(
                &Layers::default(),
                Region(0, 0),
                Scope {
                    chunks: Some(&selected),
                    progress: Some(&trigger),
                    ..Default::default()
                },
            )
        });
        let request = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(request.chunks, Some(selected));
        trigger.cancel();
        assert!(read.join().unwrap().is_err());
        assert!(session.stopped());
    });
}
