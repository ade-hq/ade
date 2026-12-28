
async fn press(
    team: &mut Team,
    role: &Value,
    _account: &Account,
    launches: &mpsc::Receiver<Launch>,
) -> (Value, Launch) {
    let mut args = stop(role);
    args["session"] = json!("resume");
    let answer = team
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    println!(
        "ADE996 the press: ok {} reason {} generation {} unread after reset {}",
        answer["ok"],
        answer["error"]["details"]["reason"],
        answer["result"]["terminal"]["generation"],
        answer["result"]["unread_dispatch_after_reset"],
    );
    (ok(&answer).clone(), launches.recv_timeout(BOUND).unwrap())
}
