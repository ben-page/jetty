//! This machine's host name.

/// The machine's host name (`uname`'s node name, what `gethostname` returns and shells put in
/// `$HOSTNAME`); `None` when it is empty or not UTF-8.
#[must_use]
pub fn host_name() -> Option<String> {
    let name = rustix::system::uname().nodename().to_str().ok()?.to_owned();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_name_matches_the_kernel() {
        let kernel = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|s| s.trim_end().to_owned())
            .ok()
            .filter(|s| !s.is_empty());
        assert_eq!(host_name(), kernel);
    }
}
