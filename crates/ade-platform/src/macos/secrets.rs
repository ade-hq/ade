//! Generic passwords in the file-based login keychain (contract 6).

use std::path::PathBuf;
use std::ptr;
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread;
use std::time::Instant;

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef, CFMutableDictionary};
use core_foundation::string::{CFString, CFStringRef};
use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use security_framework::os::macos::keychain::SecKeychain;
use zeroize::Zeroizing;

use crate::portable::names::SECRET_SERVICE;
use crate::{
    Interaction, NativeContext, OsCode, PROMPT_BOUND, PlatformError, SecretKey, SecretList,
    SecretStore, SecretStoreState, SecretValue,
};

// security-framework's high-level options cannot apply these keys to all four SecItem operations.
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecClass: CFStringRef;
    static kSecClassGenericPassword: CFStringRef;
    static kSecAttrService: CFStringRef;
    static kSecAttrAccount: CFStringRef;
    static kSecAttrLabel: CFStringRef;
    static kSecValueData: CFStringRef;
    static kSecUseDataProtectionKeychain: CFStringRef;
    static kSecUseKeychain: CFStringRef;
    static kSecMatchSearchList: CFStringRef;
    static kSecUseAuthenticationUI: CFStringRef;
    static kSecUseAuthenticationUIFail: CFStringRef;
    static kSecUseAuthenticationContext: CFStringRef;
    static kSecReturnData: CFStringRef;
    static kSecReturnAttributes: CFStringRef;
    static kSecMatchLimit: CFStringRef;
    static kSecMatchLimitAll: CFStringRef;

    fn SecItemAdd(query: CFDictionaryRef, result: *mut CFTypeRef) -> i32;
    fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> i32;
    fn SecItemDelete(query: CFDictionaryRef) -> i32;
    fn SecItemUpdate(query: CFDictionaryRef, updates: CFDictionaryRef) -> i32;
    fn SecKeychainGetStatus(keychain: CFTypeRef, status: *mut u32) -> i32;
}

#[link(name = "LocalAuthentication", kind = "framework")]
unsafe extern "C" {}

const USER_CANCELED: i32 = -128;
const NOT_AVAILABLE: i32 = -25291;
const NO_SUCH_KEYCHAIN: i32 = -25294;
const INVALID_KEYCHAIN: i32 = -25295;
const DUPLICATE_ITEM: i32 = -25299;
const ITEM_NOT_FOUND: i32 = -25300;
const INTERACTION_NOT_ALLOWED: i32 = -25308;
const UNLOCKED: u32 = 1;
const WHAT: &str = "macOS login keychain";
static PROMPT_GATE: RwLock<()> = RwLock::new(());
static BACKGROUND_CALL: Mutex<()> = Mutex::new(());

type Query = CFMutableDictionary<CFString, CFType>;

pub(crate) fn secret_store(
    _ctx: &Arc<NativeContext>,
) -> Result<Arc<dyn SecretStore>, PlatformError> {
    let path = super::paths::user_home()
        .ok()
        .map(|home| home.join("Library/Keychains/login.keychain-db"));
    Ok(Arc::new(LoginKeychain { path }))
}

#[derive(Clone)]
struct LoginKeychain {
    path: Option<PathBuf>,
}

fn unavailable(reason: impl Into<String>) -> PlatformError {
    PlatformError::SecretStore {
        state: SecretStoreState::Unavailable {
            reason: reason.into(),
        },
    }
}

fn locked() -> PlatformError {
    PlatformError::SecretStore {
        state: SecretStoreState::Locked,
    }
}

fn timeout() -> PlatformError {
    PlatformError::Timeout {
        what: WHAT,
        after: PROMPT_BOUND,
    }
}

fn os_error(op: &'static str, code: i32) -> PlatformError {
    match code {
        USER_CANCELED => PlatformError::UserDenied { what: WHAT },
        INTERACTION_NOT_ALLOWED => locked(),
        NOT_AVAILABLE | NO_SUCH_KEYCHAIN | INVALID_KEYCHAIN => {
            unavailable(format!("{op} (OSStatus {code})"))
        }
        _ => PlatformError::Os {
            op,
            code: OsCode::OsStatus(code),
        },
    }
}

fn unexpected_result() -> PlatformError {
    unavailable("unexpected result from SecItemCopyMatching")
}

