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
