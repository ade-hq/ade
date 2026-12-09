use super::*;

#[test]
fn waiting_and_limit_notify_each_channel_once_per_episode() {
    let channels = Channels {
        desktop: true,
        telegram: true,
    };
    let mut episode = Episode::default();
    let mut delivered = Vec::new();
    for signal in [
        Signal::Ready,
        Signal::Approval,
        Signal::Quiet,
        Signal::Limit,
        Signal::Limit,
        Signal::Ready,
        Signal::Active,
        Signal::Approval,
        Signal::Quiet,
    ] {
        if let Some(reason) = episode.record(signal) {
            channels.deliver(reason, |channel, reason| delivered.push((channel, reason)));
        }
    }
    assert_eq!(
        delivered,
        [
            (Channel::Desktop, Reason::Input),
            (Channel::Telegram, Reason::Input),
            (Channel::Desktop, Reason::Limit),
            (Channel::Telegram, Reason::Limit),
            (Channel::Desktop, Reason::Approval),
            (Channel::Telegram, Reason::Approval),
        ],
    );
}