impl LoginKeychain {
    fn open(&self) -> Result<(SecKeychain, u32), PlatformError> {
        let path = self
            .path
            .as_deref()
            .ok_or_else(|| unavailable("no home directory in the user record"))?;
        if !path.is_file() {
            return Err(unavailable("the login keychain file is unavailable"));
        }
        let keychain = SecKeychain::open(path)
            .map_err(|error| unavailable(format!("SecKeychainOpen (OSStatus {})", error.code())))?;
        // SecKeychainOpen can return a reference before opening its database.
        let mut flags = 0;
        // SAFETY: the keychain reference is live and flags is a writable status word.
        let status = unsafe { SecKeychainGetStatus(keychain.as_CFTypeRef(), &mut flags) };
        if status != 0 {
            return Err(unavailable(format!(
                "SecKeychainGetStatus (OSStatus {status})"
            )));
        }
        Ok((keychain, flags))
    }

    fn run<T: Send + 'static>(
        &self,
        interaction: Interaction,
        action: impl FnOnce(SecKeychain) -> Result<T, PlatformError> + Send + 'static,
    ) -> Result<T, PlatformError> {
        match interaction {
            Interaction::NotAllowed => {
                // The file-based SecItem shim can ignore the query's authentication keys.
                // Its legacy UI switch is process-wide, so never change it during an
                // owner-initiated call. A background caller must not wait for that prompt.
                let _prompt_gate = PROMPT_GATE.try_read().map_err(|_| locked())?;
                let _background = BACKGROUND_CALL
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                let ui_allowed = SecKeychain::user_interaction_allowed()
                    .map_err(|error| os_error("read keychain UI policy", error.code()))?;
                let _no_ui = ui_allowed
                    .then(SecKeychain::disable_user_interaction)
                    .transpose()
                    .map_err(|error| os_error("disable keychain UI", error.code()))?;
                let (keychain, flags) = self.open()?;
                if flags & UNLOCKED == 0 {
                    return Err(locked());
                }
                autoreleasepool(|_| action(keychain))
            }
            Interaction::Allowed => {
                let deadline = Instant::now() + PROMPT_BOUND;
                let store = self.clone();
                let (send, receive) = mpsc::sync_channel(1);
                thread::Builder::new()
                    .name("ade-login-keychain".into())
                    .spawn(move || {
                        let prompt_gate =
                            PROMPT_GATE.write().unwrap_or_else(|err| err.into_inner());
                        if Instant::now() < deadline {
                            let result = store.open().and_then(|(keychain, _)| {
                                if Instant::now() >= deadline {
                                    return Err(timeout());
                                }
                                autoreleasepool(|_| action(keychain))
                            });
                            // A caller can start a silent operation as soon as it receives this.
                            drop(prompt_gate);
                            let _ = send.send(result);
                        }
                    })
                    .map_err(|error| PlatformError::io("start keychain worker", error))?;
                match receive.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(result) if Instant::now() < deadline => result,
                    _ => Err(timeout()),
                }
            }
        }
    }
}

fn cf_key(key: CFStringRef) -> CFString {
    // SAFETY: callers pass immortal Security framework CFString constants.
    unsafe { CFString::wrap_under_get_rule(key) }
}

fn no_ui_context() -> Result<CFType, PlatformError> {
    let class =
        AnyClass::get(c"LAContext").ok_or_else(|| unavailable("LAContext is unavailable"))?;
    // SAFETY: LocalAuthentication's LAContext provides these selectors, and the
    // dictionary retains the Objective-C object through the CFType bridge.
    unsafe {
        let context: Retained<AnyObject> = msg_send![class, new];
        let _: () = msg_send![&*context, setInteractionNotAllowed: Bool::YES];
        Ok(CFType::wrap_under_get_rule(
            Retained::as_ptr(&context).cast(),
        ))
    }
}

fn query(account: Option<&str>, interaction: Interaction) -> Result<Query, PlatformError> {
    let mut query = Query::new();
    // SAFETY: each global is an immutable CFString exported by Security.
    unsafe {
        query.set(
            cf_key(kSecClass),
            cf_key(kSecClassGenericPassword).into_CFType(),
        );
        query.set(
            cf_key(kSecAttrService),
            CFString::new(SECRET_SERVICE).into_CFType(),
        );
        query.set(
            cf_key(kSecUseDataProtectionKeychain),
            CFBoolean::false_value().into_CFType(),
        );
        if let Some(account) = account {
            query.set(
                cf_key(kSecAttrAccount),
                CFString::new(account).into_CFType(),
            );
        }
        if interaction == Interaction::NotAllowed {
            query.set(
                cf_key(kSecUseAuthenticationUI),
                cf_key(kSecUseAuthenticationUIFail).into_CFType(),
            );
            query.set(cf_key(kSecUseAuthenticationContext), no_ui_context()?);
        }
    }
    Ok(query)
}

