use super::*;

fn start(id: u64, channel: u32) -> Value {
    json!({"id":id, "op":"stream_start", "channel":channel})
}

fn audio(id: u64, channel: u32, bytes: &[u8], finish: bool) -> Value {
    json!({"id":id,"op":"stream_append","channel":channel,
        "pcm_s16le":STANDARD.encode(bytes),"finish":finish,"behind":false})
}

fn resume(id: u64, channel: u32, bytes: &[u8]) -> Value {
    json!({"id":id,"op":"stream_resume","channel":channel,"pcm_s16le":STANDARD.encode(bytes)})
}

fn script(mut command: Command, steps: &[Value]) -> Command {
    command.args(steps.iter().map(ToString::to_string));
    command
}

fn setup(command: Command, replacement: Command) -> Models {
    let dir = tempfile::tempdir().unwrap();
    File::create(dir.path().join("model.bin")).unwrap();
    let worker = Worker::spawn(command, None)
        .unwrap()
        .with_whisper_replay(dir.path(), replacement);
    Models {
        qwen: Some(worker),
        ..Models::new()
    }
}

#[test]
fn restore_both_inputs_then_retry_only_the_outstanding_packet() {
    let fake = worker_fixture();
    let mut models = setup(
        script(
            fake("script"),
            &[
                start(1, 0),
                json!({"id":1,"started":true}),
                start(2, 1),
                json!({"id":2,"started":true}),
                audio(3, 0, &[1, 0, 2, 0], false),
                json!({"id":3,"is_final":false,"text":"a"}),
                audio(4, 1, &[255, 255], false),
                json!({"id":4,"is_final":false,"text":"b"}),
                audio(5, 0, &[], true),
            ],
        ),
        script(
            fake("script"),
            &[
                resume(6, 0, &[1, 0, 2, 0]),
                json!({"id":6,"resumed":true}),
                resume(7, 1, &[255, 255]),
                json!({"id":7,"resumed":true}),
                audio(8, 0, &[], true),
                json!({"id":8,"is_final":true,"text":"first"}),
                audio(9, 1, &[3, 0], true),
                json!({"id":9,"is_final":true,"text":"second"}),
                start(10, 0),
                json!({"id":10,"started":true}),
                audio(11, 0, &[7, 0], false),
            ],
        ),
    );
    models.stream_start_for(0).unwrap();
    models.stream_start_for(1).unwrap();
    models.stream_append_for(0, &[1, 2], false, false).unwrap();
    models.stream_append_for(1, &[-1], false, false).unwrap();
    assert_eq!(
        models.stream_append_for(0, &[], true, false).unwrap().text,
        "first"
    );
    assert_eq!(
        models.stream_append_for(1, &[3], true, false).unwrap().text,
        "second"
    );
    models.stream_start_for(0).unwrap();
    assert!(models.stream_append_for(0, &[7], false, false).is_err());
    assert_eq!(models.next_request, 11);
    assert!(models.qwen.is_none());
}

#[test]
fn a_discarded_or_completed_turn_is_never_replayed() {
    let fake = worker_fixture();
    let mut models = setup(
        script(
            fake("script"),
            &[
                start(1, 0),
                json!({"id":1,"started":true}),
                start(2, 1),
                json!({"id":2,"started":true}),
                audio(3, 0, &[4, 0], false),
                json!({"id":3,"is_final":false,"text":""}),
                json!({"id":4,"op":"stream_discard","channel":0}),
                json!({"id":4}),
                audio(5, 1, &[5, 0], true),
                json!({"id":5,"is_final":true,"text":"done"}),
                start(6, 1),
                json!({"id":6,"started":true}),
                audio(7, 1, &[6, 0], true),
            ],
        ),
        script(
            fake("script"),
            &[
                resume(8, 1, &[]),
                json!({"id":8,"resumed":true}),
                audio(9, 1, &[6, 0], true),
                json!({"id":9,"is_final":true,"text":"new"}),
            ],
        ),
    );
    models.stream_start_for(0).unwrap();
    models.stream_start_for(1).unwrap();
    models.stream_append_for(0, &[4], false, false).unwrap();
    models.stream_discard_for(0).unwrap();
    models.stream_append_for(1, &[5], true, false).unwrap();
    models.stream_start_for(1).unwrap();
    assert_eq!(
        models.stream_append_for(1, &[6], true, false).unwrap().text,
        "new"
    );
}

#[test]
fn a_failed_input_is_not_restored_when_the_other_input_disconnects() {
    let fake = worker_fixture();
    let mut models = setup(
        script(
            fake("script"),
            &[
                start(1, 0),
                json!({"id":1,"started":true}),
                start(2, 1),
                json!({"id":2,"started":true}),
                audio(3, 0, &[4, 0], false),
                json!({"id":3,"is_final":false,"text":""}),
                audio(4, 1, &[5, 0], false),
                json!({"id":4,"is_final":false,"text":""}),
                audio(5, 1, &[], true),
            ],
        ),
        script(
            fake("script"),
            &[
                resume(6, 1, &[5, 0]),
                json!({"id":6,"resumed":true}),
                audio(7, 1, &[], true),
                json!({"id":7,"is_final":true,"text":"mic"}),
            ],
        ),
    );
    models.stream_start_for(0).unwrap();
    models.stream_start_for(1).unwrap();
    models.stream_append_for(0, &[4], false, false).unwrap();
    models.stream_append_for(1, &[5], false, false).unwrap();
    models.forget_stream_audio(0);
    assert_eq!(
        models.stream_append_for(1, &[], true, false).unwrap().text,
        "mic"
    );
}

#[test]
fn only_a_disconnect_can_trigger_recovery_and_cancellation_interrupts_loading() {
    let fake = worker_fixture();
    for bad in [
        json!({"id":99}),
        json!({"id":2,"error":String::from(RpcError::Closed)}),
    ] {
        let mut models = setup(
            script(
                fake("script"),
                &[
                    start(1, 0),
                    json!({"id":1,"started":true}),
                    audio(2, 0, &[1, 0], false),
                    bad,
                ],
            ),
            fake("echo"),
        );
        models.stream_start_for(0).unwrap();
        assert!(models.stream_append_for(0, &[1], false, false).is_err());
        assert_eq!(models.next_request, 2);
        assert!(models.qwen.is_none());
    }

    let token = Arc::new(AtomicU64::new(1));
    let mut models = setup(
        script(
            fake("script"),
            &[
                start(1, 0),
                json!({"id":1,"started":true}),
                audio(2, 0, &[1, 0], false),
            ],
        ),
        fake("loading"),
    );
    models.set_cancellation(Arc::clone(&token), 1);
    models.stream_start_for(0).unwrap();
    let started = Instant::now();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        token.store(2, Ordering::Release);
    });
    assert!(models.stream_append_for(0, &[1], false, false).is_err());
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(models.qwen.is_none());
}
