use spike_client::link::{Link, LinkMode};
use spike_proto::ServerMsg;
use std::time::{Duration, Instant};

#[test]
fn inproc_link_delivers_shell_output() {
    let shell = vec![
        "sh".to_string(),
        "-c".to_string(),
        "printf linkok; sleep 2".to_string(),
    ];
    let link = Link::open(LinkMode::InProc { shell }, 40, 5, || {}).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut seen = false;
    while Instant::now() < deadline && !seen {
        if let Some((msg, _)) = link.try_recv() {
            let rows = match &msg {
                ServerMsg::Snapshot { lines, .. } => lines.clone(),
                ServerMsg::Update { seq, changed, .. } => {
                    link.send(spike_proto::ClientMsg::Ack { seq: *seq });
                    changed.clone()
                }
                ServerMsg::Exited => vec![],
            };
            seen = rows.iter().any(|r| {
                r.cells
                    .iter()
                    .map(|c| c.ch)
                    .collect::<String>()
                    .contains("linkok")
            });
        } else {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(seen);
}
