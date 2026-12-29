use super::*;

struct Resume {
    core: Core,
    owner: Client,
    account: Account,
    vendor: Vendor,
    args: Value,
}

impl Resume {
    async fn new(saved: bool) -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let (account, _, _) = agy(&core, &mut owner).await;
        let vendor = Vendor::install(&core);
        let first = owner
            .mutation(
                "agent.start",
                json!({
                    "project_id":project, "role":{"key":"worker","title":"worker"},
                    "client":"antigravity", "account_id":account.id, "model":MODEL,
                    "cwd":{"kind":"project"}, "control":{"set":"worker"}
                }),
                Uuid::now_v7(),
            )
            .await;
        let first = ok(&first);
        vendor.launches.recv_timeout(BOUND).unwrap();
        super::super::super::unseen_payer::has_a_session(&core, &account, &first["terminal"]).await;
        ok(&owner
            .mutation("agent.stop", stop(first), Uuid::now_v7())
            .await);
        if !saved {
            core.db()
                .execute(
                    "DELETE FROM role_accounts WHERE role_id = ?1",
                    [first["role"]["id"].as_str().unwrap()],
                )
                .unwrap();
        }
        plan(&core, &project, &[(&account, None)], &[], false);
        age_antigravity_reading(&core, &account);
        let mut args = stop(first);
        args["session"] = json!("resume");
        Self {
            core,
            owner,
            account,
            vendor,
            args,
        }
    }

    fn unknown_sign_in(&self) {
        self.core.db().execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'unknown') WHERE id = ?1",
            [&self.account.id],
        ).unwrap();
    }

    fn full(&mut self) {
        let db = self.core.db();
        let raw: String = db
            .query_row(
                "SELECT reading FROM account_readings WHERE account_id = ?1",
                [&self.account.id],
                |row| row.get(0),
            )
            .unwrap();
        let mut reading: Value = serde_json::from_str(&raw).unwrap();
        reading["verdict"] = json!("full");
        for window in reading["windows"].as_array_mut().unwrap() {
            window["used_percent"] = json!(100);
            window["reached"] = json!(true);
            window["resets_at"] = json!(timestamp(now() + FIVE_HOURS));
        }
        db.execute(
            "UPDATE account_readings SET reading = ?1 WHERE account_id = ?2",
            params![reading.to_string(), self.account.id],
        )
        .unwrap();
        self.args["by_plan"] = json!(true);
    }

    async fn press(&mut self) -> Value {
        self.owner
            .mutation("agent.relaunch", self.args.clone(), Uuid::now_v7())
            .await
    }
}

async fn resumes_with_the_gate_proof(full: bool) {
    let mut case = Resume::new(false).await;
    if full {
        case.full();
    } else {
        case.unknown_sign_in();
    }
    let before = case.vendor.questions.load(Ordering::Acquire);
    let result = case.press().await;
    assert_eq!(
        case.vendor.questions.load(Ordering::Acquire),
        before + 1,
        "{result}"
    );
    assert_eq!(
        result["ok"], true,
        "the gate's reading proves this subscription: {result}"
    );
    assert_account(ok(&result), &case.account);
    case.vendor.pinned();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_resume_keeps_the_proof_from_an_unknown_sign_in() {
    resumes_with_the_gate_proof(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_plan_resume_keeps_the_proof_from_a_stale_full_reading() {
    resumes_with_the_gate_proof(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_resume_without_a_gate_proof_stays_refused() {
    let mut case = Resume::new(false).await;
    case.unknown_sign_in();
    case.vendor.silent.store(true, Ordering::Release);
    let before = case.vendor.questions.load(Ordering::Acquire);
    let result = case.press().await;
    assert_eq!(
        case.vendor.questions.load(Ordering::Acquire),
        before + 1,
        "{result}"
    );
    assert_eq!(
        result["ok"], false,
        "a silent quota read cannot prove this subscription: {result}"
    );
    assert!(case.vendor.launches.try_recv().is_err());
}

mod consent;
