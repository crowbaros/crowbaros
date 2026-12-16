#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkTarget<'a> {
    Thread(&'a str),
    InvalidThread,
    Other,
}

impl<'a> LinkTarget<'a> {
    pub fn parse(destination: &'a str) -> Self {
        const SCHEME: &str = "crowbar-thread";
        if let Some(id) = destination
            .strip_prefix(SCHEME)
            .and_then(|rest| rest.strip_prefix("://"))
            && let Some(key) = id.strip_prefix("t-")
            && !key.is_empty()
            && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            return Self::Thread(id);
        }
        let trimmed = destination.trim_start();
        if let Some((name, rest)) = trimmed.split_at_checked(SCHEME.len())
            && name.eq_ignore_ascii_case(SCHEME)
            && (rest.contains(':') || rest.starts_with("//"))
        {
            Self::InvalidThread
        } else {
            Self::Other
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LinkTarget;

    #[test]
    fn only_a_local_thread_id_is_a_thread_destination() {
        assert_eq!(
            LinkTarget::parse("crowbar-thread://t-51c79fa368ab"),
            LinkTarget::Thread("t-51c79fa368ab")
        );
        for destination in [
            "crowbar-thread://",
            "crowbar-thread://t-",
            "crowbar-thread://other",
            "crowbar-thread://t-1/",
            "crowbar-thread://t-1#turn",
            "crowbar-thread://t-1?q",
            "crowbar-thread://t-1@example.org",
            "crowbar-thread://t-1:80",
            "crowbar-thread://t-%31",
            "crowbar-thread://t-１",
            "crowbar-thread://t-1\t",
            " crowbar-thread://t-1",
            "CROWBAR-THREAD://t-1",
            "crowbar-thread:/t-1",
            "crowbar-thread//t-1",
            "crowbar-thread+https://t-1",
        ] {
            assert_eq!(
                LinkTarget::parse(destination),
                LinkTarget::InvalidThread,
                "{destination:?}"
            );
        }
        for url in [
            "https://example.org/crowbar-thread://t-1",
            "mailto:alex@example.org",
            "crowbar-thread.md",
        ] {
            assert_eq!(LinkTarget::parse(url), LinkTarget::Other);
        }
    }
}
