use std::time::{Duration, Instant};

use tauri::Url;

const CONSOLE: &str =
    "https://modelstudio.console.alibabacloud.com/ap-southeast-1/subscription/token-plan/personal";
const TOKEN_PLAN: &str = "/ap-southeast-1/subscription/token-plan";
const SIGN_IN_WINDOW: Duration = Duration::from_secs(10 * 60);

pub(super) fn home() -> Url {
    CONSOLE.parse().expect("Qwen console URL")
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Page {
    Console,
    AlibabaLogin,
    Github,
    Vendor,
    Blocked,
}

#[derive(Default)]
pub(super) struct SignIn {
    started: Option<Instant>,
}

impl SignIn {
    pub(super) fn begin(&mut self, now: Instant) {
        self.started = Some(now);
    }

    pub(super) fn page(&self, url: &Url, now: Instant) -> Page {
        if url.scheme() != "https"
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Page::Blocked;
        }
        match url.host_str() {
            Some("modelstudio.console.alibabacloud.com")
                if url.path() == TOKEN_PLAN
                    || url
                        .path()
                        .strip_prefix(TOKEN_PLAN)
                        .is_some_and(|rest| rest.starts_with('/')) =>
            {
                Page::Console
            }
            Some(
                "account.alibabacloud.com"
                | "passport.alibabacloud.com"
                | "signin.alibabacloud.com",
            ) => Page::AlibabaLogin,
            // Alibaba documents GitHub as an account logon partner. Google
            // prohibits OAuth authorization in a developer-controlled WebView.
            Some("github.com") if self.active(now) => Page::Github,
            Some(host) if host == "alibabacloud.com" || host.ends_with(".alibabacloud.com") => {
                Page::Vendor
            }
            _ => Page::Blocked,
        }
    }

    fn active(&self, now: Instant) -> bool {
        self.started
            .is_some_and(|start| now.saturating_duration_since(start) < SIGN_IN_WINDOW)
    }

    pub(super) fn completed_load(&mut self, page: &Page, now: Instant) -> bool {
        match page {
            Page::AlibabaLogin => self.begin(now),
            Page::Console => self.started = None,
            Page::Vendor if self.active(now) => return true,
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_github_over_https_is_available_during_alibaba_sign_in() {
        let now = Instant::now();
        let mut flow = SignIn::default();
        let github = "https://github.com/login/oauth/authorize".parse().unwrap();
        assert_eq!(flow.page(&github, now), Page::Blocked);
        flow.begin(now);
        assert_eq!(flow.page(&github, now), Page::Github);
        for url in [
            "https://github.com.example.test/login",
            "https://www.github.com/login",
            "https://github.com:444/login",
            "http://github.com/login",
            "https://accounts.google.com/o/oauth2/v2/auth",
            "https://passport.alibabacloud.com.example.test/",
        ] {
            assert_eq!(
                flow.page(&url.parse().unwrap(), now),
                Page::Blocked,
                "{url}"
            );
        }
        let mut user_info = github.clone();
        user_info.set_username("fixture").unwrap();
        assert_eq!(flow.page(&user_info, now), Page::Blocked);
        assert_eq!(flow.page(&github, now + SIGN_IN_WINDOW), Page::Blocked);
    }

    #[test]
    fn alibaba_callback_can_return_to_token_plan_and_end_the_sign_in() {
        let now = Instant::now();
        let mut flow = SignIn::default();
        let login = "https://account.alibabacloud.com/login/login.htm"
            .parse()
            .unwrap();
        let github = "https://github.com/login".parse().unwrap();
        let landing = "https://home.console.alibabacloud.com/".parse().unwrap();
        let page = flow.page(&login, now);
        assert_eq!(page, Page::AlibabaLogin);
        assert!(!flow.completed_load(&page, now));
        assert_eq!(flow.page(&github, now), Page::Github);
        assert!(!flow.completed_load(&Page::Github, now));
        let page = flow.page(&landing, now);
        assert_eq!(page, Page::Vendor);
        assert!(flow.completed_load(&page, now));
        let page = flow.page(&home(), now);
        assert_eq!(page, Page::Console);
        assert!(!flow.completed_load(&page, now));
        assert_eq!(flow.page(&github, now), Page::Blocked);
        assert!(!flow.completed_load(&Page::Vendor, now));
    }
}
