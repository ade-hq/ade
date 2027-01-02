//! Only the local owner sets and resets the two kept-free values (local-engines.md 11.4): every
//! role, session, `ade` caller and paired phone is refused with `owner_only`.
use super::*;
use crate::settings::{GPU_KEPT_FREE_WITH_SCREEN, GPU_KEPT_FREE_WITHOUT_SCREEN};

const KEPT_FREE: [&str; 2] = [GPU_KEPT_FREE_WITH_SCREEN, GPU_KEPT_FREE_WITHOUT_SCREEN];

/// Event: an agent short of card memory lowers the value and takes the memory the desktop needs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn roles_ade_and_a_paired_phone_set_and_reset_neither_kept_free_value() {
    use sha2::{Digest, Sha256};

    let core = start();
    let mut owner = person(&core).await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    set(&mut owner, GPU_KEPT_FREE_WITH_SCREEN, &project, json!(6)).await;

    let mut callers = Vec::new();
    for key in ["pm", "worker"] {
        let (_, process) = core.launch(&mut owner, &project, &account, key, key).await;
        callers.push(core.capability(&process).await.0);
    }
    core.db()
        .execute(
            "INSERT INTO control_sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                "lead-desk",
                project,
                "lead",
                Sha256::digest(b"c2Vzc2lvbg==").as_slice(),
                now(),
                now() + 60_000
            ],
        )
        .unwrap();
    let session = json!({"scheme":"cli-approval","proof":"c2Vzc2lvbg=="});
    let outside = json!({"scheme":"cli-approval"});
    for auth in [session, outside] {
        callers.push(core.hello(core.owner_pid, Some(auth), FEATURES).await.0);
    }
    for caller in &mut callers {
        for id in KEPT_FREE {
            for (op, args) in [
                ("settings.set", json!({"id": id, "value": 0})),
                ("settings.reset", json!({"id": id})),
            ] {
                reason(&caller.req(op, args).await, "owner_only");
            }
        }
    }

    // The fixture binds the actual LAN listener to loopback.
    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = reservation.local_addr().unwrap();
    drop(reservation);
    let listener = json!({"enabled":true,"port":address.port()});
    let lan = owner.req("lan.configure", listener).await;
    assert_eq!(ok(&lan)["state"], "listening");
    let code = ok(&owner.req("lan.pairing_code", json!({})).await)["code"].clone();
    let mut pairing = Phone::connect(address, json!({"scheme":"phone-pairing"}));
    let pair = pairing.req("device.pair", &json!({"code":code,"name":"Fixture phone"}));
    let proof = ok(&pair)["token"].clone();
    let mut phone = Phone::connect(address, json!({"scheme":"phone-session","proof":proof}));
    for id in KEPT_FREE {
        for (op, args) in [
            ("settings.set", json!({"id": id, "value": 0})),
            ("settings.reset", json!({"id": id})),
        ] {
            reason(&phone.req(op, &args), "owner_only");
        }
    }

    assert_eq!(
        read(&mut owner, GPU_KEPT_FREE_WITH_SCREEN, &project).await,
        (json!(6), true)
    );
    assert_eq!(
        read(&mut owner, GPU_KEPT_FREE_WITHOUT_SCREEN, &project).await,
        (json!(1), false)
    );
}