fn search_query(
    keychain: SecKeychain,
    account: Option<&str>,
    interaction: Interaction,
) -> Result<Query, PlatformError> {
    let mut query = query(account, interaction)?;
    // SAFETY: kSecMatchSearchList is an immutable Security CFString.
    query.set(
        cf_key(unsafe { kSecMatchSearchList }),
        CFArray::from_CFTypes(&[keychain]).into_CFType(),
    );
    Ok(query)
}

fn copy_matching(query: &Query) -> Result<Option<CFType>, PlatformError> {
    let mut result = ptr::null();
    // SAFETY: the query is live, result is writable, and Copy gives ownership of a non-null result.
    let status = unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut result) };
    let result = (!result.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(result) });
    match status {
        0 => result.map(Some).ok_or_else(unexpected_result),
        ITEM_NOT_FOUND => Ok(None),
        code => Err(os_error("SecItemCopyMatching", code)),
    }
}

fn partial() -> SecretList {
    SecretList {
        keys: Vec::new(),
        partial: true,
    }
}

impl SecretStore for LoginKeychain {
    fn status(&self) -> SecretStoreState {
        match self.open() {
            Ok(_) => SecretStoreState::Available,
            Err(PlatformError::SecretStore { state }) => state,
            Err(error) => SecretStoreState::Unavailable {
                reason: error.to_string(),
            },
        }
    }

    fn get(
        &self,
        key: &SecretKey,
        interaction: Interaction,
    ) -> Result<Option<SecretValue>, PlatformError> {
        let account = key.account.clone();
        self.run(interaction, move |keychain| {
            let mut query = search_query(keychain, Some(&account), interaction)?;
            // SAFETY: kSecReturnData is an immutable Security CFString.
            query.set(
                cf_key(unsafe { kSecReturnData }),
                CFBoolean::true_value().into_CFType(),
            );
            let Some(data) = copy_matching(&query)? else {
                return Ok(None);
            };
            let data = data
                .downcast_into::<CFData>()
                .ok_or_else(unexpected_result)?;
            if data.len() as usize > SecretValue::MAX_LEN {
                return Err(PlatformError::InvalidInput {
                    what: "secret",
                    reason: "keychain item exceeds the size limit".into(),
                });
            }
            SecretValue::new(data.bytes().to_vec()).map(Some)
        })
    }

    fn set(
        &self,
        key: &SecretKey,
        label: &str,
        value: &SecretValue,
        interaction: Interaction,
    ) -> Result<(), PlatformError> {
        let deadline = Instant::now() + PROMPT_BOUND;
        let account = key.account.clone();
        let label = label.to_owned();
        let bytes = Arc::new(Zeroizing::new(value.expose().to_vec()));
        self.run(interaction, move |keychain| {
            let mut add = query(Some(&account), interaction)?;
            let data = CFData::from_arc(bytes);
            let label = CFString::new(&label);
            // SAFETY: the constants are live and SecItemAdd accepts NULL for an unused result.
            let status = unsafe {
                add.set(cf_key(kSecUseKeychain), keychain.as_CFType());
                add.set(cf_key(kSecAttrLabel), label.as_CFType());
                add.set(cf_key(kSecValueData), data.as_CFType());
                SecItemAdd(add.as_concrete_TypeRef(), ptr::null_mut())
            };
            match status {
                0 => Ok(()),
                DUPLICATE_ITEM
                    if interaction == Interaction::Allowed && Instant::now() >= deadline =>
                {
                    Err(timeout())
                }
                DUPLICATE_ITEM => {
                    let search = search_query(keychain, Some(&account), interaction)?;
                    let mut update = Query::new();
                    // SAFETY: the constants and both CF dictionaries are live.
                    let status = unsafe {
                        update.set(cf_key(kSecAttrLabel), label.into_CFType());
                        update.set(cf_key(kSecValueData), data.into_CFType());
                        SecItemUpdate(search.as_concrete_TypeRef(), update.as_concrete_TypeRef())
                    };
                    if status == 0 {
                        Ok(())
                    } else {
                        Err(os_error("SecItemUpdate", status))
                    }
                }
                code => Err(os_error("SecItemAdd", code)),
            }
        })
    }

