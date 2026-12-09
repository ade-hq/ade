//! Owner notifications follow recorded agent state.

#[cfg(test)]
mod tests;

#[cfg(test)]
#[derive(Clone, Copy)]
enum Signal {
    Active,
    Ready,
    Approval,
    Quiet,
    Limit,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    Input,
    Approval,
    NoOutput,
    Limit,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    Desktop,
    Telegram,
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct Channels {
    desktop: bool,
    telegram: bool,
}

#[cfg(test)]
impl Channels {
    fn deliver(self, reason: Reason, mut send: impl FnMut(Channel, Reason)) {
        if self.desktop {
            send(Channel::Desktop, reason);
        }
        if self.telegram {
            send(Channel::Telegram, reason);
        }
    }
}

#[cfg(test)]
#[derive(Default)]
struct Episode {
    state: Option<Reason>,
}

#[cfg(test)]
impl Episode {
    fn record(&mut self, signal: Signal) -> Option<Reason> {
        self.state = match signal {
            Signal::Active => None,
            Signal::Ready => Some(Reason::Input),
            Signal::Approval => Some(Reason::Approval),
            Signal::Quiet => Some(Reason::NoOutput),
            Signal::Limit => Some(Reason::Limit),
        };
        None
    }
}
