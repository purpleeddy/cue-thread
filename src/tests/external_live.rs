//! Opt-in end-to-end check after speech recognition. No capture, personal
//! captions, history or saved preferences. At most two CLI turns per run.
use super::*;

fn rows(app: &App) -> Value {
    json!(app.pipeline.captions.views())
}

fn command(app: &mut App, events: &Sender<Event>, body: Value) {
    let request: Request = serde_json::from_value(body).unwrap();
    app.handle(Event::Ui(request), events, Instant::now());
}

fn await_reply(app: &mut App, tx: &Sender<Event>, rx: &Receiver<Event>, automatic: bool) {
    let until = Instant::now() + Duration::from_secs(55);
    loop {
        if let Ok(event) = rx.recv_timeout(Duration::from_millis(40)) {
            assert!(matches!(event, Event::External(_)));
            app.handle(event, tx, Instant::now());
            break;
        }
        if automatic {
            assert!(
                app.pipeline.pump(Instant::now()).is_none(),
                "CLI response missed live deadline"
            );
        }
        assert!(Instant::now() < until, "CLI response missing");
    }
    let state = app.pipeline.chooser.view();
    assert!(
        state["connection_error"].is_null(),
        "{}",
        state["connection_error"]["message"]
    );
    assert!(state["notice"] == "", "{}", state["notice"]);
}

#[test]
#[ignore = "Two actual CLI requests. Requires an explicitly selected signed-in model and installed local models"]
fn manual_then_automatic() {
    let id = std::env::var("CUETHREAD_TEST_TRANSLATOR").expect("provider:model");
    let (provider, _) = id.split_once(':').unwrap();
    assert!(Provider::parse(provider).is_some());
    let (tx, rx) = mpsc::channel();
    let (local, jobs) = mpsc::channel();
    let active = Arc::default();
    let mut app = App::new(
        Arc::clone(&active),
        mpsc::channel().0,
        local,
        mpsc::sync_channel(1).0,
        Arc::new(Silent),
        Models::new(),
    );
    app.model_view.details = crate::setup::report(Vec::new()).unwrap();
    app.pipeline.chooser.inventory(&app.model_view.details);
    assert!(
        !app.pipeline.chooser.view()["local"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    app.model_view.hy = true;
    app.model_view.qwen = true;
    app.pipeline.phase = Phase::Live;
    app.pipeline.translation_warm = true;
    app.pipeline.speaker_timeline = false;
    app.pipeline.chooser.external.install(tx.clone());
    let scan = rx.recv_timeout(Duration::from_secs(15)).unwrap();
    assert!(matches!(scan, Event::TranslationProviders(_)));
    app.handle(scan, &tx, Instant::now());
    command(
        &mut app,
        &tx,
        json!({"type":"connect_translation","provider":provider,"enabled":true}),
    );
    assert_eq!(app.pipeline.chooser.view()["connecting"], provider);
    await_reply(&mut app, &tx, &rx, false);
    let model = app
        .pipeline
        .chooser
        .choices()
        .find(|item| item.id == id)
        .unwrap();
    let effort = if model.efforts.iter().any(|e| e == "medium") {
        "medium"
    } else {
        assert!(model.efforts.is_empty());
        ""
    };
    let select = |app: &mut App, automatic| {
        let version = app.pipeline.chooser.view()["consent_version"].clone();
        command(
            app,
            &tx,
            json!({"type":"select_translation", "id":id, "effort":effort,
            "confirmed":true, "automatic":automatic,"consent_version":version}),
        );
        let selected = app.pipeline.chooser.view();
        assert_eq!(selected["selected"], id);
        assert_eq!(selected["automatic"], automatic);
    };
    let serial = |app: &App| {
        app.pipeline
            .chooser
            .external
            .worker
            .as_ref()
            .unwrap()
            .current
            .load(Ordering::Acquire)
    };
    select(&mut app, false);
    let baseline = serial(&app);
    let writer = tx.clone();
    let translator =
        thread::spawn(move || translation::translate(Models::new(), jobs, writer, active));
    for (number, text) in [
        (1, "The meeting starts at noon."),
        (2, "Please send me the schedule by Friday."),
    ] {
        speak(&mut app.pipeline, number, text, true, Instant::now());
        let job = app.pipeline.pump(Instant::now()).unwrap();
        assert_eq!(job.id, number);
        let event = rx.recv_timeout(Duration::from_secs(60)).unwrap();
        assert!(matches!(event, Event::Translation { .. }));
        app.handle(event, &tx, Instant::now());
        assert_eq!(serial(&app), baseline);
    }
    let before = rows(&app);
    for row in before.as_array().unwrap() {
        assert_eq!(row["status"], "final", "{}", row["reason"]);
        assert!(!row["korean"].as_str().unwrap().is_empty());
        assert_eq!(row["reviewed_by"], "");
    }
    let start = Instant::now();
    command(
        &mut app,
        &tx,
        json!({"type":"review_translation","id":id,
        "caption":before[1]["id"], "version":before[1]["review_version"], "confirmed":true}),
    );
    assert_eq!(app.pipeline.chooser.view()["reviewing"], before[1]["id"]);
    await_reply(&mut app, &tx, &rx, false);
    let manual = rows(&app);
    assert_eq!(manual[0], before[0]);
    assert_eq!(manual[1]["reviewed_by"], id);
    assert_eq!(manual[1]["status"], "final");
    assert_eq!(serial(&app), baseline + 1);
    println!(
        "MANUAL {}",
        json!({"id":id,"effort":effort,"ms":start.elapsed().as_millis(),"before":before,"after":manual})
    );

    app.pipeline.elapsed_ms = 5500;
    select(&mut app, true);
    let now = Instant::now();
    speak(&mut app.pipeline, 3, "The train leaves", false, now);
    assert!(
        app.pipeline
            .pump(now + Duration::from_millis(500))
            .is_none()
    );
    assert_eq!(serial(&app), baseline + 1);
    let start = Instant::now();
    speak(
        &mut app.pipeline,
        3,
        "The train leaves in 15 minutes.",
        true,
        start,
    );
    let pending = rows(&app);
    assert_eq!(pending[2]["korean"], "");
    assert_eq!(app.pipeline.chooser.view()["reviewing"], pending[2]["id"]);
    assert!(app.pipeline.pump(start).is_none());
    await_reply(&mut app, &tx, &rx, true);
    let automatic = rows(&app);
    assert_eq!(automatic[0], before[0]);
    assert_eq!(automatic[1], manual[1]);
    assert_eq!(automatic[2]["reviewed_by"], id);
    assert_eq!(automatic[2]["status"], "final");
    assert!(automatic[2]["korean"].as_str().unwrap().contains("15"));
    assert_eq!(automatic[2]["revised"], false);
    assert!(app.pipeline.pump(Instant::now()).is_none());
    assert_eq!(serial(&app), baseline + 2);
    println!(
        "AUTOMATIC {}",
        json!({"id":id,"effort":effort,"ms":start.elapsed().as_millis(),"pending":pending[2],"after":automatic[2]})
    );
    drop(app);
    translator.join().unwrap();
}