    fn delete(&self, key: &SecretKey, interaction: Interaction) -> Result<bool, PlatformError> {
        let account = key.account.clone();
        self.run(interaction, move |keychain| {
            let query = search_query(keychain, Some(&account), interaction)?;
            // SAFETY: the query retains its values, including the keychain, for the call.
            let status = unsafe { SecItemDelete(query.as_concrete_TypeRef()) };
            match status {
                0 => Ok(true),
                ITEM_NOT_FOUND => Ok(false),
                code => Err(os_error("SecItemDelete", code)),
            }
        })
    }

    fn list(&self, interaction: Interaction) -> Result<SecretList, PlatformError> {
        let result = self.run(interaction, move |keychain| {
            let mut query = search_query(keychain, None, interaction)?;
            // SAFETY: all three globals are immutable Security CFStrings.
            unsafe {
                query.set(
                    cf_key(kSecMatchLimit),
                    cf_key(kSecMatchLimitAll).into_CFType(),
                );
                query.set(
                    cf_key(kSecReturnAttributes),
                    CFBoolean::true_value().into_CFType(),
                );
            }
            let mut keys = Vec::new();
            if let Some(result) = copy_matching(&query)? {
                let items = result
                    .downcast_into::<CFArray>()
                    .ok_or_else(unexpected_result)?;
                // SAFETY: kSecAttrAccount is an immutable Security CFString.
                let account_key = cf_key(unsafe { kSecAttrAccount });
                for item in items.iter() {
                    // SAFETY: kSecReturnAttributes returns CF objects and items retains them.
                    let item = unsafe { CFType::wrap_under_get_rule(*item) };
                    let item = item
                        .downcast_into::<CFDictionary>()
                        .ok_or_else(unexpected_result)?;
                    let account = item
                        .find(account_key.as_CFTypeRef())
                        .and_then(|attr| {
                            // SAFETY: the result dictionary retains its CF attribute values.
                            unsafe { CFType::wrap_under_get_rule(*attr) }
                                .downcast_into::<CFString>()
                        })
                        .ok_or_else(unexpected_result)?;
                    keys.push(SecretKey {
                        account: account.to_string(),
                    });
                }
            }
            Ok(SecretList {
                keys,
                partial: false,
            })
        });
        match result {
            Err(PlatformError::SecretStore {
                state: SecretStoreState::Locked,
            }) if interaction == Interaction::NotAllowed => Ok(partial()),
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, DirBuilder};
    use std::os::unix::fs::DirBuilderExt;

    use security_framework::os::macos::keychain::CreateOptions;

    use super::*;
    use crate::unix::lock::TempFile;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainLock(keychain: CFTypeRef) -> i32;
        fn SecKeychainDelete(keychain: CFTypeRef) -> i32;
    }

    static TEST_KEYCHAINS: Mutex<()> = Mutex::new(());

    struct TestKeychain {
        store: LoginKeychain,
        handle: SecKeychain,
        dir: PathBuf,
    }

    impl TestKeychain {
        fn new() -> Self {
            let (_file, reservation) =
                TempFile::create(&std::env::temp_dir(), "m3-keychain").expect("reserve test name");
            let dir = reservation.0.with_extension("fixture");
            DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .expect("fixture directory");
            let path = dir.join("login.keychain-db");
            let credential = format!("test-{}", dir.display());
            let handle = CreateOptions::new()
                .password(&credential)
                .prompt_user(false)
                .create(&path)
                .expect("create disposable keychain");
            let mut fixture = Self {
                store: LoginKeychain { path: Some(path) },
                handle,
                dir,
            };
            fixture
                .handle
                .unlock(Some(&credential))
                .expect("unlock disposable keychain");
            fixture
        }

        fn lock(&self) {
            // SAFETY: the retained reference names only this test's disposable keychain.
            assert_eq!(unsafe { SecKeychainLock(self.handle.as_CFTypeRef()) }, 0);
        }
    }

