
async fn press(
    team: &mut Team,
    role: &Value,
    account: &Account,
    launches: &mpsc::Receiver<Launch>,
) -> (Value, Launch) {
    team.resume_with_full_limit_confirmation(role, account, launches)
        .await
}
