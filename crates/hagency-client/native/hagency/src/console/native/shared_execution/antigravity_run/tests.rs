use super::*;

#[tokio::test]
async fn agy_expired_approval_is_unanswered_and_never_grants_authority() {
    use claude_turn::ToolAnswer;
    let timeout = tokio::time::timeout(Duration::ZERO, std::future::pending()).await;
    assert_eq!(approval_answer(timeout), ToolAnswer::Unanswered);
    let expired = failure(409, "approval_expired");
    assert_eq!(approval_answer(Ok(Err(expired))), ToolAnswer::Unanswered);
    let changed = failure(409, "approval_request_changed");
    assert_eq!(approval_answer(Ok(Err(changed))), ToolAnswer::Deny);
    assert_eq!(approval_answer(Ok(Ok(false))), ToolAnswer::Deny);
    assert_eq!(approval_answer(Ok(Ok(true))), ToolAnswer::Allow);
}

#[tokio::test(start_paused = true)]
async fn agy_idle_timer_resets_only_on_native_progress() {
    let (send, receive) = watch::channel(tokio::time::Instant::now());
    let waiting = idle_expired(receive, Duration::from_millis(1000));
    tokio::pin!(waiting);
    for _ in 0..5 {
        tokio::select! {
            _ = &mut waiting => panic!("progress was ignored"),
            _ = tokio::time::sleep(Duration::from_millis(900)) => {}
        }
        send.send_replace(tokio::time::Instant::now());
    }
    waiting.await;
}

#[tokio::test(start_paused = true)]
async fn default_deadline_ends_on_silence_or_after_twelve_hours() {
    let began = tokio::time::Instant::now();
    let (_send, silent) = watch::channel(began);
    assert_eq!(
        default_turn_deadline(silent).await.code,
        "shared_turn_idle_reached"
    );
    assert_eq!(began.elapsed(), Duration::from_secs(3600));

    let began = tokio::time::Instant::now();
    let (send, receive) = watch::channel(began);
    let waiting = default_turn_deadline(receive);
    tokio::pin!(waiting);
    let error = loop {
        tokio::select! {
            error = &mut waiting => break error,
            _ = tokio::time::sleep(Duration::from_secs(1800)) => {
                send.send_replace(tokio::time::Instant::now());
            }
        }
    };
    assert_eq!(error.code, "shared_turn_duration_reached");
    assert_eq!(began.elapsed(), Duration::from_secs(12 * 3600));
}