    impl Drop for TestKeychain {
        fn drop(&mut self) {
            // SAFETY: the retained reference names only this test's disposable keychain.
            unsafe { SecKeychainDelete(self.handle.as_CFTypeRef()) };
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn test_key() -> SecretKey {
        SecretKey {
            account: "m3:test-account".into(),
        }
    }

    fn set_value(store: &LoginKeychain, bytes: &[u8]) {
        let value = SecretValue::new(bytes.to_vec()).expect("fixture value");
        store
            .set(&test_key(), "ADE test", &value, Interaction::NotAllowed)
            .expect("store fixture value");
    }

    #[test]
    fn secrets_status_silent() {
        let _serial = TEST_KEYCHAINS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let fixture = TestKeychain::new();
        fixture.lock();
        assert!(matches!(
            fixture.store.status(),
            SecretStoreState::Available
        ));
        let missing = LoginKeychain {
            path: Some(fixture.dir.join("absent.keychain-db")),
        };
        assert!(matches!(
            missing.status(),
            SecretStoreState::Unavailable { .. }
        ));
        assert_eq!(
            fixture.store.open().expect("read keychain state").1 & UNLOCKED,
            0
        );
    }

    #[test]
    fn secrets_round_trip() {
        let _serial = TEST_KEYCHAINS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let fixture = TestKeychain::new();
        let other = TestKeychain::new();
        let key = test_key();
        let silent = Interaction::NotAllowed;
        assert!(fixture.store.get(&key, silent).expect("query").is_none());
        set_value(&fixture.store, b"first");
        set_value(&other.store, b"other keychain");
        set_value(&fixture.store, b"update\0with bytes");

        let value = fixture
            .store
            .get(&key, Interaction::Allowed)
            .expect("query")
            .expect("value");
        assert!(value.expose() == b"update\0with bytes");
        let other_value = other
            .store
            .get(&key, silent)
            .expect("query")
            .expect("value");
        assert!(other_value.expose() == b"other keychain");
        let list = fixture.store.list(silent).expect("list");
        assert_eq!(list.keys.as_slice(), std::slice::from_ref(&key));
        assert!(!list.partial);
        assert!(fixture.store.delete(&key, silent).expect("delete"));
        assert!(!fixture.store.delete(&key, silent).expect("already deleted"));
        assert!(fixture.store.get(&key, silent).expect("query").is_none());
        assert!(other.store.get(&key, silent).expect("query").is_some());
    }

    #[test]
    fn secrets_locked_not_allowed() {
        let _serial = TEST_KEYCHAINS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let fixture = TestKeychain::new();
        set_value(&fixture.store, b"locked fixture");
        fixture.lock();
        let error = fixture
            .store
            .get(&test_key(), Interaction::NotAllowed)
            .expect_err("locked");
        assert!(
            matches!(
                error,
                PlatformError::SecretStore {
                    state: SecretStoreState::Locked
                }
            ),
            "locked keychain returned {error}"
        );
        assert_eq!(
            fixture.store.open().expect("read keychain state").1 & UNLOCKED,
            0
        );
    }

    #[test]
    fn secrets_list_partial() {
        let _serial = TEST_KEYCHAINS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let fixture = TestKeychain::new();
        set_value(&fixture.store, b"list fixture");
        fixture.lock();
        let list = fixture
            .store
            .list(Interaction::NotAllowed)
            .expect("list locked keychain");
        assert!(list.keys.is_empty());
        assert!(list.partial);
    }

    #[test]
    fn secrets_prompt_dismissed_status() {
        assert!(matches!(
            os_error("SecItemCopyMatching", USER_CANCELED),
            PlatformError::UserDenied { .. }
        ));
    }

    #[test]
    fn secrets_size_cap() {
        let _serial = TEST_KEYCHAINS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let fixture = TestKeychain::new();
        let bytes = [7; SecretValue::MAX_LEN];
        set_value(&fixture.store, &bytes);
        let value = fixture
            .store
            .get(&test_key(), Interaction::NotAllowed)
            .expect("query")
            .expect("value");
        assert!(value.expose() == bytes);
        assert!(matches!(
            SecretValue::new(vec![7; SecretValue::MAX_LEN + 1]),
            Err(PlatformError::InvalidInput { .. })
        ));
    }

    #[test]
    fn secrets_canary_not_in_errors_or_debug() {
        let _serial = TEST_KEYCHAINS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let canary = "macos-test-canary";
        let value = SecretValue::new(canary.as_bytes().to_vec()).expect("test value");
        let missing = LoginKeychain { path: None };
        let error = missing
            .set(&test_key(), "test", &value, Interaction::NotAllowed)
            .expect_err("unavailable");
        assert!(!format!("{value:?} {value} {error:?} {error}").contains(canary));
    }
}
