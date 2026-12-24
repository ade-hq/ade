use ade_platform::fake::{FakeConfig, platform};

use super::*;

/// The person's own OpenCode folder starts no role, whatever else is true of the account. Every
/// other client starts in the person's own folder.
#[test]
fn only_opencode_refuses_the_persons_own_folder() {
    let temp = tempfile::tempdir().unwrap();
    let (platform, _) = platform(FakeConfig::new(temp.path())).unwrap();
    let paths = platform.paths.as_ref();
    for client in AccountClient::REGISTERED {
        for location in [
            HomeLocation::ClientDefault,
            HomeLocation::Ade,
            HomeLocation::Elsewhere,
        ] {
            let home = Home {
                path: temp.path().to_str().unwrap().into(),
                canonical: paths.canonicalize(temp.path()).unwrap(),
                file_id: paths.file_id(temp.path()).unwrap(),
                location,
            };
            let kind = AccountKind::Subscription;
            let mut account = new_account(client, "Synthetic".into(), kind, home, 0).account;
            let own = (client == AccountClient::OpenCode2
                && location == HomeLocation::ClientDefault)
                .then_some("own_home");
            assert_eq!(unusable_reason(&account), own, "{client:?} {location:?}");
            account.home.state = HomeState::Missing;
            let gone = own.or(Some("home_missing"));
            assert_eq!(unusable_reason(&account), gone, "{client:?} {location:?}");
        }
    }
}
