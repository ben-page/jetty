//! The agent host cuts agent text above the router's own cuts, so the router's cut (and the
//! `truncated` flag it sets) still happens.

use jetty_core::MAX_COMMAND_CHARS;
use jetty_core::activity::ActivityLimits;
use jetty_protocol::{MAX_ACTIVITY_OUTPUT, MAX_TITLE};

#[test]
fn host_caps_exceed_the_wire_caps() {
    // (what, the host's cap, the router's cut), each in the same unit.
    let pairs = [
        // Titles: the router cuts to MAX_TITLE characters.
        ("title", jetty_agents::MAX_TITLE_CHARS, MAX_TITLE),
        // Command text: the activity log cuts to MAX_COMMAND_CHARS characters; no wire cap of
        // its own applies to an entry's command.
        (
            "command",
            jetty_agents::MAX_COMMAND_TEXT_CHARS,
            MAX_COMMAND_CHARS,
        ),
        // Output: the log keeps `max_entry_output` bytes and the router sends at most
        // MAX_ACTIVITY_OUTPUT, each setting its truncated flag.
        (
            "output, per entry",
            jetty_agents::MAX_OUTPUT_BYTES,
            ActivityLimits::default().max_entry_output,
        ),
        (
            "output, on the wire",
            jetty_agents::MAX_OUTPUT_BYTES,
            MAX_ACTIVITY_OUTPUT,
        ),
    ];
    for (what, host, router) in pairs {
        assert!(
            host > router,
            "{what}: host cap {host} <= router cut {router}"
        );
    }
}
